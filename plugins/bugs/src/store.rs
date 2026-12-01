//! Application bugs and their rules (no I/O, so it can be tested).
//!
//! A bug concerns one or more platforms and each platform has its own status: `open` →
//! `in_progress` → `fixed` / `wont_fix` (with the fix version). The overall bug status is derived from the platforms
//! (`Bug::status`). Every change is written to the comment thread as an event.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Longest comment or description (characters).
pub const COMMENT_MAX: usize = 4000;
/// Longest bug title (characters).
pub const TITLE_MAX: usize = 200;
/// Longest version label (characters).
pub const VERSION_MAX: usize = 40;
/// Most images in one message.
pub const IMAGES_MAX: usize = 6;

/// Platform (client or server) on which the bug appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Platform {
    Server,
    Web,
    /// Desktop app (Windows, macOS, Linux).
    Desktop,
    Android,
    AndroidTv,
    Ios,
    Tvos,
    /// Samsung TV.
    Tizen,
    /// LG TV.
    Webos,
}

impl Platform {
    pub const ALL: [Self; 9] = [
        Self::Server,
        Self::Web,
        Self::Desktop,
        Self::Android,
        Self::AndroidTv,
        Self::Ios,
        Self::Tvos,
        Self::Tizen,
        Self::Webos,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "Server",
            Self::Web => "Web",
            Self::Desktop => "Desktop",
            Self::Android => "Android",
            Self::AndroidTv => "Android TV",
            Self::Ios => "iOS",
            Self::Tvos => "tvOS",
            Self::Tizen => "Tizen",
            Self::Webos => "webOS",
        }
    }
}

/// Entry kind: a bug, a new feature, or a change (improvement) of an existing one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    #[default]
    Bug,
    Feature,
    Change,
}

/// Bug severity (priority for features and changes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Crashes, data loss, cannot sign in or play.
    Critical,
    High,
    #[default]
    Normal,
    /// Cosmetic, typo.
    Low,
}

/// Bug status on a platform (and the overall bug status).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    InProgress,
    Fixed,
    /// Will not be fixed (not a bug, impossible, not worth it); always with a reason.
    WontFix,
}

impl Status {
    pub fn is_done(self) -> bool {
        matches!(self, Self::Fixed | Self::WontFix)
    }
}

/// Bug status on one platform.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlatformState {
    pub platform: Platform,
    pub status: Status,
    /// Fix version.
    #[serde(default)]
    pub version: Option<String>,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
}

/// Change in the thread (a comment without an event is plain text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Created,
    /// Change of title, severity, version or platforms.
    Edited,
    Taken,
    Released,
    /// Status change on a platform (`Comment::platform`, `Comment::status`).
    Status,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    pub user_id: Uuid,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub event: Option<Event>,
    /// For a status change: the platform and the new status.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform: Option<Platform>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Reply to a comment (its id).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<u32>,
    /// Mentioned users (`@name` in the text).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<Uuid>,
    /// Attached images (the data is in storage under `img/<id>`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Uuid>,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
    /// When the author last edited the text.
    #[serde(
        default,
        with = "time::serde::rfc3339::option",
        skip_serializing_if = "Option::is_none"
    )]
    pub edited_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bug {
    pub id: u32,
    pub title: String,
    /// Older entries without a kind are bugs.
    #[serde(default)]
    pub kind: Kind,
    pub severity: Severity,
    pub platforms: Vec<PlatformState>,
    /// Version in which the bug was found.
    #[serde(default)]
    pub found_in: Option<String>,
    pub created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Who is fixing the bug.
    #[serde(default)]
    pub assignee: Option<Uuid>,
    /// Who confirmed the bug ("me too"), without the author.
    #[serde(default)]
    pub affected: Vec<Uuid>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// Who follows the bug (notifications about comments and changes even without taking part in the thread).
    #[serde(default)]
    pub watchers: Vec<Uuid>,
    /// Who muted the thread (gets no comment notifications, even as a participant).
    #[serde(default)]
    pub muted: Vec<Uuid>,
    /// Last read comment of each user (unread in the list).
    #[serde(default)]
    pub seen: BTreeMap<Uuid, u32>,
}

impl Bug {
    /// Overall status: done only when all platforms are done (fixed if at least
    /// one is fixed); otherwise in progress if at least one is in progress; otherwise open.
    pub fn status(&self) -> Status {
        let states = || self.platforms.iter().map(|p| p.status);
        if states().all(Status::is_done) {
            if states().any(|s| s == Status::Fixed) {
                Status::Fixed
            } else {
                Status::WontFix
            }
        } else if states().any(|s| s == Status::InProgress) {
            Status::InProgress
        } else {
            Status::Open
        }
    }

    /// Adds a message to the thread (the author has it read) and returns it to be completed.
    fn push(
        &mut self,
        actor: Uuid,
        text: String,
        event: Option<Event>,
        now: OffsetDateTime,
    ) -> &mut Comment {
        let id = self.last_comment() + 1;
        self.seen.insert(actor, id);
        self.updated_at = now;
        self.comments.push(Comment {
            id,
            user_id: actor,
            text,
            event,
            platform: None,
            status: None,
            version: None,
            reply_to: None,
            mentions: Vec::new(),
            images: Vec::new(),
            at: now,
            edited_at: None,
        });
        self.comments.last_mut().expect("just pushed")
    }

    fn last_comment(&self) -> u32 {
        self.comments.iter().map(|c| c.id).max().unwrap_or(0)
    }

    /// Unread messages of the user (from others, after the last read one).
    pub fn unread(&self, user: Uuid) -> usize {
        let seen = self.seen.get(&user).copied().unwrap_or(0);
        self.comments
            .iter()
            .filter(|c| c.id > seen && c.user_id != user)
            .count()
    }

    /// Who gets notifications about the thread: author, confirmers, assignee, commenters
    /// and followers, without those who muted the thread.
    pub fn followers(&self) -> Vec<Uuid> {
        let mut users = self.participants();
        users.extend(&self.watchers);
        users.retain(|u| !self.muted.contains(u));
        users.sort();
        users.dedup();
        users
    }

    /// Thread participants: author, confirmers, assignee and commenters.
    fn participants(&self) -> Vec<Uuid> {
        let mut users = self.reporters();
        users.extend(self.assignee);
        users.extend(self.comments.iter().map(|c| c.user_id));
        users
    }

    /// Does the user follow the thread (gets notifications)?
    pub fn following(&self, user: Uuid) -> bool {
        self.followers().contains(&user)
    }

    /// All images in the thread.
    pub fn images(&self) -> Vec<Uuid> {
        self.comments
            .iter()
            .flat_map(|c| c.images.iter().copied())
            .collect()
    }

    /// Who has the bug: the author and whoever confirmed it.
    pub fn reporters(&self) -> Vec<Uuid> {
        let mut users = vec![self.created_by];
        users.extend(&self.affected);
        users
    }

    /// Can still be withdrawn by the author (nobody is working on it).
    fn untouched(&self) -> bool {
        self.assignee.is_none() && self.platforms.iter().all(|p| p.status == Status::Open)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub next_id: u32,
    #[serde(default)]
    pub bugs: Vec<Bug>,
}

/// Rule error; the UI translates the code (`err_<code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    NotFound,
    Forbidden,
    /// A transition that makes no sense in the current status.
    State,
    EmptyTitle,
    TitleTooLong,
    EmptyComment,
    CommentTooLong,
    VersionTooLong,
    /// Bug without a platform.
    NoPlatform,
    /// More images than fit in a message.
    TooManyImages,
    /// "Won't fix" without a reason.
    ReasonRequired,
}

impl Rule {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::State => "state",
            Self::EmptyTitle => "empty_title",
            Self::TitleTooLong => "title_too_long",
            Self::EmptyComment => "empty_comment",
            Self::CommentTooLong => "comment_too_long",
            Self::VersionTooLong => "version_too_long",
            Self::NoPlatform => "no_platform",
            Self::TooManyImages => "too_many_images",
            Self::ReasonRequired => "reason_required",
        }
    }
}

/// Who performs the action: the user and whether they may manage bugs (developer).
#[derive(Debug, Clone, Copy)]
pub struct Actor {
    pub user_id: Uuid,
    pub manager: bool,
}

fn clean(text: &str) -> Result<String, Rule> {
    let text = text.trim();
    if text.chars().count() > COMMENT_MAX {
        return Err(Rule::CommentTooLong);
    }
    Ok(text.to_owned())
}

fn clean_title(title: &str) -> Result<String, Rule> {
    let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
    if title.is_empty() {
        return Err(Rule::EmptyTitle);
    }
    if title.chars().count() > TITLE_MAX {
        return Err(Rule::TitleTooLong);
    }
    Ok(title)
}

fn clean_version(version: Option<&str>) -> Result<Option<String>, Rule> {
    let version = version.map(str::trim).filter(|v| !v.is_empty());
    if version.is_some_and(|v| v.chars().count() > VERSION_MAX) {
        return Err(Rule::VersionTooLong);
    }
    Ok(version.map(str::to_owned))
}

/// Platforms without repeats, in a fixed order.
fn clean_platforms(platforms: &[Platform]) -> Result<Vec<Platform>, Rule> {
    let mut platforms = platforms.to_vec();
    platforms.sort();
    platforms.dedup();
    if platforms.is_empty() {
        return Err(Rule::NoPlatform);
    }
    Ok(platforms)
}

/// New message in the thread.
#[derive(Debug, Clone, Default)]
pub struct Message {
    pub text: String,
    /// Reply to a comment.
    pub reply_to: Option<u32>,
    /// Mentioned users.
    pub mentions: Vec<Uuid>,
    /// Already stored images.
    pub images: Vec<Uuid>,
}

#[cfg(test)]
impl Message {
    pub fn text(text: &str) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }
}

fn check_images(images: &[Uuid]) -> Result<(), Rule> {
    if images.len() > IMAGES_MAX {
        return Err(Rule::TooManyImages);
    }
    Ok(())
}

/// Bug data from the form (new and edit).
#[derive(Debug, Clone, Default, Deserialize)]
pub struct Fields {
    pub title: String,
    #[serde(default)]
    pub kind: Kind,
    #[serde(default)]
    pub severity: Severity,
    pub platforms: Vec<Platform>,
    #[serde(default)]
    pub found_in: Option<String>,
}

impl Store {
    pub fn get(&self, id: u32) -> Result<&Bug, Rule> {
        self.bugs.iter().find(|b| b.id == id).ok_or(Rule::NotFound)
    }

    fn get_mut(&mut self, id: u32) -> Result<&mut Bug, Rule> {
        self.bugs
            .iter_mut()
            .find(|b| b.id == id)
            .ok_or(Rule::NotFound)
    }

    fn managed(&mut self, actor: Actor, id: u32) -> Result<&mut Bug, Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        self.get_mut(id)
    }

    /// New bug; the description is the first message of the thread.
    pub fn create(
        &mut self,
        actor: Actor,
        fields: &Fields,
        message: Message,
        now: OffsetDateTime,
    ) -> Result<u32, Rule> {
        let title = clean_title(&fields.title)?;
        let platforms = clean_platforms(&fields.platforms)?;
        let found_in = clean_version(fields.found_in.as_deref())?;
        let text = clean(&message.text)?;
        check_images(&message.images)?;
        self.next_id = self
            .next_id
            .max(self.bugs.iter().map(|b| b.id).max().unwrap_or(0))
            + 1;
        let mut bug = Bug {
            id: self.next_id,
            title,
            kind: fields.kind,
            severity: fields.severity,
            platforms: platforms
                .into_iter()
                .map(|platform| PlatformState {
                    platform,
                    status: Status::Open,
                    version: None,
                    updated_at: now,
                })
                .collect(),
            found_in,
            created_by: actor.user_id,
            created_at: now,
            updated_at: now,
            assignee: None,
            affected: Vec::new(),
            comments: Vec::new(),
            watchers: Vec::new(),
            muted: Vec::new(),
            seen: BTreeMap::new(),
        };
        let description = bug.push(actor.user_id, text, Some(Event::Created), now);
        description.mentions = message.mentions;
        description.mentions.retain(|u| *u != actor.user_id);
        description.images = message.images;
        self.bugs.push(bug);
        Ok(self.next_id)
    }

    /// Edit of the data: the author while nobody works on the bug, a developer any time. New platforms
    /// start as open, removed ones vanish together with their status.
    pub fn edit(
        &mut self,
        actor: Actor,
        id: u32,
        fields: &Fields,
        now: OffsetDateTime,
    ) -> Result<(), Rule> {
        let title = clean_title(&fields.title)?;
        let platforms = clean_platforms(&fields.platforms)?;
        let found_in = clean_version(fields.found_in.as_deref())?;
        let bug = self.get_mut(id)?;
        if !actor.manager && !(bug.created_by == actor.user_id && bug.untouched()) {
            return Err(Rule::Forbidden);
        }
        let current: Vec<Platform> = bug.platforms.iter().map(|p| p.platform).collect();
        if bug.title == title
            && bug.kind == fields.kind
            && bug.severity == fields.severity
            && bug.found_in == found_in
            && current == platforms
        {
            return Ok(());
        }
        bug.platforms.retain(|p| platforms.contains(&p.platform));
        for platform in platforms {
            if !current.contains(&platform) {
                bug.platforms.push(PlatformState {
                    platform,
                    status: Status::Open,
                    version: None,
                    updated_at: now,
                });
            }
        }
        bug.platforms.sort_by_key(|p| p.platform);
        bug.title = title;
        bug.kind = fields.kind;
        bug.severity = fields.severity;
        bug.found_in = found_in;
        bug.push(actor.user_id, String::new(), Some(Event::Edited), now);
        Ok(())
    }

    /// Status change on a platform (`None` = on all that are not done yet). "Won't fix"
    /// requires a reason. Returns the platforms the change concerned.
    #[allow(clippy::too_many_arguments)]
    pub fn set_status(
        &mut self,
        actor: Actor,
        id: u32,
        platform: Option<Platform>,
        status: Status,
        version: Option<&str>,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<Vec<Platform>, Rule> {
        let text = clean(text)?;
        let version = clean_version(version)?;
        if status == Status::WontFix && text.is_empty() {
            return Err(Rule::ReasonRequired);
        }
        let bug = self.managed(actor, id)?;
        let targets: Vec<Platform> = match platform {
            Some(platform) => {
                let state = bug
                    .platforms
                    .iter()
                    .find(|p| p.platform == platform)
                    .ok_or(Rule::State)?;
                if state.status == status && state.version == version {
                    return Err(Rule::State);
                }
                vec![platform]
            }
            None => bug
                .platforms
                .iter()
                .filter(|p| !p.status.is_done() && p.status != status)
                .map(|p| p.platform)
                .collect(),
        };
        if targets.is_empty() {
            return Err(Rule::State);
        }
        for state in bug
            .platforms
            .iter_mut()
            .filter(|p| targets.contains(&p.platform))
        {
            state.status = status;
            state.version = if status == Status::Fixed {
                version.clone()
            } else {
                None
            };
            state.updated_at = now;
        }
        // the bug is being worked on: whoever moved it handles it (unless someone already has it)
        if status == Status::InProgress {
            bug.assignee.get_or_insert(actor.user_id);
        }
        let comment = bug.push(actor.user_id, text, Some(Event::Status), now);
        comment.platform = platform;
        comment.status = Some(status);
        comment.version = version.filter(|_| status == Status::Fixed);
        Ok(targets)
    }

    /// Toggle "me too" (not for the author, who reported the bug themselves).
    pub fn affect(&mut self, actor: Actor, id: u32, on: bool) -> Result<(), Rule> {
        let bug = self.get_mut(id)?;
        if bug.created_by == actor.user_id || bug.status().is_done() {
            return Err(Rule::State);
        }
        bug.affected.retain(|v| *v != actor.user_id);
        if on {
            bug.affected.push(actor.user_id);
        }
        Ok(())
    }

    /// Comment, optionally a reply to another (`reply_to`), with user mentions. Returns its id.
    pub fn comment(
        &mut self,
        actor: Actor,
        id: u32,
        message: Message,
        now: OffsetDateTime,
    ) -> Result<u32, Rule> {
        let text = clean(&message.text)?;
        check_images(&message.images)?;
        if text.is_empty() && message.images.is_empty() {
            return Err(Rule::EmptyComment);
        }
        let bug = self.get_mut(id)?;
        if message
            .reply_to
            .is_some_and(|r| !bug.comments.iter().any(|c| c.id == r))
        {
            return Err(Rule::NotFound);
        }
        let comment = bug.push(actor.user_id, text, None, now);
        comment.reply_to = message.reply_to;
        comment.mentions = message.mentions;
        comment.mentions.retain(|u| *u != actor.user_id);
        comment.images = message.images;
        Ok(comment.id)
    }

    /// Edit of one's own comment or bug description (author only; events are not edited).
    /// Returns newly mentioned users (those mentioned earlier already got a notification).
    pub fn edit_comment(
        &mut self,
        actor: Actor,
        id: u32,
        comment_id: u32,
        text: &str,
        mentions: Vec<Uuid>,
        now: OffsetDateTime,
    ) -> Result<Vec<Uuid>, Rule> {
        let text = clean(text)?;
        let comment = self
            .get_mut(id)?
            .comments
            .iter_mut()
            .find(|c| c.id == comment_id)
            .ok_or(Rule::NotFound)?;
        if comment.event.is_some_and(|e| e != Event::Created) {
            return Err(Rule::State);
        }
        if comment.user_id != actor.user_id {
            return Err(Rule::Forbidden);
        }
        if text.is_empty() && comment.event.is_none() && comment.images.is_empty() {
            return Err(Rule::EmptyComment);
        }
        if comment.text == text {
            return Ok(Vec::new());
        }
        let added: Vec<Uuid> = mentions
            .iter()
            .filter(|u| **u != actor.user_id && !comment.mentions.contains(u))
            .copied()
            .collect();
        comment.text = text;
        comment.mentions = mentions;
        comment.mentions.retain(|u| *u != actor.user_id);
        comment.edited_at = Some(now);
        Ok(added)
    }

    /// Follow / unfollow the thread (notifications about comments and changes).
    pub fn watch(&mut self, actor: Actor, id: u32, on: bool) -> Result<(), Rule> {
        let bug = self.get_mut(id)?;
        bug.watchers.retain(|u| *u != actor.user_id);
        bug.muted.retain(|u| *u != actor.user_id);
        if on {
            bug.watchers.push(actor.user_id);
        } else if bug.following(actor.user_id) {
            // a participant follows the thread automatically; turning it off = muting
            bug.muted.push(actor.user_id);
        }
        Ok(())
    }

    /// The user has read the thread. Returns `true` if something changed (otherwise nothing is saved).
    pub fn mark_seen(&mut self, user: Uuid, id: u32) -> Result<bool, Rule> {
        let bug = self.get_mut(id)?;
        let last = bug.last_comment();
        Ok(bug.seen.insert(user, last) != Some(last))
    }

    /// Deleting a comment: the author or a developer. Events stay (the bug description is only
    /// emptied). Returns images to delete from storage.
    pub fn delete_comment(
        &mut self,
        actor: Actor,
        id: u32,
        comment_id: u32,
    ) -> Result<Vec<Uuid>, Rule> {
        let bug = self.get_mut(id)?;
        let comment = bug
            .comments
            .iter_mut()
            .find(|c| c.id == comment_id)
            .ok_or(Rule::NotFound)?;
        if comment.event.is_some_and(|e| e != Event::Created) {
            return Err(Rule::State);
        }
        if comment.user_id != actor.user_id && !actor.manager {
            return Err(Rule::Forbidden);
        }
        let images = std::mem::take(&mut comment.images);
        if comment.event.is_some() {
            comment.text.clear();
        } else {
            bug.comments.retain(|c| c.id != comment_id);
        }
        Ok(images)
    }

    /// A developer takes the bug (even from someone else).
    pub fn take(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        let bug = self.managed(actor, id)?;
        if bug.status().is_done() || bug.assignee == Some(actor.user_id) {
            return Err(Rule::State);
        }
        bug.assignee = Some(actor.user_id);
        bug.push(actor.user_id, String::new(), Some(Event::Taken), now);
        Ok(())
    }

    /// Release (nobody is handling the bug now).
    pub fn release(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        let bug = self.managed(actor, id)?;
        if bug.assignee.is_none() {
            return Err(Rule::State);
        }
        bug.assignee = None;
        bug.push(actor.user_id, String::new(), Some(Event::Released), now);
        Ok(())
    }

    /// Deletion: the author while nobody works on the bug, a developer any time. Returns images to
    /// delete from storage.
    pub fn delete(&mut self, actor: Actor, id: u32) -> Result<Vec<Uuid>, Rule> {
        let bug = self.get(id)?;
        if !actor.manager && !(bug.created_by == actor.user_id && bug.untouched()) {
            return Err(if bug.created_by == actor.user_id {
                Rule::State
            } else {
                Rule::Forbidden
            });
        }
        let images = bug.images();
        self.bugs.retain(|b| b.id != id);
        Ok(images)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn now() -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }

    pub fn user(n: u128, manager: bool) -> Actor {
        Actor {
            user_id: Uuid::from_u128(n),
            manager,
        }
    }

    pub fn fields(platforms: &[Platform]) -> Fields {
        Fields {
            title: "  Přehrávač   spadne po přetočení ".into(),
            kind: Kind::Bug,
            severity: Severity::High,
            platforms: platforms.to_vec(),
            found_in: Some(" 1.4.2 ".into()),
        }
    }

    use Platform::*;

    fn statuses(s: &Store, id: u32) -> Vec<(Platform, Status)> {
        s.get(id)
            .unwrap()
            .platforms
            .iter()
            .map(|p| (p.platform, p.status))
            .collect()
    }

    #[test]
    fn create_cleans_input() {
        let mut s = Store::default();
        let eva = user(1, false);
        let id = s
            .create(
                eva,
                &fields(&[Web, Android, Web]),
                Message::text(" popis "),
                now(),
            )
            .unwrap();
        let bug = s.get(id).unwrap();
        assert_eq!(bug.title, "Přehrávač spadne po přetočení");
        assert_eq!(bug.found_in.as_deref(), Some("1.4.2"));
        assert_eq!(
            statuses(&s, id),
            vec![(Web, Status::Open), (Android, Status::Open)]
        );
        assert_eq!(bug.comments[0].text, "popis");
        assert_eq!(bug.status(), Status::Open);
        assert_eq!(
            s.create(eva, &fields(&[]), Message::text(""), now()),
            Err(Rule::NoPlatform)
        );
        let empty = Fields {
            title: "   ".into(),
            ..fields(&[Web])
        };
        assert_eq!(
            s.create(eva, &empty, Message::text(""), now()),
            Err(Rule::EmptyTitle)
        );
        let long = Fields {
            found_in: Some("x".repeat(VERSION_MAX + 1)),
            ..fields(&[Web])
        };
        assert_eq!(
            s.create(eva, &long, Message::text(""), now()),
            Err(Rule::VersionTooLong)
        );
    }

    #[test]
    fn status_per_platform() {
        let mut s = Store::default();
        let (eva, dev) = (user(1, false), user(9, true));
        let id = s
            .create(
                eva,
                &fields(&[Web, Android, Tizen]),
                Message::text(""),
                now(),
            )
            .unwrap();
        assert_eq!(
            s.set_status(eva, id, Some(Web), Status::Fixed, None, "", now()),
            Err(Rule::Forbidden)
        );
        s.set_status(dev, id, Some(Web), Status::InProgress, None, "", now())
            .unwrap();
        assert_eq!(s.get(id).unwrap().status(), Status::InProgress);
        assert_eq!(
            s.get(id).unwrap().assignee,
            Some(dev.user_id),
            "auto-assigned"
        );
        s.set_status(dev, id, Some(Web), Status::Fixed, Some("1.5.0"), "", now())
            .unwrap();
        assert_eq!(
            s.get(id).unwrap().platforms[0].version.as_deref(),
            Some("1.5.0")
        );
        assert_eq!(s.get(id).unwrap().status(), Status::Open);
        assert_eq!(
            s.set_status(dev, id, Some(Ios), Status::Fixed, None, "", now()),
            Err(Rule::State),
            "not a platform of the bug"
        );
        assert_eq!(
            s.set_status(dev, id, Some(Tizen), Status::WontFix, None, " ", now()),
            Err(Rule::ReasonRequired)
        );
        s.set_status(
            dev,
            id,
            Some(Tizen),
            Status::WontFix,
            None,
            "starý engine",
            now(),
        )
        .unwrap();
        // the rest at once: only unfinished platforms
        assert_eq!(
            s.set_status(dev, id, None, Status::Fixed, Some("1.5.1"), "", now()),
            Ok(vec![Android])
        );
        assert_eq!(
            statuses(&s, id),
            vec![
                (Web, Status::Fixed),
                (Android, Status::Fixed),
                (Tizen, Status::WontFix)
            ]
        );
        assert_eq!(s.get(id).unwrap().status(), Status::Fixed);
        assert_eq!(
            s.set_status(dev, id, None, Status::Fixed, None, "", now()),
            Err(Rule::State),
            "nothing left"
        );
        // reopen one platform
        s.set_status(
            dev,
            id,
            Some(Android),
            Status::Open,
            Some("x"),
            "vrací se",
            now(),
        )
        .unwrap();
        let bug = s.get(id).unwrap();
        assert_eq!(bug.status(), Status::Open);
        assert_eq!(bug.platforms[1].version, None, "version only when fixed");
        let last = bug.comments.last().unwrap();
        assert_eq!(
            (last.event, last.platform, last.status, last.version.clone()),
            (Some(Event::Status), Some(Android), Some(Status::Open), None)
        );
    }

    #[test]
    fn kinds() {
        let mut s = Store::default();
        let eva = user(1, false);
        let feature = Fields {
            kind: Kind::Feature,
            ..fields(&[Web])
        };
        let id = s.create(eva, &feature, Message::default(), now()).unwrap();
        assert_eq!(s.get(id).unwrap().kind, Kind::Feature);
        let change = Fields {
            kind: Kind::Change,
            ..fields(&[Web])
        };
        s.edit(eva, id, &change, now()).unwrap();
        assert_eq!(s.get(id).unwrap().kind, Kind::Change);
        // older saved entries without a kind are bugs
        let mut json = serde_json::to_value(s.get(id).unwrap()).unwrap();
        json.as_object_mut().unwrap().remove("kind");
        assert_eq!(serde_json::from_value::<Bug>(json).unwrap().kind, Kind::Bug);
    }

    #[test]
    fn overall_status() {
        let mut s = Store::default();
        let dev = user(9, true);
        let id = s
            .create(dev, &fields(&[Web, Ios]), Message::text(""), now())
            .unwrap();
        s.set_status(dev, id, None, Status::WontFix, None, "není chyba", now())
            .unwrap();
        assert_eq!(s.get(id).unwrap().status(), Status::WontFix);
    }

    #[test]
    fn editing() {
        let mut s = Store::default();
        let (eva, jan, dev) = (user(1, false), user(2, false), user(9, true));
        let id = s
            .create(eva, &fields(&[Web, Android]), Message::text(""), now())
            .unwrap();
        assert_eq!(
            s.edit(jan, id, &fields(&[Web]), now()),
            Err(Rule::Forbidden)
        );
        // nothing is written without a change
        s.edit(eva, id, &fields(&[Android, Web]), now()).unwrap();
        assert_eq!(s.get(id).unwrap().comments.len(), 1);
        s.edit(eva, id, &fields(&[Android, Ios]), now()).unwrap();
        assert_eq!(
            statuses(&s, id),
            vec![(Android, Status::Open), (Ios, Status::Open)]
        );
        s.set_status(dev, id, Some(Android), Status::Fixed, None, "", now())
            .unwrap();
        assert_eq!(
            s.edit(eva, id, &fields(&[Android]), now()),
            Err(Rule::Forbidden),
            "someone works on it"
        );
        s.edit(dev, id, &fields(&[Android, Webos]), now()).unwrap();
        assert_eq!(
            statuses(&s, id),
            vec![(Android, Status::Fixed), (Webos, Status::Open)],
            "kept state of remaining platforms"
        );
        assert_eq!(
            s.get(id).unwrap().comments.last().unwrap().event,
            Some(Event::Edited)
        );
    }

    #[test]
    fn assigning() {
        let mut s = Store::default();
        let (eva, dev, dev2) = (user(1, false), user(9, true), user(8, true));
        let id = s
            .create(eva, &fields(&[Web]), Message::text(""), now())
            .unwrap();
        assert_eq!(s.take(eva, id, now()), Err(Rule::Forbidden));
        s.take(dev, id, now()).unwrap();
        assert_eq!(s.take(dev, id, now()), Err(Rule::State));
        s.take(dev2, id, now()).unwrap();
        s.release(dev2, id, now()).unwrap();
        assert_eq!(s.release(dev2, id, now()), Err(Rule::State));
        assert_eq!(s.get(id).unwrap().assignee, None);
    }

    #[test]
    fn comments_affected_and_deleting() {
        let mut s = Store::default();
        let (eva, jan, dev) = (user(1, false), user(2, false), user(9, true));
        let id = s
            .create(eva, &fields(&[Web]), Message::text("popis"), now())
            .unwrap();
        assert_eq!(
            s.comment(jan, id, Message::text("  "), now()),
            Err(Rule::EmptyComment)
        );
        s.comment(jan, id, Message::text("taky"), now()).unwrap();
        assert_eq!(s.delete_comment(eva, id, 2), Err(Rule::Forbidden));
        s.delete_comment(jan, id, 2).unwrap();
        s.delete_comment(dev, id, 1).unwrap();
        assert_eq!(s.get(id).unwrap().comments.len(), 1, "created event stays");
        assert_eq!(s.affect(eva, id, true), Err(Rule::State), "author");
        s.affect(jan, id, true).unwrap();
        s.affect(jan, id, true).unwrap();
        assert_eq!(s.get(id).unwrap().affected, vec![jan.user_id]);
        assert_eq!(s.delete(jan, id), Err(Rule::Forbidden));
        s.take(dev, id, now()).unwrap();
        assert_eq!(s.delete(eva, id), Err(Rule::State), "being worked on");
        s.delete(dev, id).unwrap();
        assert_eq!(s.delete(dev, id), Err(Rule::NotFound));
        // the id is not reused
        assert_eq!(
            s.create(eva, &fields(&[Web]), Message::text(""), now()),
            Ok(2)
        );
    }

    #[test]
    fn conversation() {
        let mut s = Store::default();
        let (eva, jan, dev) = (user(1, false), user(2, false), user(9, true));
        let id = s
            .create(eva, &fields(&[Web]), Message::text("popis"), now())
            .unwrap();
        assert_eq!(s.get(id).unwrap().unread(eva.user_id), 0, "own message");
        assert_eq!(s.get(id).unwrap().unread(jan.user_id), 1);
        // reply with a mention (does not mention oneself)
        let c = s
            .comment(
                jan,
                id,
                Message {
                    text: "@dev mrkni".into(),
                    reply_to: Some(1),
                    mentions: vec![dev.user_id, jan.user_id],
                    images: vec![],
                },
                now(),
            )
            .unwrap();
        let bug = s.get(id).unwrap();
        let comment = bug.comments.iter().find(|x| x.id == c).unwrap();
        assert_eq!(
            (comment.reply_to, comment.mentions.clone()),
            (Some(1), vec![dev.user_id])
        );
        assert_eq!(bug.unread(eva.user_id), 1);
        assert_eq!(bug.unread(jan.user_id), 0, "writing marks as read");
        assert_eq!(
            s.comment(
                jan,
                id,
                Message {
                    text: "x".into(),
                    reply_to: Some(99),
                    ..Message::default()
                },
                now()
            ),
            Err(Rule::NotFound)
        );
        assert_eq!(s.mark_seen(eva.user_id, id), Ok(true));
        assert_eq!(s.mark_seen(eva.user_id, id), Ok(false), "nothing new");
        assert_eq!(s.get(id).unwrap().unread(eva.user_id), 0);
        // edit: author only, new mentions are returned
        assert_eq!(
            s.edit_comment(eva, id, c, "x", vec![], now()),
            Err(Rule::Forbidden)
        );
        assert_eq!(
            s.edit_comment(
                jan,
                id,
                c,
                "@dev @eva",
                vec![dev.user_id, eva.user_id],
                now()
            ),
            Ok(vec![eva.user_id])
        );
        assert!(s.get(id).unwrap().comments[1].edited_at.is_some());
        assert_eq!(
            s.edit_comment(jan, id, c, " ", vec![], now()),
            Err(Rule::EmptyComment)
        );
        // the author may empty the description, events are not edited
        s.edit_comment(eva, id, 1, "", vec![], now()).unwrap();
        s.take(dev, id, now()).unwrap();
        let taken = s.get(id).unwrap().comments.last().unwrap().id;
        assert_eq!(
            s.edit_comment(dev, id, taken, "x", vec![], now()),
            Err(Rule::State)
        );
    }

    #[test]
    fn images() {
        let mut s = Store::default();
        let (eva, jan, dev) = (user(1, false), user(2, false), user(9, true));
        let img = |n: u128| Uuid::from_u128(100 + n);
        let with = |text: &str, images: Vec<Uuid>| Message {
            text: text.into(),
            images,
            ..Message::default()
        };
        let id = s
            .create(eva, &fields(&[Web]), with("", vec![img(1)]), now())
            .unwrap();
        // a message with only an image is fine, an empty one is not
        let c = s
            .comment(jan, id, with(" ", vec![img(2), img(3)]), now())
            .unwrap();
        assert_eq!(
            s.comment(jan, id, with("", vec![]), now()),
            Err(Rule::EmptyComment)
        );
        assert_eq!(
            s.comment(jan, id, with("x", (0..7).map(img).collect()), now()),
            Err(Rule::TooManyImages)
        );
        assert_eq!(
            s.edit_comment(jan, id, c, "", vec![], now()),
            Ok(vec![]),
            "text may stay empty with images"
        );
        assert_eq!(s.get(id).unwrap().images(), vec![img(1), img(2), img(3)]);
        assert_eq!(s.delete_comment(jan, id, c), Ok(vec![img(2), img(3)]));
        assert_eq!(s.delete(dev, id), Ok(vec![img(1)]));
    }

    #[test]
    fn watching() {
        let mut s = Store::default();
        let (eva, jan, kim) = (user(1, false), user(2, false), user(3, false));
        let id = s
            .create(eva, &fields(&[Web]), Message::text(""), now())
            .unwrap();
        assert!(!s.get(id).unwrap().following(kim.user_id));
        s.watch(kim, id, true).unwrap();
        assert!(s.get(id).unwrap().following(kim.user_id));
        s.watch(kim, id, false).unwrap();
        let bug = s.get(id).unwrap();
        assert!(!bug.following(kim.user_id));
        assert!(bug.muted.is_empty(), "non-participant is simply removed");
        // a participant (author) mutes and unmutes again
        s.watch(eva, id, false).unwrap();
        assert_eq!(s.get(id).unwrap().muted, vec![eva.user_id]);
        assert_eq!(s.get(id).unwrap().followers(), Vec::<Uuid>::new());
        s.watch(eva, id, true).unwrap();
        assert!(s.get(id).unwrap().following(eva.user_id));
        s.comment(jan, id, Message::text("ahoj"), now()).unwrap();
        assert_eq!(
            s.get(id).unwrap().followers(),
            vec![eva.user_id, jan.user_id]
        );
    }

    #[test]
    fn stored_json_round_trip() {
        let mut s = Store::default();
        let dev = user(9, true);
        let id = s
            .create(dev, &fields(&[AndroidTv]), Message::text("x"), now())
            .unwrap();
        s.set_status(dev, id, None, Status::Fixed, Some("2.0"), "", now())
            .unwrap();
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["bugs"][0]["platforms"][0]["platform"], "android_tv");
        assert_eq!(json["bugs"][0]["platforms"][0]["status"], "fixed");
        assert_eq!(json["bugs"][0]["severity"], "high");
        let back: Store = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
    }
}
