//! What the plugin knows about Jellyfin between runs (plugin storage, `host.kv`): matched items,
//! files already in the library, failed imports (retried after [`RETRY_AFTER`]),
//! cursors and favorites added by the plugin.

use std::collections::{HashMap, HashSet};

use kinovna_extensions::host::KvStore;
use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::Host;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::{Duration, OffsetDateTime};
use uuid::Uuid;

const KNOWN: &str = "known";
/// A failed import is retried no sooner than after this time.
pub const RETRY_AFTER: Duration = Duration::hours(24);

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Failure {
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    pub error: String,
    /// Version of the plugin that tried the import (a newer version retries some errors).
    #[serde(default)]
    pub version: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Known {
    /// Jellyfin item ID → Kinovna item (movie, episode, series).
    #[serde(default)]
    pub items: HashMap<String, Uuid>,
    /// Paths in Jellyfin that are already in the library.
    #[serde(default)]
    pub files: HashSet<String>,
    #[serde(default)]
    pub failed: HashMap<String, Failure>,
    /// Path in Jellyfin → fingerprint of the data the copy was made from (skipped when unchanged).
    #[serde(default)]
    pub mirrored: HashMap<String, String>,
}

impl Known {
    /// Did the file import fail recently (do not try yet)?
    pub fn recently_failed(&self, path: &str, now: OffsetDateTime) -> bool {
        self.failed
            .get(path)
            .is_some_and(|f| now - f.at < RETRY_AFTER)
    }
}

async fn load<T: DeserializeOwned + Default>(host: &Host, key: &str) -> ExtResult<T> {
    Ok(KvStore::get(host, key)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

async fn save<T: Serialize>(host: &Host, key: &str, value: &T) -> ExtResult<()> {
    let value = serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))?;
    KvStore::set(host, key, value).await
}

/// Into how many values the large state maps are split: a single value would exceed
/// the database limit for a large library (MariaDB `max_allowed_packet`, default 16 MB).
const SHARDS: u64 = 64;

/// FNV-1a: the same result in every run (the default hasher is randomly salted).
fn fnv(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn shard_of(key: &str) -> u64 {
    fnv(key) % SHARDS
}

/// Fingerprints of the last saved parts (unsaved changes tell what to write).
static SAVED: std::sync::LazyLock<std::sync::Mutex<HashMap<String, u64>>> =
    std::sync::LazyLock::new(Default::default);

fn digest(value: &Value) -> u64 {
    fnv(&value.to_string())
}

fn to_json<T: Serialize>(value: &T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

/// Writes the value only when it changed since the last save.
async fn save_changed(host: &Host, key: String, value: Value) -> ExtResult<()> {
    let hash = digest(&value);
    if SAVED.lock().expect("saved").get(&key) == Some(&hash) {
        return Ok(());
    }
    KvStore::set(host, &key, value).await?;
    SAVED.lock().expect("saved").insert(key, hash);
    Ok(())
}

/// Library synchronization state: small data in `known`, large maps (matched items, fingerprints
/// of taken-over files) split into `known.items.N` and `known.mirrored.N`. An older state in a single
/// value is loaded too (and split on save).
pub async fn load_known(host: &Host) -> ExtResult<Known> {
    let mut known: Known = load(host, KNOWN).await?;
    for n in 0..SHARDS {
        let items: HashMap<String, Uuid> = load(host, &format!("{KNOWN}.items.{n}")).await?;
        known.items.extend(items);
        let mirrored: HashMap<String, String> =
            load(host, &format!("{KNOWN}.mirrored.{n}")).await?;
        known.mirrored.extend(mirrored);
    }
    // list of imported paths from older versions: the 1:1 copy does not use it (fingerprints)
    known.files.clear();
    Ok(known)
}

pub async fn save_known(host: &Host, known: &Known) -> ExtResult<()> {
    let mut items: Vec<HashMap<&str, &Uuid>> = vec![HashMap::new(); SHARDS as usize];
    for (k, v) in &known.items {
        items[shard_of(k) as usize].insert(k, v);
    }
    let mut mirrored: Vec<HashMap<&str, &str>> = vec![HashMap::new(); SHARDS as usize];
    for (k, v) in &known.mirrored {
        mirrored[shard_of(k) as usize].insert(k, v);
    }
    for (n, part) in items.iter().enumerate() {
        save_changed(host, format!("{KNOWN}.items.{n}"), to_json(part)?).await?;
    }
    for (n, part) in mirrored.iter().enumerate() {
        save_changed(host, format!("{KNOWN}.mirrored.{n}"), to_json(part)?).await?;
    }
    // small data (failed files) in the main value
    let small = Known {
        failed: known.failed.clone(),
        ..Known::default()
    };
    save_changed(host, KNOWN.to_owned(), to_json(&small)?).await
}

/// Favorites the plugin added for a user (only those are removed when removed in Jellyfin).
pub async fn favorites(host: &Host, user_id: Uuid) -> ExtResult<HashSet<Uuid>> {
    load(host, &format!("favorites.{user_id}")).await
}

pub async fn set_favorites(host: &Host, user_id: Uuid, items: &HashSet<Uuid>) -> ExtResult<()> {
    save(host, &format!("favorites.{user_id}"), items).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shards_are_stable_and_spread() {
        // the same path always into the same part (also in the next process run)
        assert_eq!(
            shard_of("/media/movies/Dune.mkv"),
            shard_of("/media/movies/Dune.mkv")
        );
        let used: HashSet<u64> = (0..5000)
            .map(|i| shard_of(&format!("/media/shows/S{i}.mkv")))
            .collect();
        assert!(used.iter().all(|s| *s < SHARDS));
        assert_eq!(used.len() as u64, SHARDS, "all parts are used");
    }
}
