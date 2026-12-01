//! Media problem reports as a Kinovna plugin: on a movie, series, season or
//! episode the user reports what does not work (picture, audio, subtitles, playback, metadata), others confirm the same
//! problem ("me too") and the report is discussed. An operator with the
//! `plugin.reports.manage` permission takes the report on and closes it (resolved / dismissed with a reason).
//!
//! What the user last played on the item (version, position, time; from
//! playback events) is attached to the report, so it is visible which file and stream the problem concerns.
//!
//! A new file on an item is written into its unresolved reports (a fix to check),
//! a deleted item closes the reports. Data is in the plugin storage (one key, writes go
//! one by one through a lock). The "Reports" page is a web UI in the `ui/` folder (source
//! `clients/plugins/reports`).

mod notices;
mod store;
mod streams;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload};
use kinovna_extensions::host::{KvStore, LibraryHost};
use kinovna_extensions::import::UserDirectory;
use kinovna_extensions::types::{ItemKind, ItemRef, JsonSchema, UserCtx};
use kinovna_extensions::ui::{ActionResult, UiAction};
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, Notifier, PermissionSpec, Plugin, PluginInfo,
    UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use notices::{Change, Locale};
use store::{Actor, Category, Created, Kind, Report, Rule, Status, Store, Stream, Target};
use streams::{Played, Streams};

pub const ID: &str = "reports";
/// Handling reports (take on, close, reopen, delete others').
pub const MANAGE: &str = "plugin.reports.manage";
/// The "Report a problem" action on an item.
const ACTION: &str = "report";
const STORE_KEY: &str = "store";
/// Server UI language (notification texts).
const UI_LANGUAGE: &str = "general.ui_language";

struct Reports {
    /// Load–modify–save always runs whole under a lock (two concurrent writes would overwrite each other).
    lock: tokio::sync::Mutex<()>,
    /// Items with an unresolved report (`None` = not loaded yet): library events about other
    /// items are thus handled without reading the storage.
    watched: Mutex<Option<HashSet<Uuid>>>,
    /// Last playback of users on items (from playback events).
    streams: Mutex<Streams>,
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

fn to_value<T: Serialize>(value: T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

/// Rule error as an error for the UI (the page translates the code).
fn rule(rule: Rule) -> ExtError {
    match rule {
        Rule::NotFound => ExtError::NotFound,
        Rule::Forbidden => ExtError::Unauthorized(rule.code().into()),
        _ => ExtError::Invalid(rule.code().into()),
    }
}

fn actor(ctx: &UserCtx) -> Actor {
    Actor {
        user_id: ctx.user_id,
        manager: ctx.can(MANAGE),
    }
}

fn user_locale(ctx: &UserCtx) -> Locale {
    Locale::parse(ctx.lang.as_ref().map(|l| l.as_str()))
}

fn kind(kind: ItemKind) -> Kind {
    match kind {
        ItemKind::Movie => Kind::Movie,
        ItemKind::Series => Kind::Series,
        ItemKind::Season => Kind::Season,
        ItemKind::Episode => Kind::Episode,
    }
}

/// Action input (form per `notices::action_schema`); a client without a form sends nothing.
#[derive(Deserialize, Default)]
struct ReportInput {
    #[serde(default)]
    category: Category,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct IdParams {
    id: u32,
}

#[derive(Deserialize)]
struct AffectParams {
    id: u32,
    on: bool,
}

#[derive(Deserialize)]
struct CommentParams {
    id: u32,
    text: String,
}

#[derive(Deserialize)]
struct DeleteCommentParams {
    id: u32,
    comment_id: u32,
}

#[derive(Deserialize)]
struct CloseParams {
    id: u32,
    resolved: bool,
    #[serde(default)]
    text: String,
}

/// Report for the list (without the thread, only the comment count and the description at reporting).
#[derive(Serialize)]
struct Summary<'a> {
    id: u32,
    #[serde(flatten)]
    target: &'a Target,
    category: Category,
    status: Status,
    created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
    assignee: Option<Uuid>,
    affected: &'a [Uuid],
    comments: usize,
    /// Description at reporting (preview in the list).
    description: &'a str,
}

impl<'a> From<&'a Report> for Summary<'a> {
    fn from(r: &'a Report) -> Self {
        let first = r.comments.first();
        Self {
            id: r.id,
            target: &r.target,
            category: r.category,
            status: r.status,
            created_by: r.created_by,
            created_at: r.created_at,
            updated_at: r.updated_at,
            assignee: r.assignee,
            affected: &r.affected,
            // the description at reporting is not counted (it is visible as a preview)
            comments: r
                .comments
                .iter()
                .skip(1)
                .filter(|c| !c.text.is_empty())
                .count(),
            description: first.map(|c| c.text.as_str()).unwrap_or_default(),
        }
    }
}

#[derive(Serialize)]
struct Detail<'a> {
    #[serde(flatten)]
    report: &'a Report,
    /// The item is still in the library (it can be opened).
    exists: bool,
    users: HashMap<Uuid, String>,
}

impl Reports {
    async fn load(host: &Host) -> ExtResult<Store> {
        Ok(KvStore::get(host, STORE_KEY)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| ExtError::Other(format!("stored reports: {e}")))?
            .unwrap_or_default())
    }

    async fn save(host: &Host, store: &Store) -> ExtResult<()> {
        KvStore::set(host, STORE_KEY, to_value(store)?).await
    }

    /// Edit under a lock; saved only on success.
    async fn update<T>(
        &self,
        host: &Host,
        change: impl FnOnce(&mut Store) -> Result<T, Rule>,
    ) -> ExtResult<T> {
        let _guard = self.lock.lock().await;
        let mut store = Self::load(host).await?;
        let out = change(&mut store).map_err(rule)?;
        Self::save(host, &store).await?;
        *self.watched.lock().expect("watched") = Some(store.watched());
        Ok(out)
    }

    /// Does the item have an unresolved report? Loads the storage on the first query.
    async fn is_watched(&self, host: &Host, item_id: Uuid) -> ExtResult<bool> {
        let known = self.watched.lock().expect("watched").clone();
        let watched = match known {
            Some(watched) => watched,
            None => {
                let watched = Self::load(host).await?.watched();
                *self.watched.lock().expect("watched") = Some(watched.clone());
                watched
            }
        };
        Ok(watched.contains(&item_id))
    }

    /// Sends a change notification; an error does not fail the action (it is only logged).
    async fn notify(host: &Host, change: Change, id: u32, actor: Option<Uuid>, text: &str) {
        let result: ExtResult<()> = async {
            let store = Self::load(host).await?;
            let report = store.get(id).map_err(rule)?;
            let locale = Locale::parse(host.setting_str(UI_LANGUAGE).await?.as_deref());
            let name = match actor {
                Some(actor) => Self::users(host).await?.remove(&actor).unwrap_or_default(),
                None => String::new(),
            };
            let notify = notices::build(
                locale,
                change,
                report,
                actor,
                &name,
                text,
                notices::link(id),
            );
            Notifier::notify(host, ID, notify).await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            host.log("warn", &format!("notification for report {id} failed: {e}"))
                .await;
        }
    }

    /// Library event on an item with a report (new file, deletion).
    async fn library_changed(
        &self,
        host: &Host,
        item_id: Uuid,
        change: Change,
        apply: fn(&mut Store, Uuid, OffsetDateTime) -> Vec<u32>,
    ) -> ExtResult<()> {
        if !self.is_watched(host, item_id).await? {
            return Ok(());
        }
        let now = OffsetDateTime::now_utc();
        let ids = self.update(host, |s| Ok(apply(s, item_id, now))).await?;
        for id in ids {
            Self::notify(host, change, id, None, "").await;
        }
        Ok(())
    }

    /// Playback for a report: looks the file up in the library (version label, file name).
    async fn stream(host: &Host, user_id: Uuid, played: Played) -> Stream {
        // the file page starts after the previous ID, so the first one is the one sought (IDs are
        // BINARY(16) in the database, ordered the same as a number)
        let before = Uuid::from_u128(played.file_id.as_u128().saturating_sub(1));
        let file = match LibraryHost::library_files(host, None, Some(before), 1).await {
            Ok(files) => files.into_iter().find(|f| f.file_id == played.file_id),
            Err(e) => {
                host.log(
                    "warn",
                    &format!("file {} lookup failed: {e}", played.file_id),
                )
                .await;
                None
            }
        };
        Stream {
            user_id,
            file_id: played.file_id,
            label: file.as_ref().and_then(|f| f.label.clone()),
            file_name: file.and_then(|f| {
                f.rel_path
                    .rsplit('/')
                    .next()
                    .map(str::to_owned)
                    .filter(|n| !n.is_empty())
            }),
            position_ms: played.position_ms,
            played_at: played.at,
        }
    }

    async fn users(host: &Host) -> ExtResult<HashMap<Uuid, String>> {
        Ok(UserDirectory::users(host)
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect())
    }

    /// Reported item including the series (for a season and an episode).
    async fn target(host: &Host, item: &ItemRef) -> ExtResult<Target> {
        let series = match item.kind {
            ItemKind::Season | ItemKind::Episode => LibraryHost::item(host, item.id)
                .await?
                .and_then(|info| info.series),
            _ => None,
        };
        Ok(Target {
            item_id: item.id,
            kind: kind(item.kind),
            title: item.title.clone(),
            year: item.year.or(series.as_ref().and_then(|s| s.year)),
            series_id: series.as_ref().map(|s| s.id),
            series_title: series.map(|s| s.title),
            season: item.season_number,
            episode: item.episode_number,
        })
    }

    async fn list(&self, host: &Host) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let mut reports: Vec<Summary> = store.reports.iter().map(Summary::from).collect();
        // most recently changed first
        reports.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        Ok(json!({ "reports": reports, "users": Self::users(host).await? }))
    }

    async fn detail(&self, host: &Host, id: u32) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let report = store.get(id).map_err(rule)?;
        to_value(Detail {
            report,
            exists: LibraryHost::item(host, report.target.item_id)
                .await?
                .is_some(),
            users: Self::users(host).await?,
        })
    }

    /// Change from the detail; returns the current detail.
    async fn change(
        &self,
        host: &Host,
        id: u32,
        change: impl FnOnce(&mut Store) -> Result<(), Rule>,
    ) -> ExtResult<Value> {
        self.update(host, change).await?;
        self.detail(host, id).await
    }
}

#[async_trait]
impl Plugin for Reports {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Reports".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Users report problems with movies, series and episodes in the library (picture, sound, subtitles, playback, metadata, stream) right from the title page, together with the file (version) and playback position they were streaming; others can confirm them and discuss them in comments. Operators take reports, then close them as resolved or dismissed."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::USERS_READ.into(),
                permissions::NOTIFICATIONS.into(),
                // label and name of the played file for the report
                permissions::FILES_READ.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "manage".into(),
                title: "Handle reports".into(),
                description:
                    "Take reports, close them as resolved or dismissed, reopen them and delete any report or comment."
                        .into(),
            }],
            capabilities: Capabilities {
                // new file = a fix to check, deleted item = the report closes
                // playback = stream context for the report
                events: vec![
                    EventKind::FileAdded,
                    EventKind::ItemRemoved,
                    EventKind::PlaybackStarted,
                    EventKind::PlaybackProgress,
                    EventKind::PlaybackStopped,
                ],
                item_actions: true,
                pages: vec![PageSpec {
                    id: "reports".into(),
                    title: "Reports".into(),
                    icon: "flag".into(),
                    area: PageArea::User,
                    order: 1,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    async fn on_event(&self, host: &Host, event: DomainEvent) -> ExtResult<()> {
        let playback = match event.payload {
            EventPayload::PlaybackStarted {
                item_id, file_id, ..
            } => Some((item_id, file_id, None)),
            EventPayload::PlaybackProgress {
                item_id,
                file_id,
                position_ms,
                ..
            }
            | EventPayload::PlaybackStopped {
                item_id,
                file_id,
                position_ms,
            } => Some((item_id, file_id, Some(position_ms))),
            _ => None,
        };
        if let (Some((item_id, file_id, position)), Some(user_id)) = (playback, event.user_id) {
            self.streams.lock().expect("streams").record(
                user_id,
                item_id,
                file_id,
                position,
                event.occurred_at,
            );
            return Ok(());
        }
        match event.payload {
            EventPayload::FileAdded { item_id, .. } => {
                self.library_changed(host, item_id, Change::FileAdded, Store::file_added)
                    .await
            }
            EventPayload::ItemRemoved { item_id } => {
                self.library_changed(host, item_id, Change::Removed, Store::removed)
                    .await
            }
            _ => Ok(()),
        }
    }

    async fn item_actions(
        &self,
        _host: &Host,
        ctx: UserCtx,
        _item: ItemRef,
    ) -> ExtResult<Vec<UiAction>> {
        let locale = user_locale(&ctx);
        Ok(vec![UiAction {
            id: ACTION.into(),
            label: notices::action_texts(locale).label.into(),
            icon: Some("flag".into()),
            input_schema: Some(JsonSchema(notices::action_schema(locale))),
        }])
    }

    async fn invoke_action(
        &self,
        host: &Host,
        ctx: UserCtx,
        action_id: String,
        item: ItemRef,
        input: Value,
    ) -> ExtResult<ActionResult> {
        if action_id != ACTION {
            return Err(ExtError::NotFound);
        }
        let input: ReportInput = if input.is_null() {
            ReportInput::default()
        } else {
            params(input)?
        };
        let who = actor(&ctx);
        let target = Self::target(host, &item).await?;
        let now = OffsetDateTime::now_utc();
        let played = self
            .streams
            .lock()
            .expect("streams")
            .recent(who.user_id, item.id, now);
        let stream = match played {
            Some(played) => Some(Self::stream(host, who.user_id, played).await),
            None => None,
        };
        let created = self
            .update(host, |s| {
                let created = s.create(who, target, input.category, &input.text, now)?;
                if let (Created::New(id) | Created::Joined(id), Some(stream)) = (created, stream) {
                    s.attach_stream(id, stream)?;
                }
                Ok(created)
            })
            .await?;
        let (id, joined) = match created {
            Created::New(id) => {
                Self::notify(host, Change::Created, id, Some(who.user_id), &input.text).await;
                (id, false)
            }
            Created::Joined(id) => {
                if !input.text.trim().is_empty() {
                    Self::notify(host, Change::Commented, id, Some(who.user_id), &input.text).await;
                }
                (id, true)
            }
        };
        Ok(ActionResult {
            message: Some(notices::reported(user_locale(&ctx), id, joined)),
            refresh: false,
        })
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let ctx = &call.ctx;
        let who = actor(ctx);
        let now = OffsetDateTime::now_utc();
        match call.method.as_str() {
            "config" => Ok(json!({ "user_id": ctx.user_id, "manager": who.manager })),
            "list" => self.list(host).await,
            "get" => {
                let p: IdParams = params(call.params)?;
                self.detail(host, p.id).await
            }
            "affect" => {
                let p: AffectParams = params(call.params)?;
                self.change(host, p.id, |s| s.affect(who, p.id, p.on)).await
            }
            "comment" => {
                let p: CommentParams = params(call.params)?;
                let detail = self
                    .change(host, p.id, |s| s.comment(who, p.id, &p.text, now))
                    .await?;
                Self::notify(host, Change::Commented, p.id, Some(who.user_id), &p.text).await;
                Ok(detail)
            }
            "delete_comment" => {
                let p: DeleteCommentParams = params(call.params)?;
                self.change(host, p.id, |s| s.delete_comment(who, p.id, p.comment_id))
                    .await
            }
            "take" => {
                let p: IdParams = params(call.params)?;
                let detail = self.change(host, p.id, |s| s.take(who, p.id, now)).await?;
                Self::notify(host, Change::Taken, p.id, Some(who.user_id), "").await;
                Ok(detail)
            }
            "release" => {
                let p: IdParams = params(call.params)?;
                self.change(host, p.id, |s| s.release(who, p.id, now)).await
            }
            "close" => {
                let p: CloseParams = params(call.params)?;
                let detail = self
                    .change(host, p.id, |s| s.close(who, p.id, p.resolved, &p.text, now))
                    .await?;
                let change = if p.resolved {
                    Change::Resolved
                } else {
                    Change::Dismissed
                };
                Self::notify(host, change, p.id, Some(who.user_id), &p.text).await;
                Ok(detail)
            }
            "reopen" => {
                let p: IdParams = params(call.params)?;
                let detail = self
                    .change(host, p.id, |s| s.reopen(who, p.id, now))
                    .await?;
                Self::notify(host, Change::Reopened, p.id, Some(who.user_id), "").await;
                Ok(detail)
            }
            "delete" => {
                let p: IdParams = params(call.params)?;
                self.update(host, |s| s.delete(who, p.id)).await?;
                Ok(Value::Null)
            }
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(Reports {
        lock: tokio::sync::Mutex::new(()),
        watched: Mutex::new(None),
        streams: Mutex::new(Streams::default()),
    });
}
