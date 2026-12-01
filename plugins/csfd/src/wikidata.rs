//! ČSFD ID from Wikidata (property P2529) by IMDb ID (P345) and TMDB ID of a movie (P4947) or
//! series (P4983). One SPARQL query for the whole batch of titles.
//!
//! Wikidata is an open database (CC0) with a public query interface; per its rules
//! every query goes with a descriptive User-Agent and with a pause between batches.

use std::collections::HashMap;
use std::time::Duration;

use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult};
use serde::Deserialize;
use uuid::Uuid;

pub const DEFAULT_ENDPOINT: &str = "https://query.wikidata.org/sparql";
const TIMEOUT: Duration = Duration::from_secs(60);
const USER_AGENT: &str = concat!(
    "Kinovna-CSFD/",
    env!("CARGO_PKG_VERSION"),
    " (home media server; https://github.com/Kinovna/kinovna)"
);

/// What the title is searched by on Wikidata.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Imdb(String),
    TmdbMovie(String),
    TmdbSeries(String),
}

fn external<'a>(item: &'a ItemRef, provider: &str) -> Option<&'a str> {
    item.external_ids
        .iter()
        .find(|e| e.provider == provider)
        .map(|e| e.id.as_str())
}

/// Title keys (IMDb and TMDB), movie and series only. IDs are validated so nothing foreign enters the query.
pub fn keys(item: &ItemRef) -> Vec<Key> {
    let mut out = Vec::new();
    if let Some(imdb) = external(item, "imdb").filter(|id| {
        id.len() > 2 && id.starts_with("tt") && id[2..].bytes().all(|b| b.is_ascii_digit())
    }) {
        out.push(Key::Imdb(imdb.to_owned()));
    }
    if let Some(tmdb) =
        external(item, "tmdb").filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
    {
        match item.kind {
            ItemKind::Movie => out.push(Key::TmdbMovie(tmdb.to_owned())),
            ItemKind::Series => out.push(Key::TmdbSeries(tmdb.to_owned())),
            _ => {}
        }
    }
    out
}

fn values(name: &str, property: &str, ids: &[&str]) -> Option<String> {
    if ids.is_empty() {
        return None;
    }
    let list = ids
        .iter()
        .map(|id| format!("\"{id}\""))
        .collect::<Vec<_>>()
        .join(" ");
    Some(format!(
        "{{ VALUES ?{name} {{ {list} }} ?item wdt:{property} ?{name} . }}"
    ))
}

/// SPARQL query for the batch keys.
pub fn query(keys: &[Key]) -> String {
    let pick = |f: fn(&Key) -> Option<&str>| keys.iter().filter_map(f).collect::<Vec<_>>();
    let imdb = pick(|k| match k {
        Key::Imdb(id) => Some(id),
        _ => None,
    });
    let movies = pick(|k| match k {
        Key::TmdbMovie(id) => Some(id),
        _ => None,
    });
    let series = pick(|k| match k {
        Key::TmdbSeries(id) => Some(id),
        _ => None,
    });
    let parts: Vec<String> = [
        values("imdb", "P345", &imdb),
        values("tmdbm", "P4947", &movies),
        values("tmdbs", "P4983", &series),
    ]
    .into_iter()
    .flatten()
    .collect();
    format!(
        "SELECT ?imdb ?tmdbm ?tmdbs ?csfd WHERE {{ {} ?item wdt:P2529 ?csfd . }}",
        parts.join(" UNION ")
    )
}

#[derive(Deserialize)]
struct Response {
    results: Results,
}

#[derive(Deserialize)]
struct Results {
    bindings: Vec<HashMap<String, Binding>>,
}

#[derive(Deserialize)]
struct Binding {
    value: String,
}

/// Query result: key → ČSFD ID (smallest of several values, i.e. the title's original page).
pub fn parse(body: &str) -> ExtResult<HashMap<Key, String>> {
    let response: Response = serde_json::from_str(body)
        .map_err(|e| ExtError::Other(format!("unexpected Wikidata response: {e}")))?;
    let mut out: HashMap<Key, String> = HashMap::new();
    for row in response.results.bindings {
        let Some(csfd) = row
            .get("csfd")
            .map(|b| b.value.trim().to_owned())
            .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()))
        else {
            continue;
        };
        let key = if let Some(b) = row.get("imdb") {
            Key::Imdb(b.value.clone())
        } else if let Some(b) = row.get("tmdbm") {
            Key::TmdbMovie(b.value.clone())
        } else if let Some(b) = row.get("tmdbs") {
            Key::TmdbSeries(b.value.clone())
        } else {
            continue;
        };
        out.entry(key)
            .and_modify(|current| {
                if csfd.parse::<u64>().ok() < current.parse::<u64>().ok() {
                    current.clone_from(&csfd);
                }
            })
            .or_insert(csfd);
    }
    Ok(out)
}

/// ČSFD ID of the title from the results (IMDb takes precedence over TMDB).
pub fn pick(found: &HashMap<Key, String>, item: &ItemRef) -> Option<String> {
    keys(item).iter().find_map(|k| found.get(k).cloned())
}

pub struct Wikidata {
    http: reqwest::Client,
    /// Wikidata rules: no concurrent queries from one client.
    gate: tokio::sync::Mutex<()>,
}

impl Default for Wikidata {
    fn default() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .user_agent(USER_AGENT)
                .build()
                .expect("reqwest client"),
            gate: tokio::sync::Mutex::new(()),
        }
    }
}

impl Wikidata {
    /// SPARQL query, response body (JSON). Queries go one at a time.
    pub async fn sparql(&self, endpoint: &str, query: String) -> ExtResult<String> {
        let _turn = self.gate.lock().await;
        let res = self
            .http
            .post(endpoint)
            .header("accept", "application/sparql-results+json")
            // the query goes directly in the body (SPARQL 1.1 protocol), a batch would not fit in the URL; without a charset
            // Wikidata reads the body as Latin-1 and Czech names are not found
            .header("content-type", "application/sparql-query; charset=utf-8")
            .body(query)
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("Wikidata: {e}")))?;
        let status = res.status();
        if status.as_u16() == 429 {
            return Err(ExtError::Unavailable(
                "Wikidata asks to slow down (429), try again later".into(),
            ));
        }
        if !status.is_success() {
            return Err(ExtError::Unavailable(format!("Wikidata: HTTP {status}")));
        }
        res.text()
            .await
            .map_err(|e| ExtError::Unavailable(format!("Wikidata: {e}")))
    }

    /// ČSFD ID for a batch of titles (`item` → ID; without a match the title is not in the map).
    pub async fn csfd_ids(
        &self,
        endpoint: &str,
        items: &[ItemRef],
    ) -> ExtResult<HashMap<Uuid, String>> {
        let all: Vec<Key> = items.iter().flat_map(keys).collect();
        if all.is_empty() {
            return Ok(HashMap::new());
        }
        let body = self.sparql(endpoint, query(&all)).await?;
        let found = parse(&body)?;
        Ok(items
            .iter()
            .filter_map(|item| pick(&found, item).map(|csfd| (item.id, csfd)))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use kinovna_extensions::types::ExternalId;

    use super::*;

    fn item(kind: ItemKind, ids: &[(&str, &str)]) -> ItemRef {
        ItemRef {
            id: Uuid::now_v7(),
            kind,
            title: "x".into(),
            year: None,
            season_number: None,
            episode_number: None,
            external_ids: ids
                .iter()
                .map(|(p, i)| ExternalId {
                    provider: (*p).into(),
                    kind,
                    id: (*i).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn keys_only_from_valid_ids() {
        let movie = item(ItemKind::Movie, &[("imdb", "tt0109830"), ("tmdb", "13")]);
        assert_eq!(
            keys(&movie),
            vec![Key::Imdb("tt0109830".into()), Key::TmdbMovie("13".into())]
        );
        let series = item(ItemKind::Series, &[("tmdb", "1396")]);
        assert_eq!(keys(&series), vec![Key::TmdbSeries("1396".into())]);
        // nothing foreign into the query
        let bad = item(ItemKind::Movie, &[("imdb", "tt1\" }"), ("tmdb", "1 2")]);
        assert!(keys(&bad).is_empty());
        assert!(keys(&item(ItemKind::Episode, &[("tmdb", "5")])).is_empty());
    }

    #[test]
    fn query_has_one_block_per_kind() {
        let q = query(&[Key::Imdb("tt1".into()), Key::TmdbSeries("1396".into())]);
        assert!(
            q.contains(r#"VALUES ?imdb { "tt1" } ?item wdt:P345 ?imdb"#),
            "{q}"
        );
        assert!(
            q.contains(r#"VALUES ?tmdbs { "1396" } ?item wdt:P4983 ?tmdbs"#),
            "{q}"
        );
        assert!(!q.contains("P4947"), "{q}");
        assert!(q.contains("wdt:P2529 ?csfd"), "{q}");
    }

    #[test]
    fn parse_prefers_imdb_and_smallest_id() {
        let body = r#"{"results":{"bindings":[
            {"imdb":{"value":"tt0109830"},"csfd":{"value":"10135"}},
            {"tmdbm":{"value":"13"},"csfd":{"value":"99999"}},
            {"tmdbs":{"value":"1396"},"csfd":{"value":"300000"}},
            {"tmdbs":{"value":"1396"},"csfd":{"value":"237486"}},
            {"imdb":{"value":"tt1"},"csfd":{"value":"neni-cislo"}}
        ]}}"#;
        let found = parse(body).unwrap();
        let movie = item(ItemKind::Movie, &[("imdb", "tt0109830"), ("tmdb", "13")]);
        assert_eq!(pick(&found, &movie).as_deref(), Some("10135"));
        let series = item(ItemKind::Series, &[("tmdb", "1396")]);
        assert_eq!(pick(&found, &series).as_deref(), Some("237486"));
        assert!(!found.contains_key(&Key::Imdb("tt1".into())));
    }

    #[tokio::test]
    async fn batch_query_against_endpoint() {
        use wiremock::matchers::{body_string_contains, header, method};
        use wiremock::{Mock, MockServer, ResponseTemplate};

        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(header("content-type", "application/sparql-query; charset=utf-8"))
            .and(body_string_contains(r#""tt0109830""#))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"{"results":{"bindings":[{"imdb":{"value":"tt0109830"},"csfd":{"value":"10135"}}]}}"#,
            ))
            .mount(&server)
            .await;
        let gump = item(ItemKind::Movie, &[("imdb", "tt0109830")]);
        let unknown = item(ItemKind::Movie, &[("tmdb", "424242")]);
        let found = Wikidata::default()
            .csfd_ids(&server.uri(), &[gump.clone(), unknown.clone()])
            .await
            .unwrap();
        assert_eq!(found.get(&gump.id).map(String::as_str), Some("10135"));
        assert!(!found.contains_key(&unknown.id));
    }
}
