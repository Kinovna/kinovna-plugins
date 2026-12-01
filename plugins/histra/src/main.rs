//! Histra.net (https://histra.net) as a Kinovna plugin: playback tracking (scrobble) and
//! synchronization of watched items, unwatched items, resume positions, watchlist and lists.
//! For each area the user picks a direction: both ways, only from Histra, only to Histra, or off.
//! Each user connects with their own token in My plugins.
//!
//! A standalone program: the server starts it and talks to it via the plugin protocol (SDK). The logic is
//! written on top of the extension traits (`EventSink`, `ScheduledTask`, ...), the plugin just wraps them.

mod client;
mod ids;
mod lists;
mod matcher;
mod sink;
mod sync;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload, EventSink};
use kinovna_extensions::host::{ItemInfo, KvStore, LibraryHost, UserSettings};
use kinovna_extensions::lists::ListsHost;
use kinovna_extensions::tasks::{ScheduledTask, TaskOutcome};
use kinovna_plugin_sdk::index::PluginLibrary;
pub use kinovna_plugin_sdk::kit::Direction;
use kinovna_plugin_sdk::kit::{direction, flag, section, spec};
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, ExternalIdSpec, Host, Plugin, PluginInfo, RemotePosition,
    SettingKind, TaskRun, TaskSpec, async_trait,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

pub use client::Client;

pub const ID: &str = "histra";
pub const DEFAULT_BASE_URL: &str = "https://histra.net";
/// Service name in option descriptions.
const SERVICE: &str = "histra.net";

/// Service address (server setting).
pub const BASE_URL: &str = "plugin.histra.base_url";
/// User's personal token (secret).
pub const TOKEN: &str = "plugin.histra.token";
// playback
pub const SCROBBLE_MOVIES: &str = "plugin.histra.scrobble_movies";
pub const SCROBBLE_EPISODES: &str = "plugin.histra.scrobble_episodes";
/// Smallest progress change (%) between two reports.
pub const PROGRESS_INTERVAL: &str = "plugin.histra.progress_interval";
// synchronization: direction for each area (`Direction`)
pub const WATCHED: &str = "plugin.histra.watched";
pub const UNWATCHED: &str = "plugin.histra.unwatched";
pub const PROGRESS: &str = "plugin.histra.progress";
pub const WATCHLIST: &str = "plugin.histra.watchlist";
pub const FAVORITES: &str = "plugin.histra.favorites";
pub const LISTS: &str = "plugin.histra.lists";
/// Send changes from Kinovna right away (otherwise only the scheduled synchronization).
pub const LIVE: &str = "plugin.histra.live";
pub const SYNC_TASK: &str = "plugin.histra.sync";
pub const MATCH_TASK: &str = "plugin.histra.match";
/// Core setting: from what percentage a title is in "Continue watching".
pub const RESUME_MIN_PERCENT: &str = "playback.resume_min_percent";

/// Shared plugin state (created after `initialize`, when the host API is available).
pub(crate) struct Histra {
    pub client: Client,
    pub host: Host,
    /// Library (during synchronization with an in-memory index).
    pub library: PluginLibrary,
    /// Last reported progress (user, item) for the reporting interval.
    pub last_progress: std::sync::Mutex<HashMap<(Uuid, Uuid), f64>>,
}

impl Histra {
    pub fn library(&self) -> ExtResult<Arc<dyn LibraryHost>> {
        Ok(self.library.get())
    }

    pub fn kv(&self) -> Arc<dyn KvStore> {
        Arc::new(self.host.clone())
    }

    pub fn lists(&self) -> Arc<dyn ListsHost> {
        Arc::new(self.host.clone())
    }

    pub fn users(&self) -> Arc<dyn UserSettings> {
        Arc::new(self.host.clone())
    }

    /// Server's "Continue watching" threshold in percent (`playback.resume_min_percent`);
    /// an older core does not give it to plugins → default 5 %.
    pub async fn resume_min_percent(&self) -> u64 {
        self.host
            .setting(RESUME_MIN_PERCENT)
            .await
            .ok()
            .flatten()
            .and_then(|v| v.as_u64())
            .unwrap_or(5)
    }

    /// User's token, `None` = account not connected.
    pub async fn token(&self, user_id: Uuid) -> ExtResult<Option<String>> {
        self.host.get_str(user_id, TOKEN).await
    }

    /// User's checkbox option.
    pub async fn flag(&self, user_id: Uuid, key: &str, default: bool) -> ExtResult<bool> {
        self.host.user_flag(user_id, key, default).await
    }

    /// Synchronization direction of an area per the user's settings.
    pub async fn direction(
        &self,
        user_id: Uuid,
        key: &str,
        default: Direction,
    ) -> ExtResult<Direction> {
        self.host.user_direction(user_id, key, default).await
    }

    /// Send changes from Kinovna right away (for an area with direction to Histra)?
    pub async fn live(&self, user_id: Uuid, direction: Direction) -> ExtResult<bool> {
        Ok(direction.export() && self.flag(user_id, LIVE, true).await?)
    }

    /// User's numeric option.
    pub async fn number(&self, user_id: Uuid, key: &str, default: i64) -> ExtResult<i64> {
        self.host.user_number(user_id, key, default).await
    }
}

#[derive(Deserialize)]
struct Me {
    display_name: Option<String>,
    email: Option<String>,
}

#[derive(Default)]
struct HistraPlugin {
    state: OnceLock<Arc<Histra>>,
}

impl HistraPlugin {
    fn histra(&self) -> ExtResult<&Arc<Histra>> {
        self.state
            .get()
            .ok_or_else(|| ExtError::Unavailable("plugin is starting".into()))
    }
}

#[async_trait]
impl Plugin for HistraPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Histra.net".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Track what you watch on histra.net: playback, watched titles, playback positions, watchlist and lists. For each of them choose the direction: both ways, only from histra.net, only to histra.net, or off. Also adds Histra IDs to your library.".into(),
            author: "Kinovna".into(),
            homepage: "https://histra.net".into(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::LIBRARY_WRITE.into(),
                permissions::LISTS.into(),
                permissions::NETWORK.into(),
            ],
            user_permissions: Vec::new(),
            capabilities: Capabilities {
                events: vec![
                    EventKind::PlaybackStarted,
                    EventKind::PlaybackProgress,
                    EventKind::PlaybackStopped,
                    EventKind::ItemWatched,
                    EventKind::ItemUnwatched,
                    EventKind::ListCreated,
                    EventKind::ListItemAdded,
                    EventKind::ListItemRemoved,
                    EventKind::ItemAdded,
                ],
                tasks: vec![
                    TaskSpec {
                        id: SYNC_TASK.into(),
                        name: "Sync with Histra.net".into(),
                        description: "Syncs watched titles, positions, watchlist and lists with histra.net for every user with a connected account, in the directions each user chose.".into(),
                        default_schedule: "0 20 */6 * * *".into(),
                    },
                    TaskSpec {
                        id: MATCH_TASK.into(),
                        name: "Match library with Histra.net".into(),
                        description: "Adds Histra IDs to all movies and series in the library (by TMDB, IMDb and TVDB IDs), not only to titles from users' history. Needs at least one connected account.".into(),
                        default_schedule: "0 40 4 * * *".into(),
                    },
                ],
                user_settings_check: true,
                resume: true,
                // link to the title on Histra from the external ID (movies and series, an episode leads to the series)
                external_ids: vec![
                    ExternalIdSpec::new(ID, "Histra")
                        .movie_url(format!("{DEFAULT_BASE_URL}/movie/{{id}}"))
                        .series_url(format!("{DEFAULT_BASE_URL}/show/{{id}}")),
                ],
                ..Default::default()
            },
            settings: vec![spec(
                BASE_URL,
                "Histra URL",
                "Address of the Histra service.",
                SettingKind::Url { allow_empty: false },
                json!(DEFAULT_BASE_URL),
                false,
            )],
            user_settings: vec![
                spec(
                    TOKEN,
                    "Personal token",
                    "Create it on histra.net under Settings → Tracking API.",
                    SettingKind::String { max_len: Some(512) },
                    json!(""),
                    true,
                ),
                section(
                    flag(SCROBBLE_MOVIES, "Scrobble movies", "Send playback of movies to histra.net.", true),
                    "Playback (Kinovna → histra.net)",
                    "What you play is shown on histra.net; a title is marked watched there after ~80 %.",
                ),
                flag(SCROBBLE_EPISODES, "Scrobble episodes", "Send playback of episodes to histra.net.", true),
                spec(
                    PROGRESS_INTERVAL,
                    "Progress report interval (%)",
                    "Minimum percent change between progress updates sent to histra.net.",
                    SettingKind::Integer { min: 1, max: 50 },
                    json!(2),
                    false,
                ),
                section(
                    direction(
                        WATCHED,
                        "Watched titles",
                        "Both ways: titles watched in Kinovna are marked on histra.net and titles watched elsewhere are marked here. Titles histra.net already has are never sent again (it would count another play).",
                        Direction::Both,
                        SERVICE,
                    ),
                    "Sync",
                    "For each area choose the direction. Applied by the \"Sync with Histra.net\" scheduled task and, with \"Send changes immediately\", right when you change something in Kinovna.",
                ),
                direction(
                    UNWATCHED,
                    "Unwatched titles",
                    "Unmarking a title as watched. From histra.net: a title watched here but no longer in your histra.net history becomes unwatched (from the second sync on). To histra.net: titles you unmark here are removed from your histra.net history.",
                    Direction::ToService,
                    SERVICE,
                ),
                direction(
                    PROGRESS,
                    "Playback positions",
                    "Where you stopped watching. From histra.net: \"continue watching\" positions from other devices (a newer position wins, watched titles are kept). To histra.net: positions of titles in progress here.",
                    Direction::Both,
                    SERVICE,
                ),
                direction(
                    WATCHLIST,
                    "Watchlist",
                    "Kinovna Watchlist and the histra.net watchlist.",
                    Direction::Both,
                    SERVICE,
                ),
                direction(
                    FAVORITES,
                    "Favorites",
                    "Kinovna Favorites and the histra.net Favorites list.",
                    Direction::Both,
                    SERVICE,
                ),
                direction(
                    LISTS,
                    "Custom lists",
                    "From histra.net: your histra.net lists appear in Kinovna. To histra.net: your Kinovna lists are created there and their titles added.",
                    Direction::Both,
                    SERVICE,
                ),
                flag(
                    LIVE,
                    "Send changes immediately",
                    "Changes made in Kinovna (watched, unwatched, watchlist, favorites, lists) are sent right away for areas syncing to histra.net. Otherwise only the scheduled task sends them.",
                    true,
                ),
            ],
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let _ = self.state.set(Arc::new(Histra {
            client: Client::new(host.clone()),
            host: host.clone(),
            library: PluginLibrary::new(host.clone()),
            last_progress: Default::default(),
        }));
        Ok(())
    }

    async fn on_event(&self, _host: &Host, event: DomainEvent) -> ExtResult<()> {
        let histra = self.histra()?;
        if let EventPayload::ItemAdded { item_id } = event.payload {
            // an unavailable Histra does not matter for a new title, the job fills it in
            if let Err(err) = histra.match_new(item_id).await {
                tracing::warn!(%item_id, error = %err, "histra: cannot match new title");
            }
            return Ok(());
        }
        sink::Scrobbler(Arc::clone(histra)).on_event(&event).await
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        let progress = host.task_progress(task.run_id);
        let histra = self.histra()?;
        match task.task_id.as_str() {
            SYNC_TASK => {
                histra
                    .library
                    .indexed(sync::SyncTask(Arc::clone(histra)).run(&progress))
                    .await
            }
            MATCH_TASK => histra.match_library(&progress).await,
            _ => Err(ExtError::NotFound),
        }
    }

    async fn resume_position(
        &self,
        _host: &Host,
        user_id: Uuid,
        item: ItemInfo,
    ) -> ExtResult<Option<RemotePosition>> {
        self.histra()?.resume_position(user_id, &item).await
    }

    async fn check_user_settings(
        &self,
        _host: &Host,
        _user_id: Uuid,
        values: HashMap<String, Value>,
    ) -> ExtResult<String> {
        let token = values
            .get(TOKEN)
            .and_then(|v| v.as_str())
            .filter(|t| !t.is_empty())
            .ok_or_else(|| ExtError::NotConfigured("Enter your Histra token first".into()))?;
        let me: Me = self.histra()?.client.get(token, "/api/v1/auth/me").await?;
        let name = me.display_name.or(me.email).unwrap_or_default();
        Ok(format!("Signed in to Histra as {name}"))
    }
}

fn main() {
    kinovna_plugin_sdk::run(HistraPlugin::default());
}
