//! Synchronization with Histra (scheduled job). For each user with a token, per the direction
//! chosen for each area (watched, unwatched, positions, watchlist, lists):
//! - **to Histra**: items watched since the last synchronization via a `sync/watched` batch, except titles that
//!   Histra already has in its history (a repeated watch would add another play there); unwatched
//!   items only if changed since the last synchronization (in bulk it would delete state from other clients);
//!   resume positions as `scrobble pause`;
//! - **from Histra**: watched items from the history since the last synchronization (once a day the whole history,
//!   to fill in titles that were not in the library earlier), unwatched items (by comparing
//!   with the whole history, only from the second synchronization) and positions from "continue watching"; a title
//!   that disappeared from "continue watching" also disappears from "Continue" (if it was not played in the meantime).
//!   The import runs as the plugin, so it is not sent back; the cursor advances only after the import.

use std::collections::HashSet;
use std::sync::Arc;

use kinovna_extensions::host::{ItemInfo, LibraryHost, WatchedItem};
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::{ScheduledTask, TaskOutcome};
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult, async_trait};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::ids::{ExternalIds, ids, local, target, with_histra};
use crate::sink::Scrobbler;
use crate::{Direction, Histra, ID, PROGRESS, TOKEN, UNWATCHED, WATCHED};
use kinovna_plugin_sdk::RemotePosition;
use kinovna_plugin_sdk::kit::percent;

/// History page size and export batch size.
const PAGE: usize = 100;
/// Safeguard against endless pagination.
const MAX_PAGES: usize = 500;

pub struct SyncTask(pub Arc<Histra>);

fn cursor_key(user_id: Uuid) -> String {
    format!("sync.cursor.{user_id}")
}

/// When the whole history was last imported (once a day: fills in watched items that
/// were not yet in Kinovna during earlier runs).
fn full_key(user_id: Uuid) -> String {
    format!("sync.full.{user_id}")
}

/// Titles that were in Histra's "continue watching" during the last synchronization (IDs in Kinovna).
fn continue_key(user_id: Uuid) -> String {
    format!("sync.continue.{user_id}")
}

/// Watched titles from Kinovna that were in Histra's history during the last synchronization (IDs
/// in Kinovna). An unwatched mark is detected only for them - a title Histra does not know (e.g. an episode
/// it does not have) will never be in the history, so it must not be unmarked.
fn seen_key(user_id: Uuid) -> String {
    format!("sync.seen.{user_id}")
}

/// Partially watched from Kinovna that were missing on Histra and the plugin sent them there (IDs in Kinovna).
fn pushed_key(user_id: Uuid) -> String {
    format!("sync.pushed.{user_id}")
}

/// How many "continue watching" items Histra returns at once.
const CONTINUE_LIMIT: usize = 100;

/// Partially watched per the core (`kinovna_domain::watch::ResumeRule`): at least `percent` % of the length, without a
/// length at least 5 minutes (at 0 % anything started). Shorter peeks are not shown in "Continue" in
/// Kinovna, so they are not sent to Histra either.
fn resumable(position_ms: u64, duration_ms: Option<u64>, percent: u64) -> bool {
    if position_ms == 0 {
        return false;
    }
    match duration_ms.filter(|d| *d > 0) {
        Some(duration) => position_ms as f64 >= duration as f64 * percent as f64 / 100.0,
        None => percent == 0 || position_ms >= 5 * 60_000,
    }
}

/// How often to import the whole history.
const FULL_EVERY: time::Duration = time::Duration::days(1);

#[derive(Debug, Default)]
struct Counts {
    users: usize,
    exported: usize,
    unexported: usize,
    imported: usize,
    unimported: usize,
    positions: usize,
    positions_sent: usize,
    positions_removed: usize,
    skipped_known: usize,
    lists_imported: usize,
    lists_exported: usize,
    lists_unavailable: bool,
    failed: usize,
}

#[derive(Deserialize)]
struct History {
    #[serde(default)]
    entries: Vec<HistoryEntry>,
}

#[derive(Deserialize)]
struct HistoryEntry {
    kind: String,
    #[serde(with = "time::serde::rfc3339")]
    watched_at: OffsetDateTime,
    season_number: Option<u16>,
    episode_number: Option<u16>,
    /// ID of the movie (for an episode, of the episode) on Histra.
    media_id: Option<i64>,
    /// ID of the series on Histra.
    show_id: Option<i64>,
    /// For episodes, the series ID.
    #[serde(default)]
    external_ids: ExternalIds,
}

impl HistoryEntry {
    /// External IDs including Histra's ID (for an episode, of the series).
    fn ids(&self) -> ExternalIds {
        let histra = if self.kind == "episode" {
            self.show_id
        } else {
            self.media_id
        };
        with_histra(&self.external_ids, histra)
    }
}

#[derive(Deserialize)]
struct Continue {
    #[serde(default)]
    items: Vec<ContinueItem>,
}

#[derive(Deserialize)]
struct ContinueItem {
    /// Progress in percent.
    progress: f64,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
    season_number: Option<u16>,
    episode_number: Option<u16>,
    movie_id: Option<i64>,
    show_id: Option<i64>,
    #[serde(default)]
    external_ids: ExternalIds,
}

/// Title keys for comparison with the history (`movie:tmdb:550`, `episode:imdb:tt...:1:2`).
fn keys(kind: &str, ids: &ExternalIds, season: Option<u16>, episode: Option<u16>) -> Vec<String> {
    let suffix = match (season, episode) {
        (Some(s), Some(e)) => format!(":{s}:{e}"),
        _ => String::new(),
    };
    [("tmdb", &ids.tmdb), ("imdb", &ids.imdb)]
        .into_iter()
        .filter_map(|(p, id)| id.as_ref().map(|id| format!("{kind}:{p}:{id}{suffix}")))
        .collect()
}

/// Item keys from the library (for an episode, the series ID and numbers).
fn local_keys(info: &ItemInfo) -> Vec<String> {
    let of = |item: &ItemRef| ExternalIds {
        histra: None,
        tmdb: item
            .external_ids
            .iter()
            .find(|e| e.provider == "tmdb")
            .map(|e| e.id.clone()),
        imdb: item
            .external_ids
            .iter()
            .find(|e| e.provider == "imdb")
            .map(|e| e.id.clone()),
    };
    match info.item.kind {
        ItemKind::Movie => keys("movie", &of(&info.item), None, None),
        ItemKind::Episode => match &info.series {
            Some(series) => keys(
                "episode",
                &of(series),
                info.item.season_number,
                info.item.episode_number,
            ),
            None => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Movie or episode from the library by a Histra record.
async fn find(
    library: &dyn LibraryHost,
    kind: &str,
    ids: &ExternalIds,
    season: Option<u16>,
    episode: Option<u16>,
) -> ExtResult<Option<Uuid>> {
    match kind {
        "movie" => local(library, ItemKind::Movie, ids).await,
        "episode" => match (
            local(library, ItemKind::Series, ids).await?,
            season,
            episode,
        ) {
            (Some(series), Some(s), Some(e)) => library.episode(series, s, e).await,
            _ => Ok(None),
        },
        _ => Ok(None),
    }
}

impl SyncTask {
    /// Batch export to `sync/watched` or `sync/unwatched`.
    async fn export(&self, token: &str, items: &[WatchedItem], path: &str) -> ExtResult<usize> {
        let mut movies = Vec::new();
        let mut episodes = Vec::new();
        for w in items {
            let item = &w.info.item;
            match item.kind {
                ItemKind::Movie => {
                    if let Some(i) = ids(item) {
                        movies.push(i);
                    }
                }
                ItemKind::Episode => {
                    let show = w.info.series.as_ref().and_then(ids);
                    if let (Some(show), Some(season), Some(number)) =
                        (show, item.season_number, item.episode_number)
                    {
                        episodes.push(json!({ "show": show, "season": season, "number": number }));
                    }
                }
                _ => {}
            }
        }
        let total = movies.len() + episodes.len();
        for (movies, episodes) in chunks(movies, episodes) {
            let body = json!({ "movies": movies, "episodes": episodes });
            self.0
                .client
                .send(token, Method::POST, path, Some(&body))
                .await?;
        }
        Ok(total)
    }

    /// History from newest; `full` = all of it (for unwatched items), otherwise up to the cursor.
    async fn history(
        &self,
        token: &str,
        since: Option<OffsetDateTime>,
        full: bool,
    ) -> ExtResult<Vec<HistoryEntry>> {
        let mut out = Vec::new();
        for page in 0..MAX_PAGES {
            let path = format!(
                "/api/v1/tracking/history?limit={PAGE}&offset={}",
                page * PAGE
            );
            let history: History = self.0.client.get(token, &path).await?;
            let count = history.entries.len();
            let mut reached = false;
            for entry in history.entries {
                reached |= since.is_some_and(|s| entry.watched_at < s);
                out.push(entry);
            }
            if count < PAGE || (reached && !full) {
                break;
            }
        }
        Ok(out)
    }

    /// Watched on Histra since the cursor (`None` = whole history) → watched in Kinovna with the time
    /// of the watch on Histra. An unwatched mark in Kinovna after watching on Histra stays.
    async fn import_watched(
        &self,
        user_id: Uuid,
        entries: &[HistoryEntry],
        since: Option<OffsetDateTime>,
    ) -> ExtResult<usize> {
        let library = self.0.library()?;
        let mut watched: HashSet<Uuid> = library
            .watched(user_id, None)
            .await?
            .into_iter()
            .map(|w| w.info.item.id)
            .collect();
        let unwatched: std::collections::HashMap<Uuid, OffsetDateTime> = library
            .unwatched(user_id, None)
            .await?
            .into_iter()
            .map(|w| (w.info.item.id, w.watched_at))
            .collect();
        let mut imported = 0;
        // history is newest first: a title's first record = the last watch
        for entry in entries
            .iter()
            .filter(|e| since.is_none_or(|s| e.watched_at >= s))
        {
            let found = find(
                library.as_ref(),
                &entry.kind,
                &entry.ids(),
                entry.season_number,
                entry.episode_number,
            )
            .await?;
            let Some(item_id) = found else {
                continue;
            };
            if watched.contains(&item_id)
                || unwatched
                    .get(&item_id)
                    .is_some_and(|at| *at >= entry.watched_at)
            {
                continue;
            }
            // time of the watch on Histra (orders "Next episode" in Kinovna)
            library
                .set_watched_at(ID, user_id, item_id, true, Some(entry.watched_at))
                .await?;
            watched.insert(item_id);
            imported += 1;
        }
        Ok(imported)
    }

    /// Watched in Kinovna that were in Histra's history last time and now are not (unmarked there)
    /// → unwatched. Only items unchanged in Kinovna since the last synchronization; a title
    /// never in Histra's history (Histra does not know it) stays watched.
    async fn import_unwatched(
        &self,
        user_id: Uuid,
        entries: &[HistoryEntry],
        since: OffsetDateTime,
    ) -> ExtResult<usize> {
        let library = self.0.library()?;
        let kv = self.0.kv();
        let on_histra: HashSet<String> = entries
            .iter()
            .flat_map(|e| keys(&e.kind, &e.external_ids, e.season_number, e.episode_number))
            .collect();
        let key = seen_key(user_id);
        let before: HashSet<Uuid> = kv
            .get(&key)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut seen: HashSet<Uuid> = HashSet::new();
        let mut changed = 0;
        for w in library.watched(user_id, None).await? {
            let item_id = w.info.item.id;
            let keys = local_keys(&w.info);
            if keys.iter().any(|k| on_histra.contains(k)) {
                seen.insert(item_id);
            } else if w.watched_at < since && !keys.is_empty() && before.contains(&item_id) {
                library.set_watched(ID, user_id, item_id, false).await?;
                changed += 1;
            }
        }
        kv.set(&key, json!(seen)).await?;
        Ok(changed)
    }

    /// Partially watched on Histra (other devices) → position in Kinovna, if newer. Then
    /// "Continue" in Kinovna is aligned with Histra's "continue watching" (only titles not
    /// played in Kinovna since the last synchronization - those were already sent to Histra):
    /// - a title that was on Histra last time and is not now (removed or finished there) disappears
    ///   from Kinovna too;
    /// - a partially watched title (at least 5 %, as in Kinovna's "Continue") that was not on Histra
    ///   is sent there (`scrobble pause`, during the export of
    ///   positions); if Histra does not show it even then (did not accept it), it disappears from Kinovna.
    ///
    /// Returns (updated, removed, sent).
    async fn import_positions(
        &self,
        token: &str,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
        export: bool,
    ) -> ExtResult<(usize, usize, usize)> {
        let library = self.0.library()?;
        let kv = self.0.kv();
        let mut updated = 0;
        let mut on_histra: HashSet<Uuid> = HashSet::new();
        let mut complete = true;
        for (path, kind) in [
            ("/api/v1/scrobble/continue?limit=100", "movie"),
            ("/api/v1/scrobble/episodes/continue?limit=100", "episode"),
        ] {
            let list: Continue = self.0.client.get(token, path).await?;
            // the full list may be truncated - a missing title then does not have to mean removal
            complete &= list.items.len() < CONTINUE_LIMIT;
            for c in list.items {
                let ids = with_histra(&c.external_ids, c.movie_id.or(c.show_id));
                let Some(item_id) = find(
                    library.as_ref(),
                    kind,
                    &ids,
                    c.season_number,
                    c.episode_number,
                )
                .await?
                else {
                    continue;
                };
                on_histra.insert(item_id);
                let Some(info) = library.item(item_id).await? else {
                    continue;
                };
                let Some(duration) = info.duration_ms.filter(|d| *d > 0) else {
                    continue;
                };
                let local = library.progress(user_id, item_id).await?;
                if local
                    .as_ref()
                    .is_some_and(|l| l.watched || l.updated_at >= c.updated_at)
                {
                    continue;
                }
                let position = (duration as f64 * c.progress.clamp(0.0, 100.0) / 100.0) as u64;
                // the same position Kinovna sent here (the service returns it with the send time):
                // do not overwrite, otherwise the synchronization time would reorder "Continue watching"
                if local_same_position(local.as_ref(), position, duration) {
                    continue;
                }
                // time on Histra (orders "Continue watching" in Kinovna)
                library
                    .set_position_at(ID, user_id, item_id, position, Some(c.updated_at))
                    .await?;
                updated += 1;
            }
        }

        let key = continue_key(user_id);
        let before: HashSet<Uuid> = kv
            .get(&key)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let pushed_key = pushed_key(user_id);
        let pushed_before: HashSet<Uuid> = kv
            .get(&pushed_key)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut pushed: HashSet<Uuid> = HashSet::new();
        let percent = self.0.resume_min_percent().await;
        let (mut removed, mut sent) = (0, 0);
        if let (true, Some(since)) = (complete, since) {
            let scrobbler = Scrobbler(Arc::clone(&self.0));
            for w in library.in_progress(user_id, None).await? {
                let item_id = w.info.item.id;
                // it is on Histra, or Histra does not recognize it (without TMDB and IMDb ID)
                if on_histra.contains(&item_id) || local_keys(&w.info).is_empty() {
                    continue;
                }
                let Some(local) = library.progress(user_id, item_id).await? else {
                    continue;
                };
                // it was played in Kinovna in the meantime (the position already went to Histra)
                if local.watched || local.position_ms == 0 || local.updated_at >= since {
                    continue;
                }
                let gone = before.contains(&item_id);
                // peeks (under 5 %) are not in Kinovna's "Continue" - they do not belong on Histra
                if !gone
                    && !resumable(
                        local.position_ms,
                        local.duration_ms.or(w.info.duration_ms),
                        percent,
                    )
                {
                    continue;
                }
                if !gone && export && !pushed_before.contains(&item_id) {
                    if scrobbler.scrobbles(user_id, &w.info).await?
                        && self.send_position(token, user_id, &w.info).await?
                    {
                        pushed.insert(item_id);
                        sent += 1;
                    }
                    continue;
                }
                // position 0 = outside "Continue" (watched state and history do not change)
                library.set_position(ID, user_id, item_id, 0).await?;
                removed += 1;
            }
        }
        kv.set(&key, json!(on_histra)).await?;
        kv.set(&pushed_key, json!(pushed)).await?;
        Ok((updated, removed, sent))
    }

    /// Position of a title from Kinovna to Histra (`scrobble pause`); `false` when there is nothing to send.
    async fn send_position(&self, token: &str, user_id: Uuid, info: &ItemInfo) -> ExtResult<bool> {
        let library = self.0.library()?;
        let Some(state) = library.progress(user_id, info.item.id).await? else {
            return Ok(false);
        };
        let Some(Value::Object(mut body)) = target(info) else {
            return Ok(false);
        };
        if state.watched {
            return Ok(false);
        }
        let duration = state.duration_ms.or(info.duration_ms);
        body.insert("action".into(), json!("pause"));
        body.insert(
            "progress".into(),
            json!(percent(state.position_ms, duration)),
        );
        self.0
            .client
            .send(
                token,
                Method::POST,
                "/api/v1/scrobble",
                Some(&Value::Object(body)),
            )
            .await?;
        Ok(true)
    }

    /// Partially watched in Kinovna since the last synchronization → position on Histra (`scrobble pause`).
    async fn export_positions(
        &self,
        token: &str,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> ExtResult<usize> {
        let library = self.0.library()?;
        let scrobbler = Scrobbler(Arc::clone(&self.0));
        let mut sent = 0;
        for w in library.in_progress(user_id, since).await? {
            if scrobbler.scrobbles(user_id, &w.info).await?
                && self.send_position(token, user_id, &w.info).await?
            {
                sent += 1;
            }
        }
        Ok(sent)
    }

    async fn sync_user(&self, user_id: Uuid, counts: &mut Counts) -> ExtResult<()> {
        let histra = &self.0;
        let Some(token) = histra.token(user_id).await? else {
            return Ok(());
        };
        let kv = histra.kv();
        let since = kv.get(&cursor_key(user_id)).await?.and_then(|v| {
            v.as_str()
                .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        });
        let library = histra.library()?;
        let watched = histra.direction(user_id, WATCHED, Direction::Both).await?;
        let unwatched = histra
            .direction(user_id, UNWATCHED, Direction::ToService)
            .await?;
        let progress = histra.direction(user_id, PROGRESS, Direction::Both).await?;

        // unwatched items from Histra only from the second synchronization (the first time it would compare
        // with an incomplete history)
        let import_unwatched = unwatched.import() && since.is_some();
        // once a day an import of the whole history (titles that were not in the library during earlier
        // runs, e.g. during mirroring from Jellyfin)
        let last_full = kv.get(&full_key(user_id)).await?.and_then(|v| {
            v.as_str()
                .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
        });
        let full_import = watched.import()
            && last_full.is_none_or(|at| OffsetDateTime::now_utc() - at >= FULL_EVERY);
        // Histra history: what to import, what to compare unwatched items with and what no longer to send
        let entries = if watched != Direction::Off || import_unwatched {
            let full = import_unwatched || full_import || (watched.export() && since.is_none());
            self.history(&token, since, full).await?
        } else {
            Vec::new()
        };

        // to Histra: first, so the import sees Histra's state including changes from Kinovna
        if watched.export() {
            let on_histra: HashSet<String> = entries
                .iter()
                .flat_map(|e| keys(&e.kind, &e.external_ids, e.season_number, e.episode_number))
                .collect();
            let (known, items): (Vec<WatchedItem>, Vec<WatchedItem>) = library
                .watched(user_id, since)
                .await?
                .into_iter()
                .partition(|w| local_keys(&w.info).iter().any(|k| on_histra.contains(k)));
            counts.skipped_known += known.len();
            counts.exported += self.export(&token, &items, "/api/v1/sync/watched").await?;
        }
        if let (true, Some(since)) = (unwatched.export(), since) {
            let items = library.unwatched(user_id, Some(since)).await?;
            counts.unexported += self
                .export(&token, &items, "/api/v1/sync/unwatched")
                .await?;
        }
        if progress.export() {
            counts.positions_sent += self.export_positions(&token, user_id, since).await?;
        }

        // z Histry
        if watched.import() {
            let from = if full_import { None } else { since };
            counts.imported += self.import_watched(user_id, &entries, from).await?;
        }
        if let (true, Some(since)) = (import_unwatched, since) {
            counts.unimported += self.import_unwatched(user_id, &entries, since).await?;
        }
        if progress.import() {
            let (positions, removed, sent) = self
                .import_positions(&token, user_id, since, progress.export())
                .await?;
            counts.positions += positions;
            counts.positions_removed += removed;
            counts.positions_sent += sent;
        }
        let lists = histra.sync_lists(&token, user_id).await?;
        counts.lists_imported += lists.imported;
        counts.lists_exported += lists.exported;
        counts.lists_unavailable |= lists.lists_unavailable;

        // only after the import: imported changes are not exported back next time
        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|e| ExtError::Other(e.to_string()))?;
        if full_import {
            kv.set(&full_key(user_id), Value::String(now.clone()))
                .await?;
        }
        kv.set(&cursor_key(user_id), Value::String(now)).await?;
        Ok(())
    }
}

/// Batches of `PAGE` items (movies and episodes together).
fn chunks(movies: Vec<Value>, episodes: Vec<Value>) -> Vec<(Vec<Value>, Vec<Value>)> {
    let mut out = Vec::new();
    let mut m = movies.into_iter().peekable();
    let mut e = episodes.into_iter().peekable();
    while m.peek().is_some() || e.peek().is_some() {
        let movies: Vec<Value> = m.by_ref().take(PAGE).collect();
        let episodes: Vec<Value> = e.by_ref().take(PAGE - movies.len()).collect();
        out.push((movies, episodes));
    }
    out
}

#[async_trait]
impl ScheduledTask for SyncTask {
    fn id(&self) -> &str {
        crate::SYNC_TASK
    }

    fn name(&self) -> &str {
        "Sync with Histra.net"
    }

    fn description(&self) -> &str {
        "Syncs watched titles and playback progress between Kinovna and Histra for every user with a connected Histra account (according to each user's settings)."
    }

    fn default_schedule(&self) -> &str {
        "0 20 */6 * * *"
    }

    async fn run(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        let users = self.0.users().users_with(TOKEN).await?;
        let mut counts = Counts::default();
        for (i, user_id) in users.iter().enumerate() {
            progress.report(i as f64 / users.len().max(1) as f64);
            match self.sync_user(*user_id, &mut counts).await {
                Ok(()) => counts.users += 1,
                Err(err) => {
                    counts.failed += 1;
                    tracing::warn!(user = %user_id, error = %err, "histra sync failed");
                }
            }
        }
        progress.report(1.0);
        if counts.failed > 0 && counts.users == 0 {
            return Err(ExtError::Unavailable(format!(
                "Histra sync failed for all {} accounts",
                counts.failed
            )));
        }
        Ok(TaskOutcome {
            message: format!(
                "{} accounts synced; sent {} watched ({} already on histra.net), {} unwatched and {} positions; marked {} watched and {} unwatched; {} positions updated, {} removed from continue watching; lists: {} added here, {} sent{}; {} failed",
                counts.users,
                counts.exported,
                counts.skipped_known,
                counts.unexported,
                counts.positions_sent,
                counts.imported,
                counts.unimported,
                counts.positions,
                counts.positions_removed,
                counts.lists_imported,
                counts.lists_exported,
                if counts.lists_unavailable {
                    " (Histra lists not available for the token)"
                } else {
                    ""
                },
                counts.failed
            ),
            result: json!({
                "accounts": counts.users,
                "exported": counts.exported,
                "unexported": counts.unexported,
                "imported": counts.imported,
                "unimported": counts.unimported,
                "positions": counts.positions,
                "positions_sent": counts.positions_sent,
                "positions_removed": counts.positions_removed,
                "skipped_known": counts.skipped_known,
                "lists_imported": counts.lists_imported,
                "lists_exported": counts.lists_exported,
                "lists_unavailable": counts.lists_unavailable,
                "failed": counts.failed
            }),
        })
    }
}

impl Histra {
    /// Partially watched position of a title on Histra (continuing from another device) - only when importing positions.
    pub async fn resume_position(
        &self,
        user_id: Uuid,
        info: &ItemInfo,
    ) -> ExtResult<Option<RemotePosition>> {
        let Some(token) = self.token(user_id).await? else {
            return Ok(None);
        };
        if !self
            .direction(user_id, PROGRESS, Direction::Both)
            .await?
            .import()
        {
            return Ok(None);
        }
        let (path, kind) = match info.item.kind {
            ItemKind::Movie => ("/api/v1/scrobble/continue?limit=100", "movie"),
            ItemKind::Episode => ("/api/v1/scrobble/episodes/continue?limit=100", "episode"),
            _ => return Ok(None),
        };
        let (Some(duration), wanted) = (
            info.duration_ms.filter(|d| *d > 0),
            local_keys(info).into_iter().collect::<HashSet<String>>(),
        ) else {
            return Ok(None);
        };
        if wanted.is_empty() {
            return Ok(None);
        }
        let list: Continue = self.client.get(&token, path).await?;
        Ok(list
            .items
            .into_iter()
            .find(|c| {
                let ids = with_histra(&c.external_ids, c.movie_id.or(c.show_id));
                keys(kind, &ids, c.season_number, c.episode_number)
                    .iter()
                    .any(|k| wanted.contains(k))
            })
            .map(|c| RemotePosition {
                position_ms: (duration as f64 * c.progress.clamp(0.0, 100.0) / 100.0) as u64,
                updated_at: c.updated_at,
            }))
    }
}

/// The position from the service is just a rounded position from Kinovna (the service stores percent): a difference
/// within 1 % of the length or a minute.
fn local_same_position(
    local: Option<&kinovna_extensions::host::ItemProgress>,
    position_ms: u64,
    duration_ms: u64,
) -> bool {
    local.is_some_and(|l| {
        let tolerance = (duration_ms / 100).max(60_000);
        l.position_ms.abs_diff(position_ms) <= tolerance
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_position_ignores_rounding_from_service() {
        let local = |position_ms| kinovna_extensions::host::ItemProgress {
            position_ms,
            duration_ms: Some(3_600_000),
            watched: false,
            updated_at: OffsetDateTime::UNIX_EPOCH,
        };
        // Histra returns percent: 1 234 567 ms → 34.29 % → 1 234 440 ms
        assert!(local_same_position(
            Some(&local(1_234_567)),
            1_234_440,
            3_600_000
        ));
        assert!(!local_same_position(
            Some(&local(1_234_567)),
            1_800_000,
            3_600_000
        ));
        assert!(!local_same_position(None, 1_234_440, 3_600_000));
    }

    #[test]
    fn resumable_matches_core_continue_watching() {
        let hour = 3_600_000;
        assert!(
            !resumable(hour / 100, Some(hour), 5),
            "1 % is not resumable"
        );
        assert!(resumable(hour / 20, Some(hour), 5));
        assert!(!resumable(60_000, None, 5));
        assert!(resumable(5 * 60_000, Some(0), 5));
        assert!(resumable(hour / 100, Some(hour), 1), "threshold 1 %");
        assert!(resumable(1_000, None, 0), "0 % = anything started");
        assert!(!resumable(0, Some(hour), 0));
    }

    #[test]
    fn batches_mix_movies_and_episodes() {
        let movies = vec![json!(1); 150];
        let episodes = vec![json!(2); 70];
        let batches = chunks(movies, episodes);
        assert_eq!(batches.len(), 3);
        assert_eq!((batches[0].0.len(), batches[0].1.len()), (100, 0));
        assert_eq!((batches[1].0.len(), batches[1].1.len()), (50, 50));
        assert_eq!((batches[2].0.len(), batches[2].1.len()), (0, 20));
        assert!(chunks(Vec::new(), Vec::new()).is_empty());
    }

    #[test]
    fn history_keys_match_library_keys() {
        let ids = ExternalIds {
            histra: None,
            tmdb: Some("1396".into()),
            imdb: None,
        };
        assert_eq!(
            keys("episode", &ids, Some(1), Some(2)),
            vec!["episode:tmdb:1396:1:2"]
        );
        assert_eq!(keys("movie", &ids, None, None), vec!["movie:tmdb:1396"]);
    }
}
