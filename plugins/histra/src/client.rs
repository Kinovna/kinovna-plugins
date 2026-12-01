//! HTTP client for Histra.net (Tracking API): the user's Bearer token, readable errors,
//! one retry after `429`.

use std::time::Duration;

use kinovna_extensions::{ExtError, ExtResult};
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;

use kinovna_plugin_sdk::Host;

use crate::{BASE_URL, DEFAULT_BASE_URL};

const TIMEOUT: Duration = Duration::from_secs(10);
/// Bulk ID translation (Histra imports unknown titles from TMDb).
const SLOW_TIMEOUT: Duration = Duration::from_secs(90);
/// Longest wait for `Retry-After`.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(5);

pub struct Client {
    http: reqwest::Client,
    host: Host,
}

impl Client {
    pub fn new(host: Host) -> Self {
        Self {
            http: reqwest::Client::builder()
                .timeout(TIMEOUT)
                .user_agent(concat!("Kinovna/", env!("CARGO_PKG_VERSION")))
                .build()
                .expect("reqwest client"),
            host,
        }
    }

    /// Service address from the server settings (via the host API, a change applies immediately).
    async fn base_url(&self) -> String {
        self.host
            .setting_str(BASE_URL)
            .await
            .ok()
            .flatten()
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned())
            .trim_end_matches('/')
            .to_owned()
    }

    /// Request with a JSON body; an empty response = `Value::Null`.
    pub async fn send(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> ExtResult<Value> {
        self.send_with(token, method, path, body, TIMEOUT).await
    }

    /// A POST that may take longer on Histra (bulk ID translation with an import from TMDb).
    pub async fn post_slow(&self, token: &str, path: &str, body: &Value) -> ExtResult<Value> {
        self.send_with(token, Method::POST, path, Some(body), SLOW_TIMEOUT)
            .await
    }

    async fn send_with(
        &self,
        token: &str,
        method: Method,
        path: &str,
        body: Option<&Value>,
        timeout: Duration,
    ) -> ExtResult<Value> {
        let url = format!("{}{path}", self.base_url().await);
        for attempt in 0..2 {
            let mut req = self
                .http
                .request(method.clone(), &url)
                .timeout(timeout)
                .bearer_auth(token)
                .header("accept", "application/json");
            if let Some(body) = body {
                req = req.json(body);
            }
            let res = req
                .send()
                .await
                .map_err(|e| ExtError::Unavailable(format!("Histra is not reachable: {e}")))?;
            let status = res.status();
            if status == StatusCode::TOO_MANY_REQUESTS && attempt == 0 {
                let wait = res
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .map_or(Duration::from_secs(1), Duration::from_secs)
                    .min(MAX_RETRY_WAIT);
                tokio::time::sleep(wait).await;
                continue;
            }
            let text = res.text().await.unwrap_or_default();
            return match status {
                s if s.is_success() => Ok(serde_json::from_str(&text).unwrap_or(Value::Null)),
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ExtError::Unauthorized(
                    "Histra rejected the token (check it in Profile → Connected services)".into(),
                )),
                StatusCode::NOT_FOUND => Err(ExtError::NotFound),
                s if s.is_client_error() => Err(ExtError::Invalid(format!(
                    "Histra: {s} {}",
                    text.chars().take(200).collect::<String>()
                ))),
                s => Err(ExtError::Unavailable(format!("Histra: {s}"))),
            };
        }
        Err(ExtError::Unavailable("Histra: too many requests".into()))
    }

    pub async fn get<T: DeserializeOwned>(&self, token: &str, path: &str) -> ExtResult<T> {
        let value = self.send(token, Method::GET, path, None).await?;
        serde_json::from_value(value)
            .map_err(|e| ExtError::Unavailable(format!("Histra: unexpected response: {e}")))
    }
}
