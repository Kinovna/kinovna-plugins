//! REST client of SubTranslate (svsub.net) – `/api/v1/jobs` (svsub-net `docs/api-automation.md`).
//! The token is passed per request (every user has their own) and is never logged.

use std::sync::LazyLock;
use std::time::Duration;

use regex::Regex;
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;

pub const DEFAULT_BASE_URL: &str = "https://svsub.net";

/// AI providers SubTranslate supports (the key is stored at svsub.net, BYOK).
pub const PROVIDERS: [&str; 4] = ["gemini", "openai", "anthropic", "deepseek"];

/// Job states on the SubTranslate side.
pub mod status {
    pub const PENDING: &str = "pending";
    pub const TRANSLATING: &str = "translating";
    pub const DONE: &str = "done";
    pub const ERROR: &str = "error";
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateJob<'a> {
    pub file_name: &'a str,
    pub content: &'a str,
    pub provider: &'a str,
    pub target_lang: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source_lang: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub system_prompt: Option<&'a str>,
    pub auto_start: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatedJob {
    pub id: String,
    #[serde(default)]
    pub cue_count: u32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteJob {
    pub id: String,
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub target_lang: Option<String>,
    #[serde(default)]
    pub cue_count: u32,
    #[serde(default)]
    pub translated_count: u32,
    #[serde(default)]
    pub progress: i64,
    #[serde(default)]
    pub error_message: Option<String>,
    #[serde(default)]
    pub download_url: Option<String>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub created_at: Option<OffsetDateTime>,
}

#[derive(Debug, Deserialize)]
struct JobList {
    #[serde(default)]
    jobs: Vec<RemoteJob>,
}

/// API error (`{ message, code, reference }`); decisions are made by `code`, not by the HTTP status.
#[derive(Debug, Clone)]
pub struct ApiError {
    /// `None` = network error (no response).
    pub status: Option<StatusCode>,
    pub code: String,
    pub message: String,
    pub reference: Option<String>,
}

static RETRY_IN: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)Retry in (\d+)\s*s").expect("regex"));

impl ApiError {
    fn network(err: &reqwest::Error) -> Self {
        let message = if err.is_timeout() {
            "connection timed out".to_owned()
        } else {
            // the token travels in a header, the URL carries nothing secret
            err.to_string()
        };
        Self {
            status: None,
            code: "network".into(),
            message,
            reference: None,
        }
    }

    pub fn is_auth(&self) -> bool {
        self.status == Some(StatusCode::UNAUTHORIZED)
    }

    pub fn is_rate_limited(&self) -> bool {
        self.status == Some(StatusCode::TOO_MANY_REQUESTS)
    }

    /// Network error or 5xx: worth retrying with a backoff.
    pub fn is_transient(&self) -> bool {
        self.status.is_none_or(|s| s.is_server_error())
    }

    pub fn is_not_found(&self) -> bool {
        self.status == Some(StatusCode::NOT_FOUND)
    }

    /// The server sends no `Retry-After`, the wait is in the message ("Retry in Ns"); fallback 60 s.
    pub fn retry_after(&self) -> Duration {
        RETRY_IN
            .captures(&self.message)
            .and_then(|c| c[1].parse::<u64>().ok())
            .map_or(Duration::from_secs(60), |s| Duration::from_secs(s.max(1)))
    }

    /// Message with the reference of a server error (paired with the server log).
    pub fn describe(&self) -> String {
        match &self.reference {
            Some(r) => format!("{} (reference {r})", self.message),
            None => self.message.clone(),
        }
    }

    async fn from_response(res: reqwest::Response) -> Self {
        let status = res.status();
        let raw = res.text().await.unwrap_or_default();
        if let Ok(body) = serde_json::from_str::<Value>(&raw)
            && let Some(code) = body.get("code").and_then(Value::as_str)
        {
            let message = body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or(code)
                .to_owned();
            return Self {
                status: Some(status),
                code: code.to_owned(),
                message,
                reference: body
                    .get("reference")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            };
        }
        // 413 without a JSON body = the server (BODY_SIZE_LIMIT) refused it before the application
        if status == StatusCode::PAYLOAD_TOO_LARGE {
            return Self {
                status: Some(status),
                code: "body_too_large".into(),
                message: "the file is larger than the SubTranslate server accepts right now".into(),
                reference: None,
            };
        }
        Self {
            status: Some(status),
            code: format!("http_{}", status.as_u16()),
            message: format!(
                "HTTP {} {}",
                status.as_u16(),
                status.canonical_reason().unwrap_or("")
            )
            .trim_end()
            .to_owned(),
            reference: None,
        }
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.describe())
    }
}

pub type ApiResult<T> = Result<T, ApiError>;

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
}

impl Default for Client {
    fn default() -> Self {
        Self::new()
    }
}

impl Client {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(60))
                .user_agent(concat!("Kinovna-SubTranslate/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("http client"),
        }
    }

    pub async fn create_job(
        &self,
        base: &str,
        token: &str,
        job: &CreateJob<'_>,
    ) -> ApiResult<CreatedJob> {
        self.json(base, token, Method::POST, "/api/v1/jobs", Some(job))
            .await
    }

    pub async fn job(&self, base: &str, token: &str, id: &str) -> ApiResult<RemoteJob> {
        let path = format!("/api/v1/jobs/{}", encode(id));
        self.json(base, token, Method::GET, &path, None::<&()>)
            .await
    }

    pub async fn jobs(&self, base: &str, token: &str, limit: u32) -> ApiResult<Vec<RemoteJob>> {
        let path = format!("/api/v1/jobs?limit={limit}");
        let list: JobList = self
            .json(base, token, Method::GET, &path, None::<&()>)
            .await?;
        Ok(list.jobs)
    }

    /// Starts the translation. Only for the states `pending` and `error`: on `done` it would spend AI credit again.
    pub async fn start(&self, base: &str, token: &str, id: &str) -> ApiResult<()> {
        let path = format!("/api/v1/jobs/{}/translate", encode(id));
        self.send(base, token, Method::POST, &path, None::<&()>)
            .await
            .map(drop)
    }

    pub async fn delete(&self, base: &str, token: &str, id: &str) -> ApiResult<()> {
        let path = format!("/api/v1/jobs/{}", encode(id));
        self.send(base, token, Method::DELETE, &path, None::<&()>)
            .await
            .map(drop)
    }

    /// Translated subtitles (always UTF-8). `url` is the relative `downloadUrl` from `GET /jobs/{id}`.
    pub async fn download(&self, base: &str, token: &str, url: &str) -> ApiResult<Vec<u8>> {
        let res = self
            .send(base, token, Method::GET, url, None::<&()>)
            .await?;
        res.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| ApiError::network(&e))
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        base: &str,
        token: &str,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> ApiResult<T> {
        let res = self.send(base, token, method, path, body).await?;
        let status = res.status();
        res.json::<T>().await.map_err(|e| ApiError {
            status: Some(status),
            code: "invalid_response".into(),
            message: format!("unexpected response from SubTranslate: {e}"),
            reference: None,
        })
    }

    async fn send(
        &self,
        base: &str,
        token: &str,
        method: Method,
        path: &str,
        body: Option<&impl Serialize>,
    ) -> ApiResult<reqwest::Response> {
        let url = url(base, path)?;
        // without Accept: application/json SvelteKit would return errors outside the API as HTML
        let mut req = self
            .http
            .request(method, url)
            .bearer_auth(token)
            .header(reqwest::header::ACCEPT, "application/json");
        if let Some(body) = body {
            req = req.json(body);
        }
        let res = req.send().await.map_err(|e| ApiError::network(&e))?;
        if res.status().is_success() {
            Ok(res)
        } else {
            Err(ApiError::from_response(res).await)
        }
    }
}

/// Address of an API path; a relative `downloadUrl` is joined with the base, an absolute one must lead to the same server
/// (the token must not leave for another host).
fn url(base: &str, path: &str) -> ApiResult<String> {
    let base = base.trim_end_matches('/');
    if path.starts_with('/') && !path.starts_with("//") {
        return Ok(format!("{base}{path}"));
    }
    let same_host = path
        .strip_prefix(base)
        .is_some_and(|rest| rest.starts_with('/'));
    if same_host {
        Ok(path.to_owned())
    } else {
        Err(ApiError {
            status: None,
            code: "invalid_url".into(),
            message: "download link points outside the SubTranslate server".into(),
            reference: None,
        })
    }
}

fn encode(id: &str) -> String {
    id.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_retry_wait_from_message() {
        let err = ApiError {
            status: Some(StatusCode::TOO_MANY_REQUESTS),
            code: "rate_limited".into(),
            message: "Too many requests. Retry in 17 s.".into(),
            reference: None,
        };
        assert_eq!(err.retry_after(), Duration::from_secs(17));
        let err = ApiError {
            message: "slow down".into(),
            ..err
        };
        assert_eq!(err.retry_after(), Duration::from_secs(60));
    }

    #[test]
    fn keeps_the_token_on_the_server() {
        let base = "https://svsub.net";
        assert_eq!(
            url(base, "/api/v1/jobs/x/download").unwrap(),
            "https://svsub.net/api/v1/jobs/x/download"
        );
        assert!(url(base, "https://svsub.net/api/v1/jobs/x/download").is_ok());
        assert!(url(base, "https://evil.example/api").is_err());
        assert!(url(base, "https://svsub.net.evil.example/api").is_err());
        assert!(url(base, "//evil.example/api").is_err());
    }

    #[test]
    fn job_ids_stay_in_the_path() {
        assert_eq!(encode("3f2c-ab_1"), "3f2c-ab_1");
        assert_eq!(encode("../x?y"), "xy");
    }
}
