//! Finding other plugins' services and calling them.
//!
//! ```no_run
//! # async fn example(root_id: uuid::Uuid) -> kinovna_extensions::ExtResult<()> {
//! use kinovna_plugin_bus::download::{self, AddRequest, Source};
//! use kinovna_plugin_bus::peers;
//!
//! for peer in peers::discover(download::SERVICE)? {
//!     let info = peer.download_info().await?;
//!     if info.accepts.iter().any(|k| k == download::kind::MAGNET) {
//!         let source = Source::url(download::kind::MAGNET, "magnet:?xt=urn:btih:…");
//!         peer.add(&AddRequest {
//!             source,
//!             root_id,
//!             path: "Downloads".into(),
//!             paused: false,
//!             user: None,
//!             lang: None,
//!             origin: Some("my-plugin".into()),
//!         })
//!         .await?;
//!     }
//! }
//! # Ok(()) }
//! ```

use std::path::Path;

use kinovna_extensions::{ExtError, ExtResult};

use crate::client::{HttpMethod, LocalClient};
use crate::download::{AddRequest, BackendInfo, Item};
use crate::search::{ProviderInfo, Query, Results};
use crate::tracks::{StripOutcome, StripRequest};
use crate::{API_FILE, plugins_dir};

/// Another plugin with a bus service.
#[derive(Clone)]
pub struct Peer {
    client: LocalClient,
}

const NONE: Option<&()> = None;

impl Peer {
    /// Plugin ID (folder in `plugins/`).
    pub fn plugin(&self) -> &str {
        self.client.plugin()
    }

    /// Human-readable plugin name.
    pub fn name(&self) -> &str {
        let name = &self.client.info().name;
        if name.is_empty() { self.plugin() } else { name }
    }

    pub fn offers(&self, service: &str) -> bool {
        self.client.info().offers(service)
    }

    pub async fn download_info(&self) -> ExtResult<BackendInfo> {
        self.client
            .call(HttpMethod::GET, "/bus/v1/download", NONE)
            .await
    }

    pub async fn list(&self) -> ExtResult<Vec<Item>> {
        self.client
            .call(HttpMethod::GET, "/bus/v1/download/items", NONE)
            .await
    }

    pub async fn get(&self, id: &str) -> ExtResult<Item> {
        self.client
            .call(HttpMethod::GET, &item_path(id, "")?, NONE)
            .await
    }

    pub async fn add(&self, add: &AddRequest) -> ExtResult<Item> {
        self.client
            .call(HttpMethod::POST, "/bus/v1/download/items", Some(add))
            .await
    }

    pub async fn pause(&self, id: &str) -> ExtResult<()> {
        self.client
            .call_empty(HttpMethod::POST, &item_path(id, "/pause")?, NONE)
            .await
    }

    pub async fn resume(&self, id: &str) -> ExtResult<()> {
        self.client
            .call_empty(HttpMethod::POST, &item_path(id, "/resume")?, NONE)
            .await
    }

    pub async fn remove(&self, id: &str, delete_files: bool) -> ExtResult<()> {
        let path = format!("{}?delete_files={delete_files}", item_path(id, "")?);
        self.client
            .call_empty(HttpMethod::DELETE, &path, NONE)
            .await
    }

    pub async fn search_info(&self) -> ExtResult<ProviderInfo> {
        self.client
            .call(HttpMethod::GET, "/bus/v1/search", NONE)
            .await
    }

    pub async fn search(&self, query: &Query) -> ExtResult<Results> {
        self.client
            .call(HttpMethod::POST, "/bus/v1/search", Some(query))
            .await
    }

    /// Removes embedded subtitles that are not in the allowed languages (the `tracks` service).
    pub async fn strip(&self, request: &StripRequest) -> ExtResult<StripOutcome> {
        self.client
            .call(HttpMethod::POST, "/bus/v1/tracks/strip", Some(request))
            .await
    }
}

/// Download ID as a single path segment.
fn item_path(id: &str, action: &str) -> ExtResult<String> {
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    {
        return Err(ExtError::Invalid(format!("invalid download id: {id}")));
    }
    Ok(format!("/bus/v1/download/items/{id}{action}"))
}

/// Plugins with service `service` (except the caller), sorted by ID. Looks next to the data
/// folder of the calling plugin (the process working folder); `api.json` is re-read on every
/// call, so after a plugin restart (new port and token) it is enough to call again.
pub fn discover(service: &str) -> ExtResult<Vec<Peer>> {
    let data_dir = std::env::current_dir().map_err(|e| ExtError::Other(e.to_string()))?;
    Ok(discover_from(&data_dir, service))
}

/// [`discover`] for a plugin with data folder `data_dir`.
pub fn discover_from(data_dir: &Path, service: &str) -> Vec<Peer> {
    let Some(plugins) = plugins_dir(data_dir) else {
        return Vec::new();
    };
    let me = data_dir
        .parent()
        .and_then(Path::file_name)
        .map(|n| n.to_string_lossy().into_owned());
    let Ok(entries) = std::fs::read_dir(plugins) else {
        return Vec::new();
    };
    let mut peers: Vec<Peer> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let id = e.file_name().to_string_lossy().into_owned();
            if Some(&id) == me.as_ref() {
                return None;
            }
            let file = e.path().join("data").join(API_FILE);
            let client = LocalClient::from_file(&id, &file).ok()?;
            client.info().offers(service).then_some(Peer { client })
        })
        .collect();
    peers.sort_by(|a, b| a.plugin().cmp(b.plugin()));
    peers
}

/// Plugin `plugin`, if it offers service `service`.
pub fn find(service: &str, plugin: &str) -> ExtResult<Peer> {
    discover(service)?
        .into_iter()
        .find(|p| p.plugin() == plugin)
        .ok_or_else(|| {
            ExtError::Unavailable(format!(
                "the {plugin} plugin is not installed or not running"
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ApiInfo, BUS_VERSION, download, search};

    fn write(dir: &Path, id: &str, services: &[&str]) {
        let data = dir.join(id).join("data");
        std::fs::create_dir_all(&data).unwrap();
        let info = ApiInfo {
            url: "http://127.0.0.1:1".into(),
            token: "t".into(),
            version: 1,
            name: id.to_uppercase(),
            services: services.iter().map(|s| (*s).to_owned()).collect(),
            bus: BUS_VERSION,
        };
        std::fs::write(data.join(API_FILE), serde_json::to_string(&info).unwrap()).unwrap();
    }

    #[test]
    fn discovers_plugins_by_service() {
        let dir = std::env::temp_dir().join(format!("kinovna-bus-peers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        write(&dir, "usenet", &[download::SERVICE]);
        write(&dir, "torrent", &[download::SERVICE]);
        write(&dir, "search", &[search::SERVICE, download::SERVICE]);
        std::fs::create_dir_all(dir.join("jellyfin").join("data")).unwrap();

        let me = dir.join("search").join("data");
        let found: Vec<String> = discover_from(&me, download::SERVICE)
            .iter()
            .map(|p| p.plugin().to_owned())
            .collect();
        assert_eq!(found, ["torrent", "usenet"]);
        assert!(discover_from(&me, search::SERVICE).is_empty());
        let other = dir.join("torrent").join("data");
        let found = discover_from(&other, search::SERVICE);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].name(), "SEARCH");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_odd_ids() {
        assert!(item_path("../x", "").is_err());
        assert_eq!(
            item_path("abc-1", "/pause").unwrap(),
            "/bus/v1/download/items/abc-1/pause"
        );
    }
}
