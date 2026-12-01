//! The `download` service: downloading into Kinovna storage.
//!
//! | metoda | cesta | |
//! |---|---|---|
//! | `GET` | `/bus/v1/download` | what the backend can do ([`BackendInfo`]) |
//! | `GET` | `/bus/v1/download/items` | all downloads ([`Item`]) |
//! | `POST` | `/bus/v1/download/items` | add ([`AddRequest`]) → [`Item`] |
//! | `GET` | `/bus/v1/download/items/{id}` | one download |
//! | `POST` | `/bus/v1/download/items/{id}/pause` | pause |
//! | `POST` | `/bus/v1/download/items/{id}/resume` | resume |
//! | `DELETE` | `/bus/v1/download/items/{id}?delete_files=true` | remove (optionally with files) |

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Service name in [`crate::ApiInfo::services`].
pub const SERVICE: &str = "download";

/// Source kinds ([`Source::kind`]).
pub mod kind {
    /// Magnet link (`url`).
    pub const MAGNET: &str = "magnet";
    /// A `.torrent` file: link (`url`, may redirect to a magnet) or content (`data_base64`).
    pub const TORRENT: &str = "torrent";
    /// An NZB file: link (`url`) or content (`data_base64`).
    pub const NZB: &str = "nzb";
    /// File on Webshare.cz: ident or link (`url`), password of a password-protected file.
    pub const WEBSHARE: &str = "webshare";
    /// File on FastShare.cz: link (`url`).
    pub const FASTSHARE: &str = "fastshare";
}

/// What the backend can do.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct BackendInfo {
    /// Human-readable name ("Torrent").
    pub name: String,
    /// Accepted source kinds ([`kind`]).
    pub accepts: Vec<String>,
}

/// Where to download from (search result, user-provided link, file).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Source {
    /// [`kind`]
    pub kind: String,
    /// Link (may contain the indexer API key: do not show or log it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// File content (`.torrent`, NZB) in base64.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_base64: Option<String>,
    /// Name (download folder, when the source has none of its own).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Password of the archive or password-protected file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
}

impl Source {
    /// A `kind` source with a link.
    pub fn url(kind: &str, url: impl Into<String>) -> Self {
        Self {
            kind: kind.into(),
            url: Some(url.into()),
            ..Default::default()
        }
    }

    /// Non-empty link.
    pub fn link(&self) -> Option<&str> {
        self.url.as_deref().map(str::trim).filter(|u| !u.is_empty())
    }
}

/// Adding a download.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AddRequest {
    pub source: Source,
    /// Writable Kinovna storage.
    pub root_id: Uuid,
    /// Existing folder in the storage (empty = root); the download gets a subfolder with the name.
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub paused: bool,
    /// Who owns it (completion notification).
    #[serde(default)]
    pub user: Option<Uuid>,
    /// Notification language (`cs`, `sk`, `en`).
    #[serde(default)]
    pub lang: Option<String>,
    /// ID of the plugin that added the download (shown on it).
    #[serde(default)]
    pub origin: Option<String>,
}

/// Download state.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Waiting in the queue or for metadata.
    Queued,
    Downloading,
    Paused,
    /// Checking, repairing, extracting.
    Processing,
    /// Downloaded, still seeding (torrent).
    Seeding,
    Completed,
    Failed,
}

impl State {
    /// The download ended (files are done, or it failed).
    pub fn finished(self) -> bool {
        matches!(self, Self::Seeding | Self::Completed | Self::Failed)
    }
}

/// Download.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Item {
    /// Identifier in the backend (info hash, job ID...).
    pub id: String,
    pub name: String,
    pub state: State,
    /// Velikost (B).
    pub size: u64,
    pub done: u64,
    /// B/s
    pub speed: u64,
    /// Seconds remaining.
    pub eta: Option<u64>,
    pub error: Option<String>,
    /// Kinovna storage.
    pub root_id: Option<Uuid>,
    /// Download folder (or file) in the storage.
    pub path: String,
    /// Unix sekundy.
    pub added: u64,
    pub completed: Option<u64>,
    pub user: Option<Uuid>,
    /// Plugin that added the download (`None` = user on the backend's page).
    pub origin: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_are_snake_case() {
        assert_eq!(
            serde_json::to_string(&State::Processing).unwrap(),
            "\"processing\""
        );
        assert!(State::Seeding.finished());
        assert!(!State::Paused.finished());
    }

    #[test]
    fn sources_skip_empty_fields() {
        let s = Source::url(kind::NZB, "http://x/nzb");
        assert_eq!(
            serde_json::to_value(&s).unwrap(),
            serde_json::json!({"kind": "nzb", "url": "http://x/nzb"})
        );
        assert_eq!(Source::url(kind::NZB, "  ").link(), None);
    }
}
