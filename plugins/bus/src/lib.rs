//! Universal bus between Kinovna plugins.
//!
//! Plugins do not depend on each other: none knows another's types or paths. A plugin that offers something
//! starts a local API ([`local_api::serve`], `127.0.0.1` only, random port and token) and announces its
//! **services** ([`ApiInfo::services`]) in `data/api.json`. A plugin that wants to
//! use them goes through the neighboring plugins' `api.json` ([`peers::discover`]) and calls the services via a common
//! protocol from this crate.
//!
//! Services (paths under `/bus/v1/`, `Authorization: Bearer <token>`, JSON):
//!
//! - [`download`]: downloading into storage (Torrent, Usenet, Webshare, ...). The backend announces which
//!   sources it accepts ([`download::kind`]: `magnet`, `torrent`, `nzb`, `webshare`, ...), so the
//!   caller sends a search result to whoever can download it.
//! - [`search`]: searching releases (newznab/torznab indexers, the Webshare catalog, ...). Each
//!   release carries a [`download::Source`] that can be sent straight to the `download` service.
//! - [`tracks`]: editing file tracks (removing subtitles in other languages - Media editor).
//!
//! Errors: `400` invalid request, `401` bad token, `404` unknown item, `503` plugin
//! still starting; body `{"error": "..."}`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub mod download;
pub mod search;
pub mod tracks;

#[cfg(feature = "server")]
pub mod local_api;
#[cfg(feature = "server")]
pub mod routes;

#[cfg(feature = "client")]
pub mod client;
#[cfg(feature = "client")]
pub mod peers;

/// File with the local API address and token in the plugin's data folder.
pub const API_FILE: &str = "api.json";

/// Bus protocol version (paths `/bus/v1/...`).
pub const BUS_VERSION: u32 = 1;

/// Obsah `api.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiInfo {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    pub token: String,
    /// Version of the plugin's own interface (`/v1/...`, e.g. the Torrent client).
    pub version: u32,
    /// Human-readable plugin name ("Torrent").
    #[serde(default)]
    pub name: String,
    /// Bus services ([`download::SERVICE`], [`search::SERVICE`]).
    #[serde(default)]
    pub services: Vec<String>,
    /// Bus protocol version.
    #[serde(default)]
    pub bus: u32,
}

impl ApiInfo {
    /// The plugin offers service `service` in a supported bus version.
    pub fn offers(&self, service: &str) -> bool {
        self.bus == BUS_VERSION && self.services.iter().any(|s| s == service)
    }
}

/// Folder of all plugins (`plugins/`) for a plugin with data folder `data_dir`
/// (`plugins/<id>/data`).
pub fn plugins_dir(data_dir: &Path) -> Option<&Path> {
    data_dir.parent()?.parent()
}

/// `api.json` of plugin `plugin_id` for a plugin with data folder `data_dir`
/// (`plugins/<caller>/data` → `plugins/<plugin_id>/data/api.json`).
pub fn api_file(data_dir: &Path, plugin_id: &str) -> Option<PathBuf> {
    Some(
        plugins_dir(data_dir)?
            .join(plugin_id)
            .join("data")
            .join(API_FILE),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_api_files() {
        assert_eq!(
            api_file(Path::new("/p/plugins/requests/data"), "usenet").unwrap(),
            PathBuf::from("/p/plugins/usenet/data/api.json")
        );
    }

    #[test]
    fn reads_old_api_files() {
        let info: ApiInfo =
            serde_json::from_str(r#"{"url":"http://127.0.0.1:1","token":"t","version":1}"#)
                .unwrap();
        assert!(!info.offers(download::SERVICE));
        let info = ApiInfo {
            services: vec![download::SERVICE.into()],
            bus: BUS_VERSION,
            ..info
        };
        assert!(info.offers(download::SERVICE));
        assert!(!info.offers(search::SERVICE));
    }
}
