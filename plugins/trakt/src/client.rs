//! HTTP client for Trakt API v2: application headers (`trakt-api-key`), the user's Bearer token,
//! readable errors, one retry after `429` and at most one write (POST) per second.

use std::time::{Duration, Instant};

use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::Host;
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::{API_URL, CLIENT_ID, CLIENT_SECRET, DEFAULT_API_URL};

const TIMEOUT: Duration = Duration::from_secs(15);
/// Longest wait for `Retry-After`.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(10);
/// Trakt allows a signed-in user one write per second.
const POST_INTERVAL: Duration = Duration::from_millis(1000);

pub struct Client {
    http: reqwest::Client,
    host: Host,
    last_post: Mutex<Option<Instant>>,
}

/// Response: status and body (empty = `Null`).
pub struct Response {
    pub status: StatusCode,
    pub body: Value,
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
            last_post: Mutex::new(None),
        }
    }

    async fn setting(&self, key: &str) -> Option<String> {
        self.host
            .setting_str(key)
            .await
            .ok()
            .flatten()
            .filter(|v| !v.trim().is_empty())
    }

    async fn base_url(&self) -> String {
        self.setting(API_URL)
            .await
            .unwrap_or_else(|| DEFAULT_API_URL.to_owned())
            .trim_end_matches('/')
            .to_owned()
    }

    /// Application Client ID (server setting).
    pub async fn client_id(&self) -> ExtResult<String> {
        self.setting(CLIENT_ID).await.ok_or_else(|| {
            ExtError::NotConfigured(
                "Trakt is not set up yet: an administrator has to enter the Trakt app Client ID and Secret in Plugins → Trakt → Settings".into(),
            )
        })
    }

    pub async fn client_secret(&self) -> ExtResult<String> {
        self.setting(CLIENT_SECRET).await.ok_or_else(|| {
            ExtError::NotConfigured(
                "The Trakt app Client Secret is missing in the plugin settings".into(),
            )
        })
    }

    async fn throttle_post(&self) {
        let mut last = self.last_post.lock().await;
        if let Some(at) = *last {
            let elapsed = at.elapsed();
            if elapsed < POST_INTERVAL {
                tokio::time::sleep(POST_INTERVAL - elapsed).await;
            }
        }
        *last = Some(Instant::now());
    }

    /// Request without converting the status to an error (e.g. for OAuth, where the status carries the result).
    pub async fn raw(
        &self,
        token: Option<&str>,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> ExtResult<Response> {
        let url = format!("{}{path}", self.base_url().await);
        let client_id = self.client_id().await?;
        for attempt in 0..2 {
            if method == Method::POST && token.is_some() {
                self.throttle_post().await;
            }
            let mut req = self
                .http
                .request(method.clone(), &url)
                .header("trakt-api-version", "2")
                .header("trakt-api-key", &client_id)
                .header("accept", "application/json");
            if let Some(token) = token {
                req = req.bearer_auth(token);
            }
            if let Some(body) = body {
                req = req.json(body);
            }
            let res = req
                .send()
                .await
                .map_err(|e| ExtError::Unavailable(format!("Trakt is not reachable: {e}")))?;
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
            return Ok(Response {
                status,
                body: serde_json::from_str(&text).unwrap_or(Value::Null),
            });
        }
        Err(ExtError::Unavailable("Trakt: too many requests".into()))
    }

    /// Request; an error status = error.
    pub async fn send(
        &self,
        token: Option<&str>,
        method: Method,
        path: &str,
        body: Option<&Value>,
    ) -> ExtResult<Value> {
        let res = self.raw(token, method, path, body).await?;
        match res.status {
            s if s.is_success() => Ok(res.body),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ExtError::Unauthorized(
                "Trakt rejected the sign-in (connect the account again in My plugins)".into(),
            )),
            StatusCode::NOT_FOUND => Err(ExtError::NotFound),
            s if s.is_client_error() => Err(ExtError::Invalid(format!(
                "Trakt: {s} {}",
                res.body.to_string().chars().take(200).collect::<String>()
            ))),
            s => Err(ExtError::Unavailable(format!("Trakt: {s}"))),
        }
    }

    pub async fn get<T: DeserializeOwned>(&self, token: Option<&str>, path: &str) -> ExtResult<T> {
        let value = self.send(token, Method::GET, path, None).await?;
        serde_json::from_value(value)
            .map_err(|e| ExtError::Unavailable(format!("Trakt: unexpected response: {e}")))
    }

    pub async fn post(&self, token: &str, path: &str, body: &Value) -> ExtResult<Value> {
        self.send(Some(token), Method::POST, path, Some(body)).await
    }
}
