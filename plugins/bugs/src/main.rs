//! Kinovna bug tracker as a plugin: anyone with access reports a bug (title, description,
//! severity, version, platforms), others confirm it ("me too") and discuss under it.
//! A developer with the `plugin.bugs.manage` permission takes a bug and changes its status separately on each
//! platform (open → in progress → fixed in a version / won't fix with a reason).
//!
//! Data is in the plugin storage (one key, writes go one by one through a lock). The "Bugs"
//! page is a web UI in the `ui/` folder (source `clients/plugins/bugs`).

mod images;
mod notices;
mod store;

use std::collections::HashMap;

use kinovna_extensions::host::KvStore;
use kinovna_extensions::import::UserDirectory;
use kinovna_extensions::types::UserCtx;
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
use store::{
    Actor, Bug, Fields, IMAGES_MAX, Kind, Message, Platform, PlatformState, Rule, Severity, Status,
    Store,
};

pub const ID: &str = "bugs";
/// Bug management (status on platforms, taking over, editing and deleting others' bugs).
pub const MANAGE: &str = "plugin.bugs.manage";
const STORE_KEY: &str = "store";
/// Server UI language (notification texts).
const UI_LANGUAGE: &str = "general.ui_language";

struct Bugs {
    /// Load–modify–save always runs whole under a lock (two concurrent writes would overwrite each other).
    lock: tokio::sync::Mutex<()>,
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

#[derive(Deserialize)]
struct IdParams {
    id: u32,
}

#[derive(Deserialize)]
struct CreateParams {
    #[serde(flatten)]
    fields: Fields,
    #[serde(default)]
    text: String,
    /// Images as `data:` URLs.
    #[serde(default)]
    images: Vec<String>,
}

#[derive(Deserialize)]
struct ImageParams {
    image: Uuid,
}

#[derive(Deserialize)]
struct EditParams {
    id: u32,
    #[serde(flatten)]
    fields: Fields,
}

#[derive(Deserialize)]
struct StatusParams {
    id: u32,
    /// `None` = all unfinished platforms.
    #[serde(default)]
    platform: Option<Platform>,
    status: Status,
    #[serde(default)]
    version: Option<String>,
    #[serde(default)]
    text: String,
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
    #[serde(default)]
    reply_to: Option<u32>,
    #[serde(default)]
    images: Vec<String>,
}

#[derive(Deserialize)]
struct EditCommentParams {
    id: u32,
    comment_id: u32,
    text: String,
}

#[derive(Deserialize)]
struct WatchParams {
    id: u32,
    on: bool,
}

/// Mentioned users: `@name` in the text by user names (case-insensitive;
/// the name ends with a space or punctuation).
fn mentions(text: &str, users: &HashMap<Uuid, String>) -> Vec<Uuid> {
    let words: Vec<String> = text
        .split('@')
        .skip(1)
        .map(|rest| {
            rest.chars()
                .take_while(|c| c.is_alphanumeric() || matches!(c, '.' | '_' | '-'))
                .collect::<String>()
                .trim_end_matches(['.', '-'])
                .to_lowercase()
        })
        .filter(|w| !w.is_empty())
        .collect();
    let mut found: Vec<Uuid> = users
        .iter()
        .filter(|(_, name)| words.contains(&name.to_lowercase()))
        .map(|(id, _)| *id)
        .collect();
    found.sort();
    found
}

#[derive(Deserialize)]
struct DeleteCommentParams {
    id: u32,
    comment_id: u32,
}

/// Bug for the list (without the thread, only the comment count and description).
#[derive(Serialize)]
struct Summary<'a> {
    id: u32,
    title: &'a str,
    kind: Kind,
    severity: Severity,
    status: Status,
    platforms: &'a [PlatformState],
    found_in: Option<&'a str>,
    created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
    assignee: Option<Uuid>,
    affected: &'a [Uuid],
    comments: usize,
    description: &'a str,
    /// Unread messages of the signed-in user.
    unread: usize,
}

impl<'a> Summary<'a> {
    fn new(b: &'a Bug, user: Uuid) -> Self {
        Self {
            unread: b.unread(user),
            id: b.id,
            title: &b.title,
            kind: b.kind,
            severity: b.severity,
            status: b.status(),
            platforms: &b.platforms,
            found_in: b.found_in.as_deref(),
            created_by: b.created_by,
            created_at: b.created_at,
            updated_at: b.updated_at,
            assignee: b.assignee,
            affected: &b.affected,
            // the description is not counted (it is visible as a preview)
            comments: b
                .comments
                .iter()
                .skip(1)
                .filter(|c| !c.text.is_empty())
                .count(),
            description: b
                .comments
                .first()
                .map(|c| c.text.as_str())
                .unwrap_or_default(),
        }
    }
}

#[derive(Serialize)]
struct Detail<'a> {
    #[serde(flatten)]
    bug: &'a Bug,
    status: Status,
    /// The signed-in user gets notifications from the thread.
    following: bool,
    users: HashMap<Uuid, String>,
}

impl Bugs {
    async fn load(host: &Host) -> ExtResult<Store> {
        Ok(KvStore::get(host, STORE_KEY)
            .await?
            .map(serde_json::from_value)
            .transpose()
            .map_err(|e| ExtError::Other(format!("stored bugs: {e}")))?
            .unwrap_or_default())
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
        KvStore::set(host, STORE_KEY, to_value(&store)?).await?;
        Ok(out)
    }

    async fn users(host: &Host) -> ExtResult<HashMap<Uuid, String>> {
        Ok(UserDirectory::users(host)
            .await?
            .into_iter()
            .map(|u| (u.id, u.username))
            .collect())
    }

    /// Sends a change notification; an error does not fail the action (it is only logged).
    async fn notify(host: &Host, change: Change, id: u32, actor: Uuid, text: &str) {
        Self::notify_except(host, change, id, actor, text, &[]).await;
    }

    /// Notification that `except` do not get (mentioned users have their own).
    async fn notify_except(
        host: &Host,
        change: Change,
        id: u32,
        actor: Uuid,
        text: &str,
        except: &[Uuid],
    ) {
        let result: ExtResult<()> = async {
            let store = Self::load(host).await?;
            let bug = store.get(id).map_err(rule)?;
            let locale = Locale::parse(host.setting_str(UI_LANGUAGE).await?.as_deref());
            let name = Self::users(host).await?.remove(&actor).unwrap_or_default();
            let notify = notices::build(locale, &change, bug, actor, &name, text, except);
            Notifier::notify(host, ID, notify).await?;
            Ok(())
        }
        .await;
        if let Err(e) = result {
            host.log("warn", &format!("notification for bug {id} failed: {e}"))
                .await;
        }
    }

    async fn list(&self, host: &Host, user: Uuid) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let mut bugs: Vec<Summary> = store.bugs.iter().map(|b| Summary::new(b, user)).collect();
        // most recently changed first
        bugs.sort_by_key(|b| std::cmp::Reverse(b.updated_at));
        Ok(json!({ "bugs": bugs, "users": Self::users(host).await? }))
    }

    async fn detail(&self, host: &Host, id: u32, user: Uuid) -> ExtResult<Value> {
        let store = Self::load(host).await?;
        let bug = store.get(id).map_err(rule)?;
        to_value(Detail {
            bug,
            status: bug.status(),
            following: bug.following(user),
            users: Self::users(host).await?,
        })
    }

    /// Change from the detail; returns the current detail.
    async fn change<T>(
        &self,
        host: &Host,
        id: u32,
        user: Uuid,
        change: impl FnOnce(&mut Store) -> Result<T, Rule>,
    ) -> ExtResult<(T, Value)> {
        let out = self.update(host, change).await?;
        Ok((out, self.detail(host, id, user).await?))
    }

    /// Stores the message images (each under its own key) and returns their ids. On error deletes what
    /// it already stored.
    async fn save_images(host: &Host, images: &[String]) -> ExtResult<Vec<Uuid>> {
        if images.len() > IMAGES_MAX {
            return Err(rule(Rule::TooManyImages));
        }
        for data in images {
            images::validate(data).map_err(|e| ExtError::Invalid(e.code().into()))?;
        }
        let mut ids = Vec::with_capacity(images.len());
        for data in images {
            let id = Uuid::now_v7();
            if let Err(e) = KvStore::set(host, &images::key(id), Value::String(data.clone())).await
            {
                Self::delete_images(host, &ids).await;
                return Err(e);
            }
            ids.push(id);
        }
        Ok(ids)
    }

    /// Deletes images from storage; an error is only logged (the message is already gone).
    async fn delete_images(host: &Host, ids: &[Uuid]) {
        for id in ids {
            if let Err(e) = KvStore::delete(host, &images::key(*id)).await {
                host.log("warn", &format!("image {id} delete failed: {e}"))
                    .await;
            }
        }
    }

    /// Message with images: the images are stored first, and deleted again if the message cannot be written.
    async fn with_images<T>(
        &self,
        host: &Host,
        images: &[String],
        write: impl AsyncFnOnce(Vec<Uuid>) -> ExtResult<T>,
    ) -> ExtResult<T> {
        let ids = Self::save_images(host, images).await?;
        match write(ids.clone()).await {
            Ok(out) => Ok(out),
            Err(e) => {
                Self::delete_images(host, &ids).await;
                Err(e)
            }
        }
    }

    /// Notification about a new message: mentions separately, other followers (excluding them) generally.
    async fn notify_message(
        host: &Host,
        change: Change,
        id: u32,
        actor: Uuid,
        text: &str,
        mentioned: Vec<Uuid>,
    ) {
        let mentioned: Vec<Uuid> = mentioned.into_iter().filter(|u| *u != actor).collect();
        if !mentioned.is_empty() {
            Self::notify(host, Change::Mentioned(mentioned.clone()), id, actor, text).await;
        }
        Self::notify_except(host, change, id, actor, text, &mentioned).await;
    }

    /// Opening the thread: the user has it read (saved only when something new arrived).
    async fn open(&self, host: &Host, id: u32, user: Uuid) -> ExtResult<Value> {
        {
            let _guard = self.lock.lock().await;
            let mut store = Self::load(host).await?;
            if store.mark_seen(user, id).map_err(rule)? {
                KvStore::set(host, STORE_KEY, to_value(&store)?).await?;
            }
        }
        self.detail(host, id, user).await
    }
}

#[async_trait]
impl Plugin for Bugs {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Bugs & requests".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Tracker for Kinovna itself: bugs, new features and change requests with priority, version and the platforms they affect (server, web, desktop, Android, Android TV, iOS, tvOS, Tizen, webOS), votes and a conversation with mentions and images. Developers take items and track their status separately on each platform, including the version with the fix."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::USERS_READ.into(),
                permissions::NOTIFICATIONS.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "manage".into(),
                title: "Manage bugs and requests".into(),
                description:
                    "Change the status of bugs on platforms, take them, edit and delete any bug or comment."
                        .into(),
            }],
            capabilities: Capabilities {
                pages: vec![PageSpec {
                    id: "bugs".into(),
                    title: "Bugs & requests".into(),
                    icon: "bug".into(),
                    area: PageArea::Extensions,
                    order: 2,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let ctx = &call.ctx;
        let who = actor(ctx);
        let now = OffsetDateTime::now_utc();
        match call.method.as_str() {
            "config" => {
                // only the backend has the platform list; the UI builds the picker and names from it
                let platforms: Vec<Value> = Platform::ALL
                    .iter()
                    .map(|p| json!({ "id": p, "name": p.name() }))
                    .collect();
                Ok(json!({
                    "user_id": ctx.user_id,
                    "manager": who.manager,
                    "platforms": platforms,
                }))
            }
            "list" => self.list(host, who.user_id).await,
            "get" => {
                let p: IdParams = params(call.params)?;
                self.open(host, p.id, who.user_id).await
            }
            "create" => {
                let p: CreateParams = params(call.params)?;
                let mentioned = mentions(&p.text, &Self::users(host).await?);
                let id = self
                    .with_images(host, &p.images, async |images| {
                        let message = Message {
                            text: p.text.clone(),
                            mentions: mentioned.clone(),
                            images,
                            ..Message::default()
                        };
                        self.update(host, |s| s.create(who, &p.fields, message, now))
                            .await
                    })
                    .await?;
                Self::notify_message(host, Change::Created, id, who.user_id, &p.text, mentioned)
                    .await;
                Ok(json!({ "id": id }))
            }
            "image" => {
                let p: ImageParams = params(call.params)?;
                let data = KvStore::get(host, &images::key(p.image))
                    .await?
                    .ok_or(ExtError::NotFound)?;
                Ok(json!({ "data": data }))
            }
            "edit" => {
                let p: EditParams = params(call.params)?;
                let ((), detail) = self
                    .change(host, p.id, who.user_id, |s| {
                        s.edit(who, p.id, &p.fields, now)
                    })
                    .await?;
                Ok(detail)
            }
            "status" => {
                let p: StatusParams = params(call.params)?;
                let (platforms, detail) = self
                    .change(host, p.id, who.user_id, |s| {
                        s.set_status(
                            who,
                            p.id,
                            p.platform,
                            p.status,
                            p.version.as_deref(),
                            &p.text,
                            now,
                        )
                    })
                    .await?;
                let change = Change::Status(platforms, p.status);
                Self::notify(host, change, p.id, who.user_id, &p.text).await;
                Ok(detail)
            }
            "affect" => {
                let p: AffectParams = params(call.params)?;
                Ok(self
                    .change(host, p.id, who.user_id, |s| s.affect(who, p.id, p.on))
                    .await?
                    .1)
            }
            "comment" => {
                let p: CommentParams = params(call.params)?;
                let mentioned = mentions(&p.text, &Self::users(host).await?);
                let detail = self
                    .with_images(host, &p.images, async |images| {
                        let message = Message {
                            text: p.text.clone(),
                            reply_to: p.reply_to,
                            mentions: mentioned.clone(),
                            images,
                        };
                        let (_, detail) = self
                            .change(host, p.id, who.user_id, |s| {
                                s.comment(who, p.id, message, now)
                            })
                            .await?;
                        Ok(detail)
                    })
                    .await?;
                Self::notify_message(
                    host,
                    Change::Commented,
                    p.id,
                    who.user_id,
                    &p.text,
                    mentioned,
                )
                .await;
                Ok(detail)
            }
            "edit_comment" => {
                let p: EditCommentParams = params(call.params)?;
                let mentioned = mentions(&p.text, &Self::users(host).await?);
                let (added, detail) = self
                    .change(host, p.id, who.user_id, |s| {
                        s.edit_comment(who, p.id, p.comment_id, &p.text, mentioned, now)
                    })
                    .await?;
                if !added.is_empty() {
                    Self::notify(host, Change::Mentioned(added), p.id, who.user_id, &p.text).await;
                }
                Ok(detail)
            }
            "watch" => {
                let p: WatchParams = params(call.params)?;
                Ok(self
                    .change(host, p.id, who.user_id, |s| s.watch(who, p.id, p.on))
                    .await?
                    .1)
            }
            "delete_comment" => {
                let p: DeleteCommentParams = params(call.params)?;
                let (images, detail) = self
                    .change(host, p.id, who.user_id, |s| {
                        s.delete_comment(who, p.id, p.comment_id)
                    })
                    .await?;
                Self::delete_images(host, &images).await;
                Ok(detail)
            }
            "take" => {
                let p: IdParams = params(call.params)?;
                let ((), detail) = self
                    .change(host, p.id, who.user_id, |s| s.take(who, p.id, now))
                    .await?;
                Self::notify(host, Change::Taken, p.id, who.user_id, "").await;
                Ok(detail)
            }
            "release" => {
                let p: IdParams = params(call.params)?;
                Ok(self
                    .change(host, p.id, who.user_id, |s| s.release(who, p.id, now))
                    .await?
                    .1)
            }
            "delete" => {
                let p: IdParams = params(call.params)?;
                let images = self.update(host, |s| s.delete(who, p.id)).await?;
                Self::delete_images(host, &images).await;
                Ok(Value::Null)
            }
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(Bugs {
        lock: tokio::sync::Mutex::new(()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mentions_by_username() {
        let users: HashMap<Uuid, String> = [
            (Uuid::from_u128(1), "Petr".to_owned()),
            (Uuid::from_u128(2), "jana.k".to_owned()),
            (Uuid::from_u128(3), "eva".to_owned()),
        ]
        .into();
        assert_eq!(
            mentions("@petr, mrkni s @jana.k. Mail eva@x.cz", &users),
            vec![Uuid::from_u128(1), Uuid::from_u128(2)]
        );
        assert!(mentions("bez zmínky @", &users).is_empty());
    }
}
