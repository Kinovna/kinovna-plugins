//! The csfd.cz website: pages only on demand (manual search and adding a title), considerately.
//!
//! The plugin introduces itself with its own User-Agent, queries go one at a time with a pause, and downloaded pages
//! are cached briefly (search → pick → images of the same title = one download). It does not
//! bypass bot protection (Anubis): when ČSFD sends it, a readable error is returned.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use kinovna_extensions::{ExtError, ExtResult};
use tokio::sync::Mutex;

use crate::parse;

pub const DEFAULT_BASE: &str = "https://www.csfd.cz";
const TIMEOUT: Duration = Duration::from_secs(30);
/// Shortest gap between two ČSFD queries.
const SPACING: Duration = Duration::from_millis(1500);
/// How long a downloaded page is valid.
const CACHE_TTL: Duration = Duration::from_secs(30 * 60);
const CACHE_MAX: usize = 300;
/// At most this many episode list pages (500 each).
const MAX_EPISODE_PAGES: usize = 10;
const USER_AGENT: &str = concat!(
    "Kinovna-CSFD/",
    env!("CARGO_PKG_VERSION"),
    " (home media server; https://github.com/Kinovna/kinovna)"
);

struct Gate {
    last: Option<Instant>,
    cache: HashMap<String, (Instant, String)>,
}

pub struct Site {
    http: reqwest::Client,
    gate: Mutex<Gate>,
}

impl Default for Site {
    fn default() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .user_agent(USER_AGENT)
                .build()
                .expect("reqwest client"),
            gate: Mutex::new(Gate {
                last: None,
                cache: HashMap::new(),
            }),
        }
    }
}

/// `q` into the URL (percent-encoded UTF-8).
fn encode(q: &str) -> String {
    q.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".to_owned(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn digits(id: &str) -> ExtResult<&str> {
    if !id.is_empty() && id.len() <= 12 && id.bytes().all(|b| b.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(ExtError::NotFound)
    }
}

impl Site {
    /// Page `path` (starts with `/`) from ČSFD, from the cache if fresh.
    pub async fn page(&self, base: &str, path: &str) -> ExtResult<String> {
        let url = format!("{}{path}", base.trim_end_matches('/'));
        let mut gate = self.gate.lock().await;
        if let Some((at, body)) = gate.cache.get(&url)
            && at.elapsed() < CACHE_TTL
        {
            return Ok(body.clone());
        }
        if let Some(last) = gate.last {
            let wait = SPACING.saturating_sub(last.elapsed());
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
        let result = self.download(&url).await;
        gate.last = Some(Instant::now());
        let body = result?;
        if gate.cache.len() >= CACHE_MAX {
            gate.cache.retain(|_, (at, _)| at.elapsed() < CACHE_TTL);
            if gate.cache.len() >= CACHE_MAX {
                gate.cache.clear();
            }
        }
        gate.cache.insert(url, (Instant::now(), body.clone()));
        Ok(body)
    }

    async fn download(&self, url: &str) -> ExtResult<String> {
        let res = self
            .http
            .get(url)
            .header("accept", "text/html")
            .header("accept-language", "cs")
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("ČSFD: {e}")))?;
        let status = res.status();
        if status.as_u16() == 404 {
            return Err(ExtError::NotFound);
        }
        if status.as_u16() == 429 {
            return Err(ExtError::Unavailable(
                "ČSFD asks to slow down (429), try again later".into(),
            ));
        }
        if !status.is_success() {
            return Err(ExtError::Unavailable(format!("ČSFD: HTTP {status}")));
        }
        let body = res
            .text()
            .await
            .map_err(|e| ExtError::Unavailable(format!("ČSFD: {e}")))?;
        if parse::is_challenge(&body) {
            return Err(ExtError::Unavailable(
                "ČSFD is asking for a browser check right now, try again later or use another source"
                    .into(),
            ));
        }
        Ok(body)
    }

    pub async fn search(&self, base: &str, query: &str) -> ExtResult<String> {
        self.page(base, &format!("/hledat/?q={}", encode(query.trim())))
            .await
    }

    pub async fn overview(&self, base: &str, id: &str) -> ExtResult<String> {
        self.page(base, &format!("/film/{}/prehled/", digits(id)?))
            .await
    }

    /// All episodes of a series (list pages of 500).
    pub async fn episodes(&self, base: &str, id: &str) -> ExtResult<parse::Episodes> {
        let mut path = format!("/film/{}/epizody/", digits(id)?);
        let mut all = parse::Episodes::default();
        for _ in 0..MAX_EPISODE_PAGES {
            let page = parse::episodes(&self.page(base, &path).await?);
            all.episodes.extend(page.episodes);
            for season in page.seasons {
                if !all.seasons.iter().any(|(n, _)| *n == season.0) {
                    all.seasons.push(season);
                }
            }
            match page.next_page {
                Some(next) if next.starts_with('/') && next != path => path = next,
                _ => break,
            }
        }
        Ok(all)
    }

    pub async fn creator(&self, base: &str, id: &str) -> ExtResult<String> {
        self.page(base, &format!("/tvurce/{}/biografie/", digits(id)?))
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn query_encoding() {
        assert_eq!(encode("Pelíšky 1999"), "Pel%C3%AD%C5%A1ky+1999");
        assert_eq!(encode("a&b=c"), "a%26b%3Dc");
    }

    #[tokio::test]
    async fn caches_pages_and_reports_bot_check() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/hledat/"))
            .and(query_param("q", "pelíšky"))
            .and(header("user-agent", USER_AGENT))
            .respond_with(ResponseTemplate::new(200).set_body_string("<html>ok</html>"))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/film/1/prehled/"))
            .respond_with(ResponseTemplate::new(200).set_body_string(
                r#"<script id="anubis_challenge" type="application/json">{}</script>"#,
            ))
            .mount(&server)
            .await;
        let site = Site::default();
        assert_eq!(
            site.search(&server.uri(), "pelíšky").await.unwrap(),
            "<html>ok</html>"
        );
        // second time from the cache (the mock expects a single query)
        site.search(&server.uri(), "pelíšky").await.unwrap();
        let err = site.overview(&server.uri(), "1").await.unwrap_err();
        assert!(matches!(err, ExtError::Unavailable(m) if m.contains("browser check")));
        assert!(matches!(
            site.overview(&server.uri(), "1/../x").await,
            Err(ExtError::NotFound)
        ));
    }
}
