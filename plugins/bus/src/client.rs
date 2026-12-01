//! Calls to another plugin's local API (same server).

use std::path::Path;
use std::time::Duration;

use kinovna_extensions::{ExtError, ExtResult};
use reqwest::{Method, StatusCode};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{ApiInfo, api_file};

/// Adding waits for metadata (torrent at most 45 s), the NZB download from the indexer, searching all
/// indexers, etc.
const TIMEOUT: Duration = Duration::from_secs(60);

/// Plugin local API client.
#[derive(Clone)]
pub struct LocalClient {
    info: ApiInfo,
    http: reqwest::Client,
    plugin: String,
}

impl LocalClient {
    /// API of plugin `plugin` next to the calling plugin's data folder (the process working folder)
    /// in version `version` of its own interface. The file is read on creation, so after a plugin
    /// restart (new port and token) it is enough to create the client again.
    pub fn discover(plugin: &str, version: u32) -> ExtResult<Self> {
        let data_dir = std::env::current_dir().map_err(|e| ExtError::Other(e.to_string()))?;
        let file = api_file(&data_dir, plugin).ok_or_else(|| not_installed(plugin))?;
        let client = Self::from_file(plugin, &file)?;
        if client.info.version != version {
            return Err(ExtError::Unavailable(format!(
                "unsupported {plugin} API version {} (expected {version})",
                client.info.version
            )));
        }
        Ok(client)
    }

    /// Client from a specific `api.json`.
    pub fn from_file(plugin: &str, file: &Path) -> ExtResult<Self> {
        let text = std::fs::read_to_string(file).map_err(|_| not_installed(plugin))?;
        let info: ApiInfo = serde_json::from_str(&text)
            .map_err(|e| ExtError::Other(format!("invalid {plugin} API file: {e}")))?;
        let http = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .no_proxy()
            .build()
            .map_err(|e| ExtError::Other(e.to_string()))?;
        Ok(Self {
            info,
            http,
            plugin: plugin.to_owned(),
        })
    }

    /// What the plugin announced in `api.json`.
    pub fn info(&self) -> &ApiInfo {
        &self.info
    }

    /// Plugin ID.
    pub fn plugin(&self) -> &str {
        &self.plugin
    }

    async fn send<B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> ExtResult<reqwest::Response> {
        let mut request = self
            .http
            .request(method, format!("{}{path}", self.info.url))
            .bearer_auth(&self.info.token);
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.map_err(|e| {
            ExtError::Unavailable(format!("{} plugin is not reachable: {e}", self.plugin))
        })?;
        let status = response.status();
        if status.is_success() {
            return Ok(response);
        }
        let message = response
            .json::<serde_json::Value>()
            .await
            .ok()
            .and_then(|v| v["error"].as_str().map(str::to_owned))
            .unwrap_or_else(|| status.to_string());
        Err(match status {
            StatusCode::NOT_FOUND => ExtError::NotFound,
            StatusCode::BAD_REQUEST => ExtError::Invalid(message),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => ExtError::Unauthorized(message),
            StatusCode::SERVICE_UNAVAILABLE => ExtError::Unavailable(message),
            _ => ExtError::Other(message),
        })
    }

    /// Call with a JSON response.
    pub async fn call<T: DeserializeOwned, B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> ExtResult<T> {
        self.send(method, path, body)
            .await?
            .json()
            .await
            .map_err(|e| ExtError::Other(format!("invalid {} API response: {e}", self.plugin)))
    }

    /// Call without a response.
    pub async fn call_empty<B: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&B>,
    ) -> ExtResult<()> {
        self.send(method, path, body).await.map(|_| ())
    }
}

/// `reqwest::Method` for clients on top of [`LocalClient`].
pub use reqwest::Method as HttpMethod;

fn not_installed(plugin: &str) -> ExtError {
    ExtError::Unavailable(format!(
        "the {plugin} plugin is not installed or not running"
    ))
}
