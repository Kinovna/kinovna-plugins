//! Trakt (https://trakt.tv) as a Kinovna plugin: playback scrobble, synchronization of watched items,
//! unwatched items, positions, watchlist, favorites and lists (the direction for each area is chosen by the
//! user) and Trakt IDs on library titles. The account is linked by signing in with a code on Trakt
//! (OAuth device flow); the Trakt application (Client ID and Secret) is entered by the administrator.

mod auth;
mod client;
mod ids;
mod lists;
mod matcher;
mod sink;
mod sync;

use std::sync::{Arc, OnceLock};

use kinovna_extensions::events::DomainEvent;
use kinovna_extensions::host::{AccountLinkStart, AccountStatus, ItemInfo, LibraryHost};
use kinovna_extensions::lists::ListsHost;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_plugin_sdk::index::PluginLibrary;
use kinovna_plugin_sdk::kit::{Direction, direction, flag, section, spec};
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, ExternalIdSpec, Host, Plugin, PluginInfo, RemotePosition,
    SettingKind, TaskRun, TaskSpec, async_trait,
};
use serde_json::json;
use uuid::Uuid;

use crate::client::Client;

pub const ID: &str = "trakt";
pub const DEFAULT_API_URL: &str = "https://api.trakt.tv";
const SERVICE: &str = "Trakt";

// server settings (Trakt application)
pub const API_URL: &str = "plugin.trakt.api_url";
pub const CLIENT_ID: &str = "plugin.trakt.client_id";
pub const CLIENT_SECRET: &str = "plugin.trakt.client_secret";
// user settings
pub const SCROBBLE_MOVIES: &str = "plugin.trakt.scrobble_movies";
pub const SCROBBLE_EPISODES: &str = "plugin.trakt.scrobble_episodes";
pub const WATCHED: &str = "plugin.trakt.watched";
pub const UNWATCHED: &str = "plugin.trakt.unwatched";
pub const PROGRESS: &str = "plugin.trakt.progress";
pub const WATCHLIST: &str = "plugin.trakt.watchlist";
pub const FAVORITES: &str = "plugin.trakt.favorites";
pub const LISTS: &str = "plugin.trakt.lists";
pub const LIVE: &str = "plugin.trakt.live";
// jobs
pub const SYNC_TASK: &str = "sync";
pub const MATCH_TASK: &str = "match";

/// Shared plugin state (created after `initialize`).
pub(crate) struct Trakt {
    pub client: Client,
    pub host: Host,
    /// Library (during synchronization with an in-memory index).
    pub library: PluginLibrary,
    pub playing: sink::Playing,
}

impl Trakt {
    pub fn library(&self) -> Arc<dyn LibraryHost> {
        self.library.get()
    }

    pub fn lists(&self) -> Arc<dyn ListsHost> {
        Arc::new(self.host.clone())
    }

    /// Send changes from Kinovna right away (for an area with direction to Trakt)?
    pub async fn live(&self, user_id: Uuid, direction: Direction) -> ExtResult<bool> {
        Ok(direction.export() && self.host.user_flag(user_id, LIVE, true).await?)
    }
}

#[derive(Default)]
struct TraktPlugin {
    state: OnceLock<Arc<Trakt>>,
}

impl TraktPlugin {
    fn trakt(&self) -> ExtResult<&Arc<Trakt>> {
        self.state
            .get()
            .ok_or_else(|| ExtError::Unavailable("plugin is starting".into()))
    }
}

#[async_trait]
impl Plugin for TraktPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Trakt".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Track what you watch on Trakt: playback, watched titles, playback positions, watchlist, favorites and lists – for each choose both ways, only from Trakt, only to Trakt, or off. Also adds Trakt IDs to your library.".into(),
            author: "Kinovna".into(),
            homepage: "https://trakt.tv".into(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::LIBRARY_WRITE.into(),
                permissions::LISTS.into(),
                permissions::NETWORK.into(),
            ],
            user_permissions: Vec::new(),
            capabilities: Capabilities {
                events: sink::KINDS.to_vec(),
                tasks: vec![
                    TaskSpec {
                        id: SYNC_TASK.into(),
                        name: "Sync with Trakt".into(),
                        description: "Syncs watched titles, positions, watchlist, favorites and lists with Trakt for every connected account, in the directions each user chose.".into(),
                        default_schedule: "0 40 */6 * * *".into(),
                    },
                    TaskSpec {
                        id: MATCH_TASK.into(),
                        name: "Match library with Trakt".into(),
                        description: "Adds Trakt IDs (and missing IMDb and TVDB IDs) to movies and series in the library.".into(),
                        default_schedule: "0 10 4 * * *".into(),
                    },
                ],
                account_link: true,
                resume: true,
                external_ids: vec![
                    ExternalIdSpec::new("trakt", "Trakt")
                        .movie_url("https://trakt.tv/search/trakt/{id}?id_type=movie")
                        .series_url("https://trakt.tv/search/trakt/{id}?id_type=show")
                        .episode_url("https://trakt.tv/search/trakt/{id}?id_type=episode"),
                ],
                ..Default::default()
            },
            settings: vec![
                section(
                    spec(
                        CLIENT_ID,
                        "Client ID",
                        "Create an app at trakt.tv/oauth/applications (Redirect URI: urn:ietf:wg:oauth:2.0:oob) and paste its Client ID.",
                        SettingKind::String { max_len: Some(128) },
                        json!(""),
                        false,
                    ),
                    "Trakt app",
                    "Users then connect their own Trakt accounts in My plugins.",
                ),
                spec(
                    CLIENT_SECRET,
                    "Client Secret",
                    "Client Secret of the same Trakt app.",
                    SettingKind::String { max_len: Some(128) },
                    json!(""),
                    true,
                ),
                spec(
                    API_URL,
                    "API URL",
                    "Address of the Trakt API.",
                    SettingKind::Url { allow_empty: false },
                    json!(DEFAULT_API_URL),
                    false,
                ),
            ],
            user_settings: vec![
                section(
                    flag(SCROBBLE_MOVIES, "Scrobble movies", "Show what you play on Trakt; a movie is marked watched there after 80 %.", true),
                    "Playback (Kinovna → Trakt)",
                    "",
                ),
                flag(SCROBBLE_EPISODES, "Scrobble episodes", "Show what you play on Trakt; an episode is marked watched there after 80 %.", true),
                section(
                    direction(
                        WATCHED,
                        "Watched titles",
                        "Titles Trakt already has are never sent again (it would count another play).",
                        Direction::Both,
                        SERVICE,
                    ),
                    "Sync",
                    "For each area choose the direction. Applied by the \"Sync with Trakt\" scheduled task and, with \"Send changes immediately\", right when you change something in Kinovna.",
                ),
                direction(
                    UNWATCHED,
                    "Unwatched titles",
                    "From Trakt: a title watched here but no longer watched on Trakt becomes unwatched (from the second sync on). To Trakt: titles you unmark here are removed from your Trakt history.",
                    Direction::ToService,
                    SERVICE,
                ),
                direction(
                    PROGRESS,
                    "Playback positions",
                    "Where you stopped watching (a newer position wins, watched titles are kept).",
                    Direction::Both,
                    SERVICE,
                ),
                direction(WATCHLIST, "Watchlist", "Kinovna Watchlist and the Trakt watchlist.", Direction::Both, SERVICE),
                direction(FAVORITES, "Favorites", "Kinovna Favorites and Trakt favorites.", Direction::Both, SERVICE),
                direction(
                    LISTS,
                    "Custom lists",
                    "From Trakt: your Trakt lists appear in Kinovna. To Trakt: your Kinovna lists are created there.",
                    Direction::Both,
                    SERVICE,
                ),
                flag(
                    LIVE,
                    "Send changes immediately",
                    "Changes made in Kinovna are sent right away for areas syncing to Trakt. Otherwise only the scheduled task sends them.",
                    true,
                ),
            ],
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let _ = self.state.set(Arc::new(Trakt {
            client: Client::new(host.clone()),
            host: host.clone(),
            library: PluginLibrary::new(host.clone()),
            playing: sink::Playing::default(),
        }));
        Ok(())
    }

    async fn on_event(&self, _host: &Host, event: DomainEvent) -> ExtResult<()> {
        self.trakt()?.on_event(&event).await
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        let progress = host.task_progress(task.run_id);
        let trakt = self.trakt()?;
        match task.task_id.rsplit('.').next() {
            Some(SYNC_TASK) => trakt.library.indexed(trakt.sync_all(&progress)).await,
            Some(MATCH_TASK) => trakt.match_library(&progress).await,
            _ => Err(ExtError::NotFound),
        }
    }

    async fn resume_position(
        &self,
        _host: &Host,
        user_id: Uuid,
        item: ItemInfo,
    ) -> ExtResult<Option<RemotePosition>> {
        self.trakt()?.resume_position(user_id, &item).await
    }

    async fn account_status(&self, _host: &Host, user_id: Uuid) -> ExtResult<AccountStatus> {
        self.trakt()?.status(user_id).await
    }

    async fn account_start(&self, _host: &Host, user_id: Uuid) -> ExtResult<AccountLinkStart> {
        self.trakt()?.start(user_id).await
    }

    async fn account_poll(&self, _host: &Host, user_id: Uuid) -> ExtResult<AccountStatus> {
        self.trakt()?.poll(user_id).await
    }

    async fn account_disconnect(&self, _host: &Host, user_id: Uuid) -> ExtResult<()> {
        self.trakt()?.disconnect(user_id).await
    }
}

fn main() {
    kinovna_plugin_sdk::run(TraktPlugin::default());
}
