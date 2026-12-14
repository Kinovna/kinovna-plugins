//! Jellyfin (https://jellyfin.org) as a Kinovna plugin: one-way synchronization from Jellyfin
//! to Kinovna, running in the background as a scheduled job.
//!
//! - **Library**: 1:1 copy - movies and episodes whose files lie on storage available
//!   to Kinovna too (path mapping "folder in Jellyfin => storage root") are taken over exactly
//!   as in Jellyfin: title, seasons and episodes in its numbering, texts, images and file tracks,
//!   without TMDB matching and without a new analysis (`library.rs`, `mirror.rs`).
//! - **User state**: watched items, resume positions and favorites (`userdata.rs`). Users
//!   are matched by name, exceptions in settings (`mapping.rs`). Each user decides in My plugins
//!   whether to opt in and which areas to import; favorites run add-only so a one-off import
//!   does not keep resurrecting items the user removes in Kinovna.
//!
//! Server address and Jellyfin API key are configured by the administrator; users then enrol
//! themselves in My plugins.

mod client;
mod library;
mod mapping;
mod mirror;
mod model;
mod state;
mod userdata;

use std::sync::{Arc, OnceLock};

use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_plugin_sdk::index::PluginLibrary;
use kinovna_plugin_sdk::kit::{flag, section, spec};
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, Plugin, PluginInfo, SettingKind, TaskRun, TaskSpec,
    UserDirectory, async_trait,
};
use serde_json::json;

use crate::client::Client;
use crate::library::ImportCounts;
use crate::userdata::{Areas, UserCounts};

pub const ID: &str = "jellyfin";

// server settings
pub const URL: &str = "plugin.jellyfin.url";
pub const API_KEY: &str = "plugin.jellyfin.api_key";
pub const IMPORT: &str = "plugin.jellyfin.import_library";
pub const PATH_MAP: &str = "plugin.jellyfin.path_map";
pub const IMPORT_LIMIT: &str = "plugin.jellyfin.import_limit";
pub const PARALLEL: &str = "plugin.jellyfin.parallel";
pub const WATCHED: &str = "plugin.jellyfin.watched";
pub const PROGRESS: &str = "plugin.jellyfin.progress";
pub const FAVORITES: &str = "plugin.jellyfin.favorites";
pub const USER_MAP: &str = "plugin.jellyfin.user_map";
pub const SKIP_USERS: &str = "plugin.jellyfin.skip_users";
// user settings (opt-in one-off import)
pub const USER_ENROLL: &str = "plugin.jellyfin.enroll";
pub const USER_WATCHED: &str = "plugin.jellyfin.my_watched";
pub const USER_FAVORITES: &str = "plugin.jellyfin.my_favorites";
pub const USER_PROGRESS: &str = "plugin.jellyfin.my_progress";
// jobs
pub const SYNC_TASK: &str = "sync";

/// Shared plugin state (created after `initialize`).
pub(crate) struct Jellyfin {
    pub client: Client,
    pub host: Host,
    /// Library (during state synchronization with an in-memory index).
    pub library: PluginLibrary,
}

/// Part of the job progress (`from`-`to`) for one phase.
struct Phase<'a> {
    inner: &'a dyn ProgressReporter,
    from: f64,
    to: f64,
}

impl ProgressReporter for Phase<'_> {
    fn report(&self, progress: f64) {
        self.inner
            .report(self.from + (self.to - self.from) * progress.clamp(0.0, 1.0));
    }
}

impl Jellyfin {
    pub fn library(&self) -> Arc<dyn LibraryHost> {
        self.library.get()
    }

    async fn enabled(&self, key: &str) -> ExtResult<bool> {
        Ok(self
            .host
            .setting(key)
            .await?
            .and_then(|v| v.as_bool())
            .unwrap_or(true))
    }

    /// Job: import of the library and the state of all matched users.
    async fn sync_all(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        let conn = self.client.conn().await?;
        let info = conn.system_info().await?;
        let mut known = state::load_known(&self.host).await?;
        let series = self.series(&conn).await?;

        let library = if self.enabled(IMPORT).await? {
            let phase = Phase {
                inner: progress,
                from: 0.0,
                to: 0.7,
            };
            Some(
                self.import_library(&conn, &series, &mut known, &phase)
                    .await?,
            )
        } else {
            None
        };

        let areas = Areas::load(self).await?;
        let mut users = UserCounts::default();
        let mut pairing_errors = Vec::new();
        if areas.any() {
            let overrides = self.host.setting_str(USER_MAP).await?.unwrap_or_default();
            let skip = self.host.setting_str(SKIP_USERS).await?.unwrap_or_default();
            let (pairs, errors) = mapping::pair_users(
                &UserDirectory::users(&self.host).await?,
                &conn.users().await?,
                &overrides,
                &skip,
            );
            pairing_errors = errors;
            for error in &pairing_errors {
                self.host
                    .log("warn", &format!("user mapping: {error}"))
                    .await;
            }
            let total = pairs.len().max(1) as f64;
            self.library
                .indexed(async {
                    for (i, (user_id, jf)) in pairs.iter().enumerate() {
                        progress.report(0.7 + 0.3 * i as f64 / total);
                        match self
                            .sync_user(&conn, &areas, &known, &series, *user_id, jf, &mut users)
                            .await
                        {
                            Ok(()) => users.users += 1,
                            Err(err) => {
                                users.failed += 1;
                                tracing::warn!(user = %user_id, jellyfin = jf.name, error = %err, "jellyfin: user sync failed");
                            }
                        }
                    }
                    Ok(())
                })
                .await?;
        }
        progress.report(1.0);
        let server = match (info.server_name.as_str(), info.version.as_str()) {
            ("", v) => format!("Jellyfin {v}"),
            (name, v) => format!("{name} (Jellyfin {v})"),
        };
        Ok(outcome(
            server.trim(),
            library.as_ref(),
            &users,
            &pairing_errors,
        ))
    }
}

fn outcome(
    server: &str,
    library: Option<&ImportCounts>,
    users: &UserCounts,
    pairing_errors: &[String],
) -> TaskOutcome {
    let mut parts = Vec::new();
    match library {
        Some(l) => {
            parts.push(format!(
                "library: {} added, {} updated, {} unchanged, {} removed (not in Jellyfin), {} not under a mapped folder, {} missing at the mapped place, {} incomplete in Jellyfin, {} failed",
                l.added, l.existing, l.unchanged, l.removed, l.unmapped, l.missing, l.incomplete, l.failed
            ));
            if !l.errors.is_empty() {
                let mut errors: Vec<(&String, &usize)> = l.errors.iter().collect();
                errors.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
                let top: Vec<String> = errors
                    .iter()
                    .take(5)
                    .map(|(reason, n)| format!("{n}× {reason}"))
                    .collect();
                parts.push(format!("errors: {}", top.join(" | ")));
            }
            if !l.auto_mapped.is_empty() {
                parts.push(format!("folders found: {}", l.auto_mapped.join(", ")));
            }
            if l.retry_later > 0 {
                parts.push(format!("{} failed recently (retried later)", l.retry_later));
            }
            if l.remaining > 0 {
                parts.push(format!("{} left for the next run", l.remaining));
            }
            if let Some(reason) = &l.aborted {
                parts.push(format!("import skipped: {reason}"));
            }
        }
        None => parts.push("library import is off".into()),
    }
    parts.push(format!(
        "{} users: {} marked watched, {} positions, favorites +{} −{}, {} titles not in Kinovna, {} failed",
        users.users,
        users.watched,
        users.positions,
        users.favorites_added,
        users.favorites_removed,
        users.not_found,
        users.failed
    ));
    if !pairing_errors.is_empty() {
        parts.push(format!("user mapping: {}", pairing_errors.join("; ")));
    }
    TaskOutcome {
        message: format!("{server} – {}", parts.join("; ")),
        result: json!({ "library": library, "users": users, "user_mapping_errors": pairing_errors }),
    }
}

#[derive(Default)]
struct JellyfinPlugin {
    state: OnceLock<Arc<Jellyfin>>,
}

#[async_trait]
impl Plugin for JellyfinPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Jellyfin".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "One-way 1:1 copy of a Jellyfin server: movies and series exactly as Jellyfin has them (seasons, episode numbers, names, overviews, images, audio and subtitle tracks). Each user decides in My plugins whether to pull their own Jellyfin favorites, watched titles and playback positions over to Kinovna.".into(),
            author: "Kinovna".into(),
            homepage: "https://jellyfin.org".into(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::LIBRARY_WRITE.into(),
                permissions::LIBRARY_IMPORT.into(),
                permissions::LISTS.into(),
                permissions::USERS_READ.into(),
                permissions::FILES_READ.into(),
                permissions::NETWORK.into(),
            ],
            user_permissions: Vec::new(),
            capabilities: Capabilities {
                tasks: vec![TaskSpec {
                    id: SYNC_TASK.into(),
                    name: "Sync from Jellyfin".into(),
                    description: "Adds new movies and episodes from Jellyfin to the library and brings over watched titles, playback positions and favorites of matched users.".into(),
                    default_schedule: "0 15 * * * *".into(),
                }],
                ..Default::default()
            },
            settings: vec![
                section(
                    spec(
                        URL,
                        "Server address",
                        "Address of the Jellyfin server, e.g. http://192.168.1.10:8096.",
                        SettingKind::Url { allow_empty: true },
                        json!(""),
                        false,
                    ),
                    "Jellyfin server",
                    "Sync goes one way only, from Jellyfin to Kinovna. Nothing is ever changed in Jellyfin.",
                ),
                spec(
                    API_KEY,
                    "API key",
                    "Create one in Jellyfin: Dashboard → API Keys.",
                    SettingKind::String { max_len: Some(128) },
                    json!(""),
                    true,
                ),
                section(
                    flag(
                        IMPORT,
                        "Import library",
                        "Copy movies and series from Jellyfin 1:1: seasons and episode numbers, names, overviews, images and file tracks exactly as in Jellyfin (no TMDB matching, no new file analysis).",
                        true,
                    ),
                    "Library",
                    "Only files Kinovna can reach are imported. Matching folders are found automatically (a Jellyfin file that exists under a Kinovna storage root); set a mapping only if that fails.",
                ),
                spec(
                    PATH_MAP,
                    "Folder mapping (optional)",
                    "Overrides the automatic matching. One rule per line or separated by ';': <folder as Jellyfin sees it> => <storage root name>[/subfolder]. Example: /media/movies => Movies; /media/tv => NAS/TV",
                    SettingKind::String { max_len: Some(4000) },
                    json!(""),
                    false,
                ),
                spec(
                    IMPORT_LIMIT,
                    "Files per run",
                    "Each file is analysed when imported. Larger libraries are imported over several runs.",
                    SettingKind::Integer { min: 1, max: 200_000 },
                    json!(library::DEFAULT_LIMIT),
                    false,
                ),
                spec(
                    PARALLEL,
                    "Files analysed at once",
                    "More is faster but loads the storage and the server more.",
                    SettingKind::Integer { min: 1, max: 16 },
                    json!(library::DEFAULT_PARALLEL),
                    false,
                ),
                section(
                    flag(WATCHED, "Watched titles", "Titles played in Jellyfin since the last sync are marked watched.", true),
                    "Users",
                    "Kinovna and Jellyfin users with the same username are matched automatically.",
                ),
                flag(
                    PROGRESS,
                    "Playback positions",
                    "Where users stopped watching in Jellyfin (only when newer than in Kinovna).",
                    true,
                ),
                flag(
                    FAVORITES,
                    "Favorites",
                    "Movies and series marked as favorite in Jellyfin are added to Favorites (and removed again when unmarked there).",
                    true,
                ),
                spec(
                    USER_MAP,
                    "User mapping",
                    "Only for users with different names: <Kinovna user> = <Jellyfin user>, separated by commas or lines. Example: michal = Michal.S",
                    SettingKind::String { max_len: Some(2000) },
                    json!(""),
                    false,
                ),
                spec(
                    SKIP_USERS,
                    "Skip users",
                    "Users whose watched titles, positions and favorites are no longer brought over (e.g. already migrated and watching only in Kinovna). Kinovna or Jellyfin usernames, separated by commas or lines. Example: michal, petra",
                    SettingKind::String { max_len: Some(2000) },
                    json!(""),
                    false,
                ),
            ],
            user_settings: vec![
                section(
                    flag(
                        USER_ENROLL,
                        "Import my stuff from Jellyfin",
                        "Turn on to bring your Jellyfin favorites, watched titles and playback positions over to Kinovna. The import respects what's selected below and runs with the next scheduled sync. Leave off and nothing of yours is touched.",
                        false,
                    ),
                    "My import",
                    "A one-off bring-over of your own Jellyfin state. Favorites are only added – once imported, anything you later remove in Kinovna stays removed even if it's still favorited in Jellyfin. Admin toggles above still apply: an area the admin disabled stays off for everyone.",
                ),
                flag(
                    USER_FAVORITES,
                    "My favorites",
                    "Movies and series you've favorited in Jellyfin are added to your Kinovna Favorites (add-only – never removes what you keep in Kinovna).",
                    true,
                ),
                flag(
                    USER_WATCHED,
                    "My watched titles",
                    "Titles you've played in Jellyfin are marked watched in Kinovna. Titles you've unmarked in Kinovna stay unmarked.",
                    true,
                ),
                flag(
                    USER_PROGRESS,
                    "My playback positions",
                    "Where you stopped watching in Jellyfin (only when newer than in Kinovna).",
                    true,
                ),
            ],
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let _ = self.state.set(Arc::new(Jellyfin {
            client: Client::new(host.clone()),
            host: host.clone(),
            library: PluginLibrary::new(host.clone()),
        }));
        Ok(())
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        let jellyfin = self
            .state
            .get()
            .ok_or_else(|| ExtError::Unavailable("plugin is starting".into()))?;
        let progress = host.task_progress(task.run_id);
        match task.task_id.rsplit('.').next() {
            Some(SYNC_TASK) => jellyfin.sync_all(&progress).await,
            _ => Err(ExtError::NotFound),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(JellyfinPlugin::default());
}
