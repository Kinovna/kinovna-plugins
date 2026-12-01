//! TMDB title search and posters (the plugin page runs in a sandboxed frame without network access,
//! so it gets posters as `data:` URLs).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use base64::Engine;
use kinovna_plugin_sdk::{ExtError, ExtResult};
use serde::Deserialize;

use crate::store::{Kind, Title};

const API: &str = "https://api.themoviedb.org/3";
const IMAGES: &str = "https://image.tmdb.org/t/p/w185";
const TIMEOUT: Duration = Duration::from_secs(15);
/// How many posters the plugin keeps in memory.
const POSTER_CACHE: usize = 400;
/// Most search results.
pub const RESULTS: usize = 20;

pub struct Tmdb {
    http: reqwest::Client,
    api: String,
    images: String,
    posters: Mutex<HashMap<String, String>>,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    results: Vec<Hit>,
}

#[derive(Deserialize)]
struct Hit {
    id: u64,
    #[serde(default)]
    media_type: Option<String>,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    original_title: Option<String>,
    #[serde(default)]
    original_name: Option<String>,
    #[serde(default)]
    release_date: Option<String>,
    #[serde(default)]
    first_air_date: Option<String>,
    #[serde(default)]
    poster_path: Option<String>,
    #[serde(default)]
    overview: Option<String>,
}

impl Hit {
    fn into_title(self) -> Option<Title> {
        let kind = match self.media_type.as_deref() {
            Some("movie") => Kind::Movie,
            Some("tv") => Kind::Series,
            _ => return None,
        };
        let title = self.title.or(self.name).filter(|t| !t.trim().is_empty())?;
        let original = self
            .original_title
            .or(self.original_name)
            .filter(|o| *o != title);
        let year = self
            .release_date
            .or(self.first_air_date)
            .and_then(|d| d.get(..4).and_then(|y| y.parse().ok()));
        Some(Title {
            kind,
            tmdb_id: self.id,
            title,
            original_title: original,
            year,
            poster: self.poster_path.filter(|p| valid_poster(p)),
            overview: self.overview.filter(|o| !o.trim().is_empty()),
        })
    }
}

/// Poster path from TMDB (`/abc123.jpg`); nothing else may be downloaded.
pub fn valid_poster(path: &str) -> bool {
    let Some(name) = path.strip_prefix('/') else {
        return false;
    };
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 64
        && stem
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && matches!(ext, "jpg" | "jpeg" | "png" | "webp")
}

/// An API v3 key (32 characters) goes into the query, a read token (v4, JWT) into the header.
fn authorize(request: reqwest::RequestBuilder, key: &str) -> reqwest::RequestBuilder {
    if key.len() > 40 {
        request.bearer_auth(key)
    } else {
        request.query(&[("api_key", key)])
    }
}

fn unavailable(e: impl std::fmt::Display) -> ExtError {
    ExtError::Unavailable(format!("TMDB: {e}"))
}

impl Tmdb {
    pub fn new() -> Self {
        Self::with_urls(API, IMAGES)
    }

    pub fn with_urls(api: &str, images: &str) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .user_agent(concat!("Kinovna-requests/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("http client"),
            api: api.trim_end_matches('/').to_owned(),
            images: images.trim_end_matches('/').to_owned(),
            posters: Mutex::new(HashMap::new()),
        }
    }

    /// Movies and series by name (`language` = BCP 47, e.g. `cs-CZ`).
    pub async fn search(&self, key: &str, query: &str, language: &str) -> ExtResult<Vec<Title>> {
        let request = self.http.get(format!("{}/search/multi", self.api)).query(&[
            ("query", query),
            ("language", language),
            ("include_adult", "false"),
        ]);
        let response = authorize(request, key).send().await.map_err(unavailable)?;
        match response.status().as_u16() {
            200 => {}
            401 => return Err(ExtError::NotConfigured("invalid_key".into())),
            status => return Err(unavailable(format!("HTTP {status}"))),
        }
        let page: Page = response.json().await.map_err(unavailable)?;
        Ok(page
            .results
            .into_iter()
            .filter_map(Hit::into_title)
            .take(RESULTS)
            .collect())
    }

    /// Poster as a `data:` URL (with a cache, repeated display downloads nothing).
    pub async fn poster(&self, path: &str) -> ExtResult<String> {
        if !valid_poster(path) {
            return Err(ExtError::Invalid("invalid poster path".into()));
        }
        if let Some(hit) = self.posters.lock().expect("posters").get(path) {
            return Ok(hit.clone());
        }
        let response = self
            .http
            .get(format!("{}{path}", self.images))
            .send()
            .await
            .map_err(unavailable)?;
        if !response.status().is_success() {
            return Err(ExtError::NotFound);
        }
        let mime = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .filter(|v| v.starts_with("image/"))
            .unwrap_or("image/jpeg")
            .to_owned();
        let bytes = response.bytes().await.map_err(unavailable)?;
        let url = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(&bytes)
        );
        let mut cache = self.posters.lock().expect("posters");
        if cache.len() >= POSTER_CACHE {
            cache.clear();
        }
        cache.insert(path.to_owned(), url.clone());
        Ok(url)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn poster_paths() {
        assert!(valid_poster("/kqjL17yufvn9OVLyXYpvtyrFfak.jpg"));
        assert!(!valid_poster("kqj.jpg"));
        assert!(!valid_poster("/../etc/passwd"));
        assert!(!valid_poster("/a/b.jpg"));
        assert!(!valid_poster("/x.svg"));
        assert!(!valid_poster("/.jpg"));
    }

    #[tokio::test]
    async fn search_keeps_movies_and_series() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/search/multi"))
            .and(query_param("query", "duna"))
            .and(query_param("api_key", "k"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "results": [
                    { "id": 438631, "media_type": "movie", "title": "Duna", "original_title": "Dune",
                      "release_date": "2021-09-15", "poster_path": "/d5NXSklXo0qyIYkgV94XAgMIckC.jpg" },
                    { "id": 1, "media_type": "person", "name": "Someone" },
                    { "id": 90228, "media_type": "tv", "name": "Duna: Proroctví", "original_name": "Dune: Prophecy",
                      "first_air_date": "", "poster_path": "/../x.jpg", "overview": "  " },
                    { "id": 2, "media_type": "movie", "title": "  " }
                ]
            })))
            .mount(&server)
            .await;
        let tmdb = Tmdb::with_urls(&server.uri(), &server.uri());
        let found = tmdb.search("k", "duna", "cs-CZ").await.unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].kind, Kind::Movie);
        assert_eq!(found[0].year, Some(2021));
        assert_eq!(found[0].original_title.as_deref(), Some("Dune"));
        assert_eq!(found[1].kind, Kind::Series);
        assert_eq!(found[1].year, None);
        assert_eq!(found[1].poster, None, "invalid path dropped");
        assert_eq!(found[1].overview, None);
    }

    #[tokio::test]
    async fn bad_key_and_posters() {
        let server = MockServer::start().await;
        Mock::given(path("/search/multi"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;
        Mock::given(path("/p.jpg"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "image/jpeg")
                    .set_body_bytes(vec![1, 2, 3]),
            )
            .expect(1)
            .mount(&server)
            .await;
        let tmdb = Tmdb::with_urls(&server.uri(), &server.uri());
        // a long token goes into the header; the server rejects it
        let err = tmdb
            .search(&"t".repeat(60), "x", "en-US")
            .await
            .unwrap_err();
        assert!(
            matches!(err, ExtError::NotConfigured(ref c) if c == "invalid_key"),
            "{err:?}"
        );
        let url = tmdb.poster("/p.jpg").await.unwrap();
        assert_eq!(url, "data:image/jpeg;base64,AQID");
        // the second time from memory (the mock expects a single request)
        assert_eq!(tmdb.poster("/p.jpg").await.unwrap(), url);
        assert!(tmdb.poster("/../p.jpg").await.is_err());
    }
}
