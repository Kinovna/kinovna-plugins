//! Client of the Kinovna REST API (`/api/v1`) the plugin translates Jellyfin calls to. Every call
//! runs with the signed-in user's own token, so Kinovna applies that user's permissions.

use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::error::{ApiError, ApiResult};

const API: &str = "/api/v1";

/// Tokens of a Kinovna sign-in (`POST /auth/login`, `POST /auth/refresh`).
#[derive(Debug, Clone, Deserialize)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    pub expires_in: i64,
    pub user: KinovnaUser,
}

#[derive(Debug, Clone, Deserialize)]
pub struct KinovnaUser {
    pub id: uuid::Uuid,
    pub display_name: String,
    #[serde(default)]
    pub language: Option<String>,
}

pub struct Kinovna {
    http: reqwest::Client,
    /// Without the trailing `/` (`http://127.0.0.1:8096`).
    base: String,
}

impl Kinovna {
    pub fn new(base: &str) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .user_agent(concat!("Kinovna-JellyfinApi/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_default();
        Self {
            http,
            base: base.trim_end_matches('/').to_owned(),
        }
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        device: &str,
        platform: &str,
        version: &str,
        client_ip: Option<&str>,
    ) -> ApiResult<Tokens> {
        let body = json!({
            "username": username,
            "password": password,
            "device": { "name": device, "platform": platform, "app_version": version },
        });
        let mut req = self
            .http
            .post(format!("{}{API}/auth/login", self.base))
            .json(&body)
            .timeout(Duration::from_secs(30));
        // Kinovna trusts the header from a local proxy: the device shows the app's address
        if let Some(ip) = client_ip {
            req = req.header("x-forwarded-for", ip);
        }
        let res = req.send().await.map_err(unreachable)?;
        parse(res).await
    }

    pub async fn refresh(&self, refresh_token: &str) -> ApiResult<Tokens> {
        let res = self
            .http
            .post(format!("{}{API}/auth/refresh", self.base))
            .json(&json!({ "refresh_token": refresh_token }))
            .timeout(Duration::from_secs(30))
            .send()
            .await
            .map_err(unreachable)?;
        parse(res).await
    }

    /// `GET` with a query, JSON response.
    pub async fn get(&self, token: &str, path: &str, query: &[(&str, String)]) -> ApiResult<Value> {
        let res = self
            .http
            .get(format!("{}{API}{path}", self.base))
            .bearer_auth(token)
            .query(query)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(unreachable)?;
        parse(res).await
    }

    /// Call with an optional JSON body; the response body is ignored.
    pub async fn send(
        &self,
        method: reqwest::Method,
        token: &str,
        path: &str,
        body: Option<Value>,
    ) -> ApiResult<()> {
        let mut req = self
            .http
            .request(method, format!("{}{API}{path}", self.base))
            .bearer_auth(token)
            .timeout(Duration::from_secs(30));
        if let Some(body) = body {
            req = req.json(&body);
        }
        let res = req.send().await.map_err(unreachable)?;
        check(res).await.map(|_| ())
    }

    pub async fn logout(&self, token: &str) {
        let _ = self
            .http
            .post(format!("{}{API}/auth/logout", self.base))
            .bearer_auth(token)
            .timeout(Duration::from_secs(10))
            .send()
            .await;
    }

    /// Stream of a file (`/stream/{id}`) with the client's `Range` headers; the response is passed
    /// on as it is.
    pub async fn stream(
        &self,
        token: &str,
        file_id: uuid::Uuid,
        head: bool,
        headers: &HeaderMap,
    ) -> ApiResult<reqwest::Response> {
        let method = if head {
            reqwest::Method::HEAD
        } else {
            reqwest::Method::GET
        };
        let mut req = self
            .http
            .request(method, format!("{}{API}/stream/{file_id}", self.base))
            .bearer_auth(token);
        for name in ["range", "if-range"] {
            if let Some(value) = headers.get(name) {
                req = req.header(name, value.clone());
            }
        }
        let res = req.send().await.map_err(unreachable)?;
        check(res).await
    }

    /// Image by the signed relative URL from Kinovna (`/api/v1/images/…?uid=…&sig=…`).
    pub async fn image(&self, signed: &str, width: Option<u32>) -> ApiResult<reqwest::Response> {
        let mut url = format!("{}{signed}", self.base);
        if let Some(w) = width {
            url.push(if url.contains('?') { '&' } else { '?' });
            url.push_str(&format!("w={w}"));
        }
        let res = self
            .http
            .get(url)
            .timeout(Duration::from_secs(60))
            .send()
            .await
            .map_err(unreachable)?;
        check(res).await
    }
}

fn unreachable(err: reqwest::Error) -> ApiError {
    ApiError::new(
        StatusCode::BAD_GATEWAY,
        format!("Kinovna is not reachable: {err}"),
    )
}

async fn check(res: reqwest::Response) -> ApiResult<reqwest::Response> {
    let status = res.status();
    if status.is_success() || status == reqwest::StatusCode::PARTIAL_CONTENT {
        return Ok(res);
    }
    let text = res.text().await.unwrap_or_default();
    let message = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
        .unwrap_or(text);
    let status = StatusCode::from_u16(status.as_u16()).unwrap_or(StatusCode::BAD_GATEWAY);
    Err(ApiError::new(status, message))
}

async fn parse<T: serde::de::DeserializeOwned>(res: reqwest::Response) -> ApiResult<T> {
    check(res)
        .await?
        .json::<T>()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, format!("Kinovna response: {e}")))
}
