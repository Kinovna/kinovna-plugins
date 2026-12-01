//! Synchronization with Trakt (scheduled job). For each linked user, per the direction
//! for each area:
//! - **to Trakt**: items watched since the last synchronization (`sync/history`) except titles Trakt
//!   already has (a repeated watch would add another play); unwatched items only if changed since
//!   the last synchronization (`sync/history/remove`, never in bulk); resume positions
//!   (`scrobble/pause`);
//! - **from Trakt**: watched items (`sync/watched`) since the last synchronization, unwatched items
//!   (by comparing with the whole state, only from the second synchronization) and positions (`sync/playback`);
//! - watchlist, favorites and lists (`lists.rs`).
//!
//! The import runs as the plugin, so it is not sent back; the cursor advances only after the import.

use std::collections::HashSet;

use kinovna_extensions::host::{KvStore, WatchedItem};
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::kit::{Direction, percent};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::ids::{Batch, Episode, Media, TraktIds, local, local_episode, local_keys, remote_keys};
use crate::{ID, PROGRESS, Trakt, UNWATCHED, WATCHED};
use kinovna_extensions::host::ItemInfo;
use kinovna_plugin_sdk::RemotePosition;

fn cursor_key(user_id: Uuid) -> String {
    format!("sync.cursor.{user_id}")
}

#[derive(Debug, Default)]
struct Counts {
    users: usize,
    exported: usize,
    skipped_known: usize,
    unexported: usize,
    positions_sent: usize,
    imported: usize,
    unimported: usize,
    positions: usize,
    lists_imported: usize,
    lists_exported: usize,
    failed: usize,
}

#[derive(Deserialize)]
struct WatchedMovie {
    #[serde(with = "time::serde::rfc3339")]
    last_watched_at: OffsetDateTime,
    movie: Media,
}

#[derive(Deserialize)]
struct WatchedShow {
    show: Media,
    #[serde(default)]
    seasons: Vec<WatchedSeason>,
}

#[derive(Deserialize)]
struct WatchedSeason {
    number: u16,
    #[serde(default)]
    episodes: Vec<WatchedEpisode>,
}

#[derive(Deserialize)]
struct WatchedEpisode {
    number: u16,
    #[serde(with = "time::serde::rfc3339")]
    last_watched_at: OffsetDateTime,
}

/// Watched title on Trakt: a movie (`episode = None`) or an episode of a series.
struct Seen {
    ids: TraktIds,
    episode: Option<(u16, u16)>,
    at: OffsetDateTime,
}

#[derive(Deserialize)]
struct Playback {
    progress: f64,
    #[serde(with = "time::serde::rfc3339")]
    paused_at: OffsetDateTime,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    movie: Option<Media>,
    #[serde(default)]
    show: Option<Media>,
    #[serde(default)]
    episode: Option<Episode>,
}

impl Trakt {
    /// Whole watched state on Trakt (movies and episodes).
    async fn remote_watched(&self, token: &str) -> ExtResult<Vec<Seen>> {
        let movies: Vec<WatchedMovie> =
            self.client.get(Some(token), "/sync/watched/movies").await?;
        let shows: Vec<WatchedShow> = self.client.get(Some(token), "/sync/watched/shows").await?;
        let mut out: Vec<Seen> = movies
            .into_iter()
            .map(|m| Seen {
                ids: m.movie.ids,
                episode: None,
                at: m.last_watched_at,
            })
            .collect();
        for show in shows {
            for season in show.seasons {
                for e in season.episodes {
                    out.push(Seen {
                        ids: show.show.ids.clone(),
                        episode: Some((season.number, e.number)),
                        at: e.last_watched_at,
                    });
                }
            }
        }
        Ok(out)
    }

    async fn export(&self, token: &str, items: &[WatchedItem], path: &str) -> ExtResult<usize> {
        let mut batch = Batch::default();
        for w in items {
            batch.add(&w.info, Some(w.watched_at));
        }
        let count = batch.len();
        for body in batch.bodies(100) {
            self.client.post(token, path, &body).await?;
        }
        Ok(count)
    }

    /// Partially watched in Kinovna since the last synchronization → positions on Trakt.
    async fn export_positions(
        &self,
        token: &str,
        user_id: Uuid,
        since: Option<OffsetDateTime>,
    ) -> ExtResult<usize> {
        let library = self.library();
        let mut sent = 0;
        for w in library.in_progress(user_id, since).await? {
            if !self.scrobbles(user_id, &w.info).await? {
                continue;
            }
            let Some(state) = library.progress(user_id, w.info.item.id).await? else {
                continue;
            };
            if state.watched {
                continue;
            }
            let progress = percent(state.position_ms, state.duration_ms.or(w.info.duration_ms));
            self.scrobble_action(token, &w.info, "pause", progress)
                .await?;
            sent += 1;
        }
        Ok(sent)
    }

    async fn import_watched(
        &self,
        user_id: Uuid,
        seen: &[Seen],
        since: Option<OffsetDateTime>,
    ) -> ExtResult<usize> {
        let library = self.library();
        let mut imported = 0;
        for s in seen.iter().filter(|s| since.is_none_or(|t| s.at >= t)) {
            let found = match s.episode {
                None => local(library.as_ref(), ItemKind::Movie, &s.ids).await?,
                Some((season, number)) => {
                    local_episode(library.as_ref(), &s.ids, season, number).await?
                }
            };
            if let Some(item) = found
                && !library.is_watched(user_id, item).await?
            {
                // time of the watch on Trakt (orders "Next episode" in Kinovna)
                library
                    .set_watched_at(ID, user_id, item, true, Some(s.at))
                    .await?;
                imported += 1;
            }
        }
        Ok(imported)
    }

    /// Watched in Kinovna that Trakt does not have (unmarked there) → unwatched. Only titles that
    /// did not change in Kinovna since the last synchronization.
    async fn import_unwatched(
        &self,
        user_id: Uuid,
        on_trakt: &HashSet<String>,
        since: OffsetDateTime,
    ) -> ExtResult<usize> {
        let library = self.library();
        let mut changed = 0;
        for w in library.watched(user_id, None).await? {
            let keys = local_keys(&w.info);
            if w.watched_at < since
                && !keys.is_empty()
                && !keys.iter().any(|k| on_trakt.contains(k))
            {
                library
                    .set_watched(ID, user_id, w.info.item.id, false)
                    .await?;
                changed += 1;
            }
        }
        Ok(changed)
    }

    /// Position from Trakt (other devices) → Kinovna, if newer and the title is not watched.
    async fn import_positions(&self, token: &str, user_id: Uuid) -> ExtResult<usize> {
        let library = self.library();
        let playback: Vec<Playback> = self.client.get(Some(token), "/sync/playback").await?;
        let mut updated = 0;
        for p in playback {
            let found = match (p.kind.as_str(), &p.movie, &p.show, &p.episode) {
                ("movie", Some(movie), _, _) => {
                    local(library.as_ref(), ItemKind::Movie, &movie.ids).await?
                }
                (
                    "episode",
                    _,
                    Some(show),
                    Some(Episode {
                        season: Some(s),
                        number: Some(n),
                    }),
                ) => local_episode(library.as_ref(), &show.ids, *s, *n).await?,
                _ => None,
            };
            let Some(item_id) = found else {
                continue;
            };
            let Some(duration) = library
                .item(item_id)
                .await?
                .and_then(|i| i.duration_ms)
                .filter(|d| *d > 0)
            else {
                continue;
            };
            let local_state = library.progress(user_id, item_id).await?;
            if local_state
                .as_ref()
                .is_some_and(|l| l.watched || l.updated_at >= p.paused_at)
            {
                continue;
            }
            let position = (duration as f64 * p.progress.clamp(0.0, 100.0) / 100.0) as u64;
            // the same position Kinovna sent here (the service returns it with the send time):
            // do not overwrite, otherwise the synchronization time would reorder "Continue watching"
            if local_same_position(local_state.as_ref(), position, duration) {
                continue;
            }
            // pause time on Trakt (orders "Continue watching" in Kinovna)
            library
                .set_position_at(ID, user_id, item_id, position, Some(p.paused_at))
                .await?;
            updated += 1;
        }
        Ok(updated)
    }

    async fn sync_user(&self, user_id: Uuid, counts: &mut Counts) -> ExtResult<()> {
        let Some(token) = self.token(user_id).await? else {
            return Ok(());
        };
        let since = KvStore::get(&self.host, &cursor_key(user_id))
            .await?
            .and_then(|v| {
                v.as_str()
                    .and_then(|s| OffsetDateTime::parse(s, &Rfc3339).ok())
            });
        let library = self.library();
        let host = &self.host;
        let watched = host
            .user_direction(user_id, WATCHED, Direction::Both)
            .await?;
        let unwatched = host
            .user_direction(user_id, UNWATCHED, Direction::ToService)
            .await?;
        let progress = host
            .user_direction(user_id, PROGRESS, Direction::Both)
            .await?;

        let import_unwatched = unwatched.import() && since.is_some();
        let seen = if watched != Direction::Off || import_unwatched {
            self.remote_watched(&token).await?
        } else {
            Vec::new()
        };
        let on_trakt: HashSet<String> = seen
            .iter()
            .flat_map(|s| remote_keys(&s.ids, s.episode))
            .collect();

        // to Trakt: first, so the import sees the state including changes from Kinovna
        if watched.export() {
            let (known, items): (Vec<WatchedItem>, Vec<WatchedItem>) = library
                .watched(user_id, since)
                .await?
                .into_iter()
                .partition(|w| local_keys(&w.info).iter().any(|k| on_trakt.contains(k)));
            counts.skipped_known += known.len();
            counts.exported += self.export(&token, &items, "/sync/history").await?;
        }
        if let (true, Some(since)) = (unwatched.export(), since) {
            let items = library.unwatched(user_id, Some(since)).await?;
            counts.unexported += self.export(&token, &items, "/sync/history/remove").await?;
        }
        if progress.export() {
            counts.positions_sent += self.export_positions(&token, user_id, since).await?;
        }

        // z Traktu
        if watched.import() {
            counts.imported += self.import_watched(user_id, &seen, since).await?;
        }
        if let (true, Some(since)) = (import_unwatched, since) {
            counts.unimported += self.import_unwatched(user_id, &on_trakt, since).await?;
        }
        if progress.import() {
            counts.positions += self.import_positions(&token, user_id).await?;
        }
        let lists = self.sync_lists(&token, user_id).await?;
        counts.lists_imported += lists.imported;
        counts.lists_exported += lists.exported;

        let now = OffsetDateTime::now_utc()
            .format(&Rfc3339)
            .map_err(|e| ExtError::Other(e.to_string()))?;
        KvStore::set(&self.host, &cursor_key(user_id), Value::String(now)).await?;
        Ok(())
    }

    /// Job: synchronization of all linked users.
    pub async fn sync_all(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        let users = self.users().await?;
        let mut counts = Counts::default();
        for (i, user_id) in users.iter().enumerate() {
            progress.report(i as f64 / users.len().max(1) as f64);
            match self.sync_user(*user_id, &mut counts).await {
                Ok(()) => counts.users += 1,
                Err(err) => {
                    counts.failed += 1;
                    tracing::warn!(user = %user_id, error = %err, "trakt sync failed");
                }
            }
        }
        progress.report(1.0);
        if counts.failed > 0 && counts.users == 0 {
            return Err(ExtError::Unavailable(format!(
                "Trakt sync failed for all {} accounts",
                counts.failed
            )));
        }
        Ok(TaskOutcome {
            message: format!(
                "{} accounts synced; sent {} watched ({} already on Trakt), {} unwatched and {} positions; marked {} watched and {} unwatched; {} positions updated; lists: {} added here, {} sent; {} failed",
                counts.users,
                counts.exported,
                counts.skipped_known,
                counts.unexported,
                counts.positions_sent,
                counts.imported,
                counts.unimported,
                counts.positions,
                counts.lists_imported,
                counts.lists_exported,
                counts.failed
            ),
            result: json!({
                "accounts": counts.users,
                "exported": counts.exported,
                "skipped_known": counts.skipped_known,
                "unexported": counts.unexported,
                "positions_sent": counts.positions_sent,
                "imported": counts.imported,
                "unimported": counts.unimported,
                "positions": counts.positions,
                "lists_imported": counts.lists_imported,
                "lists_exported": counts.lists_exported,
                "failed": counts.failed
            }),
        })
    }
}

impl Trakt {
    /// Partially watched position of a title on Trakt (continuing from another device) - only when importing positions.
    pub async fn resume_position(
        &self,
        user_id: Uuid,
        info: &ItemInfo,
    ) -> ExtResult<Option<RemotePosition>> {
        let Some(token) = self.token(user_id).await? else {
            return Ok(None);
        };
        if !self
            .host
            .user_direction(user_id, PROGRESS, Direction::Both)
            .await?
            .import()
        {
            return Ok(None);
        }
        let path = match info.item.kind {
            ItemKind::Movie => "/sync/playback/movies",
            ItemKind::Episode => "/sync/playback/episodes",
            _ => return Ok(None),
        };
        let Some(duration) = info.duration_ms.filter(|d| *d > 0) else {
            return Ok(None);
        };
        let wanted: HashSet<String> = local_keys(info).into_iter().collect();
        if wanted.is_empty() {
            return Ok(None);
        }
        let playback: Vec<Playback> = self.client.get(Some(&token), path).await?;
        Ok(playback
            .into_iter()
            .find(|p| {
                let keys = match (&p.movie, &p.show, &p.episode) {
                    (Some(movie), _, _) => remote_keys(&movie.ids, None),
                    (
                        _,
                        Some(show),
                        Some(Episode {
                            season: Some(s),
                            number: Some(n),
                        }),
                    ) => remote_keys(&show.ids, Some((*s, *n))),
                    _ => Vec::new(),
                };
                keys.iter().any(|k| wanted.contains(k))
            })
            .map(|p| RemotePosition {
                position_ms: (duration as f64 * p.progress.clamp(0.0, 100.0) / 100.0) as u64,
                updated_at: p.paused_at,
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
