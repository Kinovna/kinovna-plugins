//! Title requests as a Kinovna plugin: a user finds a movie or series on TMDB that
//! is not in the library and requests it (with a note); others can join ("me too")
//! and the request is discussed. An operator with the `plugin.requests.manage` permission
//! takes the request on and closes it after processing (done / rejected with a reason).
//!
//! Data is in the plugin storage (one key, writes go one by one through a lock). The
//! "Requests" page is a web UI in the `ui/` folder (source `clients/plugins/requests`).

mod notices;
mod store;
mod tmdb;

use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload};
use kinovna_extensions::host::{KvStore, LibraryHost};
use kinovna_extensions::import::UserDirectory;
use kinovna_extensions::types::{ItemKind, UserCtx};
use kinovna_plugin_sdk::kit::spec;
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, Notifier, PermissionSpec, Plugin, PluginInfo,
    SettingKind, UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use notices::{Change, Lang};
use store::{Actor, Created, Kind, Request, Rule, Status, Store, Title};
use tmdb::Tmdb;

pub const ID: &str = "requests";
/// Processing requests (take on, close, reopen, delete others').
pub const MANAGE: &str = "plugin.requests.manage";
pub const TMDB_KEY: &str = "plugin.requests.tmdb_key";
const STORE_KEY: &str = "store";
/// Server UI language (notification texts).
const UI_LANGUAGE: &str = "general.ui_language";
/// Longest search text and title data from the client.
const QUERY_MAX: usize = 200;
const TITLE_MAX: usize = 300;
const OVERVIEW_MAX: usize = 2000;

struct Requests {
    tmdb: Tmdb,
    /// Load–modify–save always runs whole under a lock (two concurrent writes would overwrite each other).
    lock: tokio::sync::Mutex<()>,
    /// Unprocessed titles (`None` = not loaded yet): library events about other titles
    /// are thus handled without queries.
    wanted: Mutex<Option<HashSet<(Kind, u64)>>>,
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

/// TMDB language from the user's language (`cs` → `cs-CZ`).
fn tmdb_language(ctx: &UserCtx) -> String {
    match ctx.lang.as_ref().map(|l| l.as_str()) {
        Some(l) if l.contains('-') => l.to_owned(),
        Some("sk") => "sk-SK".into(),
        Some("en") => "en-US".into(),
        _ => "cs-CZ".into(),
    }
}

fn item_kind(kind: Kind) -> ItemKind {
    match kind {
        Kind::Movie => ItemKind::Movie,
        Kind::Series => ItemKind::Series,
    }
}

/// Title data from the client: runtimes and the poster (stored and shown to others).
fn checked(mut title: Title) -> ExtResult<Title> {
    title.title = title.title.trim().to_owned();
    if title.title.is_empty() || title.title.chars().count() > TITLE_MAX || title.tmdb_id == 0 {
        return Err(ExtError::Invalid("invalid title".into()));
    }
    title.original_title = title
        .original_title
        .map(|t| t.trim().chars().take(TITLE_MAX).collect::<String>())
        .filter(|t| !t.is_empty());
    title.overview = title
        .overview
        .map(|o| o.trim().chars().take(OVERVIEW_MAX).collect::<String>())
        .filter(|o| !o.is_empty());
    title.poster = title.poster.filter(|p| tmdb::valid_poster(p));
    Ok(title)
}

#[derive(Deserialize)]
struct IdParams {
    id: u32,
}

#[derive(Deserialize)]
struct SearchParams {
    query: String,
}

#[derive(Deserialize)]
struct CreateParams {
    title: Title,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct VoteParams {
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
    done: bool,
    #[serde(default)]
    text: String,
}

#[derive(Deserialize)]
struct PosterParams {
    path: String,
}

/// Search result: the title, whether it is already in the library and whether someone already requests it.
#[derive(Serialize)]
struct Found {
    #[serde(flatten)]
    title: Title,
    in_library: Option<Uuid>,
    request: Option<RequestRef>,
}

#[derive(Serialize)]
struct RequestRef {
    id: u32,
    status: Status,
}

/// Request for the list (without the thread, only the comment count).
#[derive(Serialize)]
struct Summary<'a> {
    id: u32,
    #[serde(flatten)]
    title: &'a Title,
    status: Status,
    created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
    assignee: Option<Uuid>,
    voters: &'a [Uuid],
    comments: usize,
    in_library: Option<Uuid>,
}

#[derive(Serialize)]
struct Detail<'a> {
    #[serde(flatten)]
    request: &'a Request,
    in_library: Option<Uuid>,
    users: HashMap<Uuid, String>,
}

impl Requests {
    async fn load(host: &Host) -> ExtResult<Store> {
        Ok(KvStore::get(host, STORE_KEY)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| ExtError::Other(format!("stored requests: {e}")))?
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
        *self.wanted.lock().expect("wanted") = Some(store.wanted());
        Ok(out)
    }

    /// Is there interest in the title? Loads the requests on the first query.
    async fn is_wanted(&self, host: &Host, kind: Kind, tmdb_id: u64) -> ExtResult<bool> {
        let known = self.wanted.lock().expect("wanted").clone();
        let wanted = match known {
            Some(wanted) => wanted,
            None => {
                let wanted = Self::load(host).await?.wanted();
                *self.wanted.lock().expect("wanted") = Some(wanted.clone());
                wanted
            }
        };
        Ok(wanted.contains(&(kind, tmdb_id)))
    }

    /// Sends a change notification; an error does not fail the action (it is only logged).
    async fn notify(
        host: &Host,
        change: Change,
        id: u32,
        actor: Option<Uuid>,
        text: &str,
        link: Option<String>,
    ) {
        let result: ExtResult<()> = async {
            let store = Self::load(host).await?;
            let request = store.get(id).map_err(rule)?;
            let lang = Lang::parse(host.setting_str(UI_LANGUAGE).await?.as_deref());
            let name = match actor {
                Some(actor) => Self::users(host).await?.remove(&actor).unwrap_or_default(),
                None => String::new(),
            };
            let link = link.unwrap_or_else(|| notices::link(id));
            let notify = notices::build(lang, change, request, actor, &name, text, link);
            Notifier::notify(host, ID, notify).await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            host.log(
                "warn",
                &format!("notification for request {id} failed: {e}"),
            )
            .await;
        }
    }

    /// A title was added or changed (newly matched with TMDB): closes the request for it.
    async fn item_changed(&self, host: &Host, item_id: Uuid) -> ExtResult<()> {
        // while nobody wants anything, there is no need to ask the library
        if self
            .wanted
            .lock()
            .expect("wanted")
            .as_ref()
            .is_some_and(HashSet::is_empty)
        {
            return Ok(());
        }
        let Some(info) = LibraryHost::item(host, item_id).await? else {
            return Ok(());
        };
        let kind = match info.item.kind {
            ItemKind::Movie => Kind::Movie,
            ItemKind::Series => Kind::Series,
            _ => return Ok(()),
        };
        let Some(tmdb_id) = info
            .item
            .external_ids
            .iter()
            .find(|e| e.provider == "tmdb")
            .and_then(|e| e.id.parse::<u64>().ok())
        else {
            return Ok(());
        };
        if !self.is_wanted(host, kind, tmdb_id).await? {
            return Ok(());
        }
        let now = OffsetDateTime::now_utc();
        let closed = self
            .update(host, |s| Ok(s.fulfil(kind, tmdb_id, now)))
            .await?;
        if let Some(id) = closed {
            Self::notify(
                host,
                Change::Available,
                id,
                None,
                "",
                Some(format!("/items/{item_id}")),
            )
            .await;
        }
        Ok(())
    }

    async fn users(host: &Host) -> ExtResult<HashMap<Uuid, String>> {
        Ok(UserDirectory::users(host)
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect())
    }

    async fn in_library(host: &Host, title: &Title) -> ExtResult<Option<Uuid>> {
        LibraryHost::find(
            host,
            item_kind(title.kind),
            "tmdb",
            &title.tmdb_id.to_string(),
        )
        .await
    }

    async fn tmdb_key(host: &Host) -> ExtResult<String> {
        host.setting_str(TMDB_KEY)
            .await?
            .map(|k| k.trim().to_owned())
            .filter(|k| !k.is_empty())
            .ok_or_else(|| ExtError::NotConfigured("no_key".into()))
    }

    async fn search(&self, host: &Host, ctx: &UserCtx, query: &str) -> ExtResult<Vec<Found>> {
        let query = query.trim();
        if query.chars().count() < 2 || query.chars().count() > QUERY_MAX {
            return Err(ExtError::Invalid("query".into()));
        }
        let key = Self::tmdb_key(host).await?;
        let titles = self.tmdb.search(&key, query, &tmdb_language(ctx)).await?;
        let store = Self::load(host).await?;
        let mut found = Vec::with_capacity(titles.len());
        for title in titles {
            let in_library = Self::in_library(host, &title).await?;
            let request = store.active(title.kind, title.tmdb_id).map(|r| RequestRef {
                id: r.id,
                status: r.status,
            });
            found.push(Found {
                title,
                in_library,
                request,
            });
        }
        Ok(found)
    }

    async fn list(&self, host: &Host) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let mut requests = Vec::with_capacity(store.requests.len());
        for r in &store.requests {
            // rejected ones need not be looked up in the library
            let in_library = if r.status == Status::Rejected {
                None
            } else {
                Self::in_library(host, &r.title).await?
            };
            requests.push(Summary {
                id: r.id,
                title: &r.title,
                status: r.status,
                created_by: r.created_by,
                created_at: r.created_at,
                updated_at: r.updated_at,
                assignee: r.assignee,
                voters: &r.voters,
                comments: r.comments.iter().filter(|c| !c.text.is_empty()).count(),
                in_library,
            });
        }
        // most recently changed first
        requests.sort_by_key(|r| std::cmp::Reverse(r.updated_at));
        Ok(json!({ "requests": requests, "users": Self::users(host).await? }))
    }

    async fn detail(&self, host: &Host, id: u32) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let request = store.get(id).map_err(rule)?;
        to_value(Detail {
            request,
            in_library: Self::in_library(host, &request.title).await?,
            users: Self::users(host).await?,
        })
    }
}

#[async_trait]
impl Plugin for Requests {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Requests".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Users request movies and series that are not in the library (searched on TMDB), join others' requests and discuss them in comments. Operators take requests, then close them as done or rejected."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::USERS_READ.into(),
                permissions::NETWORK.into(),
                permissions::NOTIFICATIONS.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "manage".into(),
                title: "Handle requests".into(),
                description:
                    "Take requests, close them as done or rejected, reopen them and delete any request or comment."
                        .into(),
            }],
            capabilities: Capabilities {
                // the title was added (or newly matched with TMDB) → the request for it is closed
                events: vec![EventKind::ItemAdded, EventKind::ItemUpdated],
                pages: vec![PageSpec {
                    id: "requests".into(),
                    title: "Requests".into(),
                    icon: "message-square-plus".into(),
                    area: PageArea::User,
                    order: 0,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            settings: vec![spec(
                TMDB_KEY,
                "TMDB API key",
                "Used to search titles for new requests. API key (v3) or API read access token from themoviedb.org → Settings → API; it can be the same as the one in Metadata.",
                SettingKind::String { max_len: Some(400) },
                json!(""),
                true,
            )],
            ..Default::default()
        }
    }

    async fn on_event(&self, host: &Host, event: DomainEvent) -> ExtResult<()> {
        match event.payload {
            EventPayload::ItemAdded { item_id } | EventPayload::ItemUpdated { item_id } => {
                self.item_changed(host, item_id).await
            }
            _ => Ok(()),
        }
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let ctx = &call.ctx;
        let who = actor(ctx);
        let now = OffsetDateTime::now_utc();
        match call.method.as_str() {
            "config" => Ok(json!({
                "user_id": ctx.user_id,
                "manager": who.manager,
                "search": Self::tmdb_key(host).await.is_ok(),
            })),
            "search" => {
                let p: SearchParams = params(call.params)?;
                to_value(self.search(host, ctx, &p.query).await?)
            }
            "list" => self.list(host).await,
            "get" => {
                let p: IdParams = params(call.params)?;
                self.detail(host, p.id).await
            }
            "create" => {
                let p: CreateParams = params(call.params)?;
                let title = checked(p.title)?;
                // what is already in the library is not requested (the UI offers to open it right away)
                if Self::in_library(host, &title).await?.is_some() {
                    return Err(ExtError::Invalid("in_library".into()));
                }
                let created = self
                    .update(host, |s| s.create(who, title, &p.note, now))
                    .await?;
                if let Created::New(id) = created {
                    Self::notify(host, Change::Created, id, Some(who.user_id), &p.note, None).await;
                }
                Ok(match created {
                    Created::New(id) => json!({ "id": id, "joined": false }),
                    Created::Joined(id) => json!({ "id": id, "joined": true }),
                })
            }
            "vote" => {
                let p: VoteParams = params(call.params)?;
                self.update(host, |s| s.vote(who, p.id, p.on)).await?;
                self.detail(host, p.id).await
            }
            "comment" => {
                let p: CommentParams = params(call.params)?;
                self.update(host, |s| s.comment(who, p.id, &p.text, now))
                    .await?;
                Self::notify(
                    host,
                    Change::Commented,
                    p.id,
                    Some(who.user_id),
                    &p.text,
                    None,
                )
                .await;
                self.detail(host, p.id).await
            }
            "delete_comment" => {
                let p: DeleteCommentParams = params(call.params)?;
                self.update(host, |s| s.delete_comment(who, p.id, p.comment_id))
                    .await?;
                self.detail(host, p.id).await
            }
            "take" => {
                let p: IdParams = params(call.params)?;
                self.update(host, |s| s.take(who, p.id, now)).await?;
                Self::notify(host, Change::Taken, p.id, Some(who.user_id), "", None).await;
                self.detail(host, p.id).await
            }
            "release" => {
                let p: IdParams = params(call.params)?;
                self.update(host, |s| s.release(who, p.id, now)).await?;
                self.detail(host, p.id).await
            }
            "close" => {
                let p: CloseParams = params(call.params)?;
                self.update(host, |s| s.close(who, p.id, p.done, &p.text, now))
                    .await?;
                let change = if p.done {
                    Change::Done
                } else {
                    Change::Rejected
                };
                Self::notify(host, change, p.id, Some(who.user_id), &p.text, None).await;
                self.detail(host, p.id).await
            }
            "reopen" => {
                let p: IdParams = params(call.params)?;
                self.update(host, |s| s.reopen(who, p.id, now)).await?;
                Self::notify(host, Change::Reopened, p.id, Some(who.user_id), "", None).await;
                self.detail(host, p.id).await
            }
            "delete" => {
                let p: IdParams = params(call.params)?;
                self.update(host, |s| s.delete(who, p.id)).await?;
                Ok(Value::Null)
            }
            "poster" => {
                let p: PosterParams = params(call.params)?;
                Ok(json!({ "url": self.tmdb.poster(&p.path).await? }))
            }
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(Requests {
        tmdb: Tmdb::new(),
        lock: tokio::sync::Mutex::new(()),
        wanted: Mutex::new(None),
    });
}
