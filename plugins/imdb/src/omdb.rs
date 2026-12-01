//! OMDb API (omdbapi.com): plot, poster and age rating by IMDb ID. Optional, only
//! with a key that the administrator requests for free; an error does not stop the title (it just has no plot), but a bad key
//! or an exhausted daily limit is logged as a warning.
//!
//! The plugin caches responses briefly: loading a title, its translations and images is a single call
//! (a free key has 1000 calls per day).

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::Mutex;

pub const DEFAULT_URL: &str = "https://www.omdbapi.com";
const TIMEOUT: Duration = Duration::from_secs(10);
const CACHE_TTL: Duration = Duration::from_secs(10 * 60);
const CACHE_MAX: usize = 500;
/// Key warning at most once per this long.
const WARN_EVERY: Duration = Duration::from_secs(3600);

/// OMDb response (only the used fields).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct OmdbTitle {
    #[serde(rename = "Response", default)]
    pub response: String,
    #[serde(rename = "Plot", default)]
    pub plot: Option<String>,
    #[serde(rename = "Poster", default)]
    pub poster: Option<String>,
    #[serde(rename = "Rated", default)]
    pub rated: Option<String>,
    #[serde(rename = "Runtime", default)]
    pub runtime: Option<String>,
    #[serde(rename = "Error", default)]
    pub error: Option<String>,
}

/// OMDb value, except empty and `N/A`.
fn known(v: &Option<String>) -> Option<&str> {
    v.as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "N/A")
}

impl OmdbTitle {
    pub fn plot(&self) -> Option<String> {
        known(&self.plot).map(str::to_owned)
    }

    pub fn poster(&self) -> Option<String> {
        known(&self.poster)
            .filter(|p| p.starts_with("http"))
            .map(str::to_owned)
    }

    /// `142 min` → 142.
    pub fn runtime_minutes(&self) -> Option<u16> {
        known(&self.runtime)?
            .split_whitespace()
            .next()?
            .parse()
            .ok()
    }

    /// US rating (MPA, TV) as the viewer's minimum age (same as with TMDB).
    pub fn age(&self) -> Option<u8> {
        match known(&self.rated)?.to_uppercase().as_str() {
            "G" | "TV-Y" | "TV-G" | "APPROVED" | "PASSED" => Some(0),
            "PG" | "TV-Y7" | "TV-Y7-FV" | "TV-PG" => Some(7),
            "PG-13" => Some(13),
            "TV-14" => Some(14),
            "R" | "TV-MA" => Some(17),
            "NC-17" | "X" => Some(18),
            _ => None,
        }
    }
}

type Cache = HashMap<String, (Instant, Option<OmdbTitle>)>;

pub struct Omdb {
    http: reqwest::Client,
    cache: Mutex<Cache>,
    warned: Mutex<Option<Instant>>,
}

/// OMDb error the administrator must know about (key, limit), not an unknown title.
fn account_problem(status: u16, error: Option<&str>) -> bool {
    let error = error.unwrap_or_default().to_ascii_lowercase();
    status == 401 || error.contains("api key") || error.contains("limit")
}

impl Omdb {
    pub fn new(http: reqwest::Client) -> Self {
        Self {
            http,
            cache: Mutex::new(HashMap::new()),
            warned: Mutex::new(None),
        }
    }

    /// Title by IMDb ID (`None` = OMDb does not know it, or an error); from cache if fresh.
    pub async fn title(&self, base: &str, key: &str, imdb_id: &str) -> Option<OmdbTitle> {
        let cache_key = format!("{base}|{key}|{imdb_id}");
        if let Some((at, hit)) = self.cache.lock().await.get(&cache_key)
            && at.elapsed() < CACHE_TTL
        {
            return hit.clone();
        }
        let (title, cacheable) = self.request(base, key, imdb_id).await;
        // a network outage is not stored (tried again next time), an unknown title is
        if cacheable {
            let mut cache = self.cache.lock().await;
            if cache.len() >= CACHE_MAX {
                cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
                if cache.len() >= CACHE_MAX {
                    cache.clear();
                }
            }
            cache.insert(cache_key, (Instant::now(), title.clone()));
        }
        title
    }

    async fn request(&self, base: &str, key: &str, imdb_id: &str) -> (Option<OmdbTitle>, bool) {
        let url = format!("{}/", base.trim_end_matches('/'));
        let res = match self
            .http
            .get(url)
            .query(&[("i", imdb_id), ("apikey", key), ("plot", "full")])
            .timeout(TIMEOUT)
            .send()
            .await
        {
            Ok(res) => res,
            Err(e) => {
                tracing::debug!(error = %e, "OMDb request failed");
                return (None, false);
            }
        };
        let status = res.status().as_u16();
        let body: Option<OmdbTitle> = res.json().await.ok();
        let error = body.as_ref().and_then(|b| b.error.clone());
        if account_problem(status, error.as_deref()) {
            self.warn(error.as_deref().unwrap_or("HTTP 401")).await;
            return (None, false);
        }
        if !(200..300).contains(&status) {
            tracing::debug!(status, "OMDb request failed");
            return (None, false);
        }
        (
            body.filter(|t| t.response.eq_ignore_ascii_case("true")),
            true,
        )
    }

    async fn warn(&self, error: &str) {
        let mut warned = self.warned.lock().await;
        if warned.is_none_or(|at| at.elapsed() >= WARN_EVERY) {
            *warned = Some(Instant::now());
            tracing::warn!(
                error,
                "OMDb refused the request: check the OMDb API key and its daily limit"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(rated: &str, runtime: &str, poster: &str) -> OmdbTitle {
        OmdbTitle {
            response: "True".into(),
            plot: Some("N/A".into()),
            poster: Some(poster.into()),
            rated: Some(rated.into()),
            runtime: Some(runtime.into()),
            error: None,
        }
    }

    #[test]
    fn maps_fields() {
        let t = title("PG-13", "142 min", "https://m.media-amazon.com/x.jpg");
        assert_eq!(t.age(), Some(13));
        assert_eq!(t.runtime_minutes(), Some(142));
        assert_eq!(
            t.poster().as_deref(),
            Some("https://m.media-amazon.com/x.jpg")
        );
        assert_eq!(t.plot(), None);
        let t = title("Not Rated", "N/A", "N/A");
        assert_eq!(t.age(), None);
        assert_eq!(t.runtime_minutes(), None);
        assert_eq!(t.poster(), None);
        assert_eq!(title("TV-MA", "", "").age(), Some(17));
    }

    #[test]
    fn account_problems() {
        assert!(account_problem(401, None));
        assert!(account_problem(200, Some("Invalid API key!")));
        assert!(account_problem(401, Some("Request limit reached!")));
        assert!(!account_problem(200, Some("Incorrect IMDb ID.")));
        assert!(!account_problem(500, None));
    }

    #[tokio::test]
    async fn caches_answers() {
        use wiremock::matchers::{method, query_param};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(query_param("i", "tt1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "Response": "True", "Plot": "P"
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(query_param("i", "tt2"))
            .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                "Response": "False", "Error": "Invalid API key!"
            })))
            .expect(2)
            .mount(&server)
            .await;
        let omdb = Omdb::new(reqwest::Client::new());
        for _ in 0..2 {
            let t = omdb.title(&server.uri(), "k", "tt1").await.unwrap();
            assert_eq!(t.plot().as_deref(), Some("P"));
            // a bad key is not stored: fixing the key takes effect immediately
            assert!(omdb.title(&server.uri(), "k", "tt2").await.is_none());
        }
    }
}
