//! HTTP client for the Jellyfin API: signing in with the administrator's API key (header `Authorization:
//! MediaBrowser ... Token="..."`), `/Items` pagination and readable errors.

use std::time::Duration;

use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::Host;
use reqwest::StatusCode;
use serde::de::DeserializeOwned;

use crate::model::{Item, ItemsPage, SystemInfo, User, VirtualFolder};
use crate::{API_KEY, URL};

const TIMEOUT: Duration = Duration::from_secs(60);
/// Items per `/Items` page.
const PAGE: usize = 100;

pub struct Client {
    http: reqwest::Client,
    host: Host,
}

/// Connection to the server (address and key from settings).
pub struct Conn<'a> {
    client: &'a Client,
    base: String,
    auth: String,
}

/// Items query (`/Items`); Jellyfin parameters without pagination.
#[derive(Default, Clone)]
pub struct Query {
    pub user_id: Option<String>,
    pub types: &'static str,
    pub fields: &'static str,
    /// `IsPlayed`, `IsResumable`, `IsFavorite`.
    pub filters: Option<&'static str>,
    /// With image tags (`ImageTags`, `BackdropImageTags`).
    pub images: bool,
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

    async fn setting(&self, key: &str) -> ExtResult<Option<String>> {
        Ok(self
            .host
            .setting_str(key)
            .await?
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()))
    }

    /// Connection per settings; without an address or key `NotConfigured`.
    pub async fn conn(&self) -> ExtResult<Conn<'_>> {
        let not_set = || {
            ExtError::NotConfigured(
                "Jellyfin is not set up yet: enter the server address and an API key in Plugins → Jellyfin → Settings".into(),
            )
        };
        let base = self.setting(URL).await?.ok_or_else(not_set)?;
        let key = self.setting(API_KEY).await?.ok_or_else(not_set)?;
        Ok(Conn {
            client: self,
            base: base.trim_end_matches('/').to_owned(),
            auth: format!(
                r#"MediaBrowser Client="Kinovna", Device="Kinovna server", DeviceId="kinovna-plugin-jellyfin", Version="{}", Token="{key}""#,
                env!("CARGO_PKG_VERSION")
            ),
        })
    }
}

impl Conn<'_> {
    /// Jellyfin server address (without a trailing slash).
    pub fn base(&self) -> &str {
        &self.base
    }

    pub async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> ExtResult<T> {
        let res = self
            .client
            .http
            .get(format!("{}{path}", self.base))
            .header("authorization", &self.auth)
            .header("accept", "application/json")
            .query(query)
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("Jellyfin is not reachable: {e}")))?;
        match res.status() {
            s if s.is_success() => res
                .json()
                .await
                .map_err(|e| ExtError::Unavailable(format!("Jellyfin: unexpected response: {e}"))),
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Err(ExtError::Unauthorized(
                "Jellyfin rejected the API key (create one in Jellyfin: Dashboard → API Keys)"
                    .into(),
            )),
            StatusCode::NOT_FOUND => Err(ExtError::NotFound),
            s => Err(ExtError::Unavailable(format!("Jellyfin: {s}"))),
        }
    }

    pub async fn system_info(&self) -> ExtResult<SystemInfo> {
        self.get("/System/Info", &[]).await
    }

    pub async fn users(&self) -> ExtResult<Vec<User>> {
        self.get("/Users", &[]).await
    }

    /// Library folders (paths as Jellyfin sees them).
    pub async fn library_folders(&self) -> ExtResult<Vec<String>> {
        let folders: Vec<VirtualFolder> = self.get("/Library/VirtualFolders", &[]).await?;
        Ok(folders.into_iter().flat_map(|f| f.locations).collect())
    }

    /// A page of items; a connection outage (proxy, network) is retried twice before the synchronization
    /// ends with an error.
    async fn page(&self, params: &[(&str, String)]) -> ExtResult<ItemsPage> {
        let mut attempt = 0;
        loop {
            attempt += 1;
            match self.get::<ItemsPage>("/Items", params).await {
                Err(ExtError::Unavailable(err)) if attempt < 3 => {
                    tracing::debug!(attempt, error = %err, "jellyfin page failed, retrying");
                    tokio::time::sleep(Duration::from_secs(5 * attempt)).await;
                }
                result => return result,
            }
        }
    }

    /// All items of a query (page by page).
    pub async fn items(&self, q: &Query) -> ExtResult<Vec<Item>> {
        let mut out = Vec::new();
        loop {
            let mut params: Vec<(&str, String)> = vec![
                ("Recursive", "true".into()),
                ("IncludeItemTypes", q.types.into()),
                ("Fields", q.fields.into()),
                ("SortBy", "DateCreated,SortName".into()),
                ("SortOrder", "Ascending".into()),
                ("EnableImages", q.images.to_string()),
                ("StartIndex", out.len().to_string()),
                ("Limit", PAGE.to_string()),
            ];
            if let Some(user) = &q.user_id {
                params.push(("userId", user.clone()));
                params.push(("EnableUserData", "true".into()));
            }
            if let Some(filters) = q.filters {
                params.push(("Filters", filters.into()));
            }
            let page = self.page(&params).await?;
            let count = page.items.len();
            out.extend(page.items);
            if count < PAGE || out.len() >= page.total_record_count {
                return Ok(out);
            }
        }
    }
}
