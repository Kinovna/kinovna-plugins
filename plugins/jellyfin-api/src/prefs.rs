//! Settings Jellyfin apps keep on the server: the user configuration (`/Users/{id}/Configuration`:
//! audio and subtitle languages, next episode autoplay…) and display preferences
//! (`/DisplayPreferences/{id}`: the web client's `usersettings`, sorting and views). Kept per user
//! in the plugin storage, so they survive a restart of the app and of the plugin.

use std::collections::HashMap;

use kinovna_extensions::host::KvStore;
use kinovna_plugin_sdk::Host;
use serde_json::{Map, Value, json};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::error::{ApiError, ApiResult};

/// Upper bound of one stored value (a client cannot fill the storage).
const MAX_BYTES: usize = 64 * 1024;

pub struct Prefs {
    host: Host,
    /// Storage key → value (`Null` = nothing stored).
    cache: RwLock<HashMap<String, Value>>,
}

/// Jellyfin `UserConfiguration` defaults.
fn default_configuration() -> Value {
    json!({
        "AudioLanguagePreference": "",
        "PlayDefaultAudioTrack": true,
        "SubtitleLanguagePreference": "",
        "DisplayMissingEpisodes": false,
        "GroupedFolders": [],
        "SubtitleMode": "Default",
        "DisplayCollectionsView": false,
        "EnableLocalPassword": false,
        "OrderedViews": [],
        "LatestItemsExcludes": [],
        "MyMediaExcludes": [],
        "HidePlayedInLatest": true,
        "RememberAudioSelections": true,
        "RememberSubtitleSelections": true,
        "EnableNextEpisodeAutoPlay": true,
        "CastReceiverId": "",
    })
}

fn default_display_preferences(id: &str, client: &str) -> Value {
    json!({
        "Id": id,
        "SortBy": "SortName",
        "RememberIndexing": false,
        "PrimaryImageHeight": 250,
        "PrimaryImageWidth": 250,
        "CustomPrefs": {},
        "ScrollDirection": "Horizontal",
        "ShowBackdrop": true,
        "RememberSorting": false,
        "SortOrder": "Ascending",
        "ShowSidebar": false,
        "Client": client,
    })
}

/// Part of a storage key from a client value (`usersettings`, `emby`, a GUID).
fn key_part(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .take(64)
        .collect::<String>()
        .to_lowercase()
}

/// `defaults` with the stored object's fields over them.
fn merged(mut defaults: Value, stored: &Value) -> Value {
    if let (Some(base), Some(over)) = (defaults.as_object_mut(), stored.as_object()) {
        for (k, v) in over {
            base.insert(k.clone(), v.clone());
        }
    }
    defaults
}

fn checked(body: &Value) -> ApiResult<Map<String, Value>> {
    let obj = body
        .as_object()
        .ok_or_else(|| ApiError::bad_request("JSON object expected"))?;
    if serde_json::to_vec(body).map_or(0, |b| b.len()) > MAX_BYTES {
        return Err(ApiError::bad_request("Settings are too large"));
    }
    Ok(obj.clone())
}

impl Prefs {
    pub fn new(host: Host) -> Self {
        Self {
            host,
            cache: RwLock::new(HashMap::new()),
        }
    }

    async fn load(&self, key: &str) -> Value {
        if let Some(v) = self.cache.read().await.get(key) {
            return v.clone();
        }
        let value = KvStore::get(&self.host, key)
            .await
            .ok()
            .flatten()
            .unwrap_or(Value::Null);
        self.cache
            .write()
            .await
            .insert(key.to_owned(), value.clone());
        value
    }

    async fn store(&self, key: &str, value: Value) -> ApiResult<()> {
        KvStore::set(&self.host, key, value.clone())
            .await
            .map_err(|e| ApiError::new(axum::http::StatusCode::BAD_GATEWAY, e.to_string()))?;
        self.cache.write().await.insert(key.to_owned(), value);
        Ok(())
    }

    pub async fn configuration(&self, user: Uuid) -> Value {
        let stored = self.load(&format!("config.{user}")).await;
        merged(default_configuration(), &stored)
    }

    pub async fn set_configuration(&self, user: Uuid, body: &Value) -> ApiResult<()> {
        let obj = checked(body)?;
        self.store(&format!("config.{user}"), Value::Object(obj))
            .await
    }

    pub async fn display_preferences(&self, user: Uuid, id: &str, client: &str) -> Value {
        let key = format!("display.{user}.{}.{}", key_part(client), key_part(id));
        let stored = self.load(&key).await;
        let mut v = merged(default_display_preferences(id, client), &stored);
        // the requested ID and client, whatever was stored
        v["Id"] = json!(id);
        v["Client"] = json!(client);
        v
    }

    pub async fn set_display_preferences(
        &self,
        user: Uuid,
        id: &str,
        client: &str,
        body: &Value,
    ) -> ApiResult<()> {
        let obj = checked(body)?;
        let key = format!("display.{user}.{}.{}", key_part(client), key_part(id));
        self.store(&key, Value::Object(obj)).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_fields_override_defaults() {
        let v = merged(
            default_configuration(),
            &json!({ "SubtitleMode": "Always", "AudioLanguagePreference": "cze" }),
        );
        assert_eq!(v["SubtitleMode"], "Always");
        assert_eq!(v["AudioLanguagePreference"], "cze");
        assert_eq!(v["EnableNextEpisodeAutoPlay"], true);
        assert_eq!(merged(json!({ "a": 1 }), &Value::Null), json!({ "a": 1 }));
    }

    #[test]
    fn key_parts_are_safe() {
        assert_eq!(key_part("UserSettings"), "usersettings");
        assert_eq!(key_part("../a b:c"), "..abc");
        assert_eq!(key_part(&"x".repeat(100)).len(), 64);
    }

    #[test]
    fn rejects_non_objects() {
        assert!(checked(&json!([1])).is_err());
        assert!(checked(&json!({ "a": "x".repeat(MAX_BYTES) })).is_err());
        assert!(checked(&json!({ "a": 1 })).is_ok());
    }
}
