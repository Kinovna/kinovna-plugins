//! Problem reports and their rules (no I/O, so it can be tested).
//!
//! Status: `open` → `in_progress` (an operator took it on) → `resolved` / `dismissed`. An operator
//! can release it (`release`) or reopen a closed one (`reopen`). Every status change is
//! written to the comment thread as an event, so it is visible who did what and when.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Longest comment or problem description (characters).
pub const COMMENT_MAX: usize = 2000;

/// Kind of the reported library item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Movie,
    Series,
    Season,
    Episode,
}

/// What the problem concerns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    /// Picture (blocky, wrong resolution, aspect ratio…).
    Video,
    /// Audio (missing, out of sync, wrong language…).
    Audio,
    Subtitles,
    /// Cannot be played (error, will not start, crashes).
    Playback,
    /// Stream stutters, drops out or has poor quality (network, transcoding).
    Stream,
    /// Wrong title, description, images, episode numbering.
    Metadata,
    #[default]
    Other,
}

impl Category {
    pub const ALL: [Self; 7] = [
        Self::Video,
        Self::Audio,
        Self::Subtitles,
        Self::Playback,
        Self::Stream,
        Self::Metadata,
        Self::Other,
    ];

    pub fn code(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Subtitles => "subtitles",
            Self::Playback => "playback",
            Self::Stream => "stream",
            Self::Metadata => "metadata",
            Self::Other => "other",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    InProgress,
    Resolved,
    Dismissed,
}

impl Status {
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Resolved | Self::Dismissed)
    }
}

/// Change in the thread (a comment without an event is plain text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Created,
    Taken,
    Released,
    Resolved,
    Dismissed,
    Reopened,
    /// A file was added to the item (a new version may fix the problem), without an author.
    FileAdded,
    /// The item disappeared from the library and the report closed itself (without an author).
    Removed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    /// Author; `None` = a change by the plugin (library event).
    pub user_id: Option<Uuid>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub event: Option<Event>,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// Reported library item (data from the time of reporting, so it can be shown even after deletion).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Target {
    pub item_id: Uuid,
    pub kind: Kind,
    pub title: String,
    #[serde(default)]
    pub year: Option<u16>,
    /// For a season and an episode, the series.
    #[serde(default)]
    pub series_id: Option<Uuid>,
    #[serde(default)]
    pub series_title: Option<String>,
    #[serde(default)]
    pub season: Option<u16>,
    #[serde(default)]
    pub episode: Option<u16>,
}

impl Target {
    /// Name for notifications: for an episode `Series S01E02 – Title`, for a season `Series – Season 1`.
    pub fn display(&self) -> String {
        let series = self.series_title.as_deref().filter(|s| !s.is_empty());
        match (self.kind, series) {
            (Kind::Episode, Some(series)) => {
                let code = match (self.season, self.episode) {
                    (Some(s), Some(e)) => format!(" S{s:02}E{e:02}"),
                    _ => String::new(),
                };
                if self.title.is_empty() {
                    format!("{series}{code}")
                } else {
                    format!("{series}{code} – {}", self.title)
                }
            }
            (Kind::Season, Some(series)) => format!("{series} – {}", self.title),
            _ => self.title.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub id: u32,
    #[serde(flatten)]
    pub target: Target,
    pub category: Category,
    pub status: Status,
    pub created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Operator handling the report.
    #[serde(default)]
    pub assignee: Option<Uuid>,
    /// Who confirmed the problem ("me too"), without the author.
    #[serde(default)]
    pub affected: Vec<Uuid>,
    #[serde(default)]
    pub comments: Vec<Comment>,
    /// What the reporters last played (version, position) – one record per user.
    #[serde(default)]
    pub streams: Vec<Stream>,
}

/// Playback of the reporter before reporting: the file (version) and where they stopped.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Stream {
    pub user_id: Uuid,
    pub file_id: Uuid,
    /// Version label (`4K HDR`, `1080p`…).
    #[serde(default)]
    pub label: Option<String>,
    /// File name without the path.
    #[serde(default)]
    pub file_name: Option<String>,
    #[serde(default)]
    pub position_ms: Option<u64>,
    #[serde(with = "time::serde::rfc3339")]
    pub played_at: OffsetDateTime,
}

impl Report {
    fn push(
        &mut self,
        user_id: Option<Uuid>,
        text: String,
        event: Option<Event>,
        now: OffsetDateTime,
    ) {
        let id = self.comments.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        self.comments.push(Comment {
            id,
            user_id,
            text,
            event,
            at: now,
        });
        self.updated_at = now;
    }

    /// Who has the problem: the author and whoever confirmed it.
    pub fn reporters(&self) -> Vec<Uuid> {
        let mut users = vec![self.created_by];
        users.extend(&self.affected);
        users
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub next_id: u32,
    #[serde(default)]
    pub reports: Vec<Report>,
}

/// Rule error; the UI translates the code (`err_<code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    NotFound,
    Forbidden,
    /// A transition that makes no sense in the current status (already taken, already closed…).
    State,
    EmptyComment,
    CommentTooLong,
    /// Dismissal without a reason.
    ReasonRequired,
}

impl Rule {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotFound => "not_found",
            Self::Forbidden => "forbidden",
            Self::State => "state",
            Self::EmptyComment => "empty_comment",
            Self::CommentTooLong => "comment_too_long",
            Self::ReasonRequired => "reason_required",
        }
    }
}

/// Who performs the action: the user and whether they may handle reports (operator).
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

/// Result of reporting: a new report, or confirmation of an existing open one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    New(u32),
    Joined(u32),
}

impl Store {
    pub fn get(&self, id: u32) -> Result<&Report, Rule> {
        self.reports
            .iter()
            .find(|r| r.id == id)
            .ok_or(Rule::NotFound)
    }

    fn get_mut(&mut self, id: u32) -> Result<&mut Report, Rule> {
        self.reports
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(Rule::NotFound)
    }

    /// Report for an operator (others may not do operator actions).
    fn managed(&mut self, actor: Actor, id: u32) -> Result<&mut Report, Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        self.get_mut(id)
    }

    /// Unresolved report of the same problem (item and kind).
    pub fn active(&self, item_id: Uuid, category: Category) -> Option<&Report> {
        self.reports.iter().find(|r| {
            r.target.item_id == item_id && r.category == category && !r.status.is_closed()
        })
    }

    /// New report. A user only confirms the same problem that someone already reported (and the description
    /// is added as a comment), so a single thread is created.
    pub fn create(
        &mut self,
        actor: Actor,
        target: Target,
        category: Category,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<Created, Rule> {
        let text = clean(text)?;
        if let Some(id) = self.active(target.item_id, category).map(|r| r.id) {
            let report = self.get_mut(id)?;
            if !report.reporters().contains(&actor.user_id) {
                report.affected.push(actor.user_id);
            }
            if !text.is_empty() {
                report.push(Some(actor.user_id), text, None, now);
            }
            return Ok(Created::Joined(id));
        }
        self.next_id = self
            .next_id
            .max(self.reports.iter().map(|r| r.id).max().unwrap_or(0))
            + 1;
        let mut report = Report {
            id: self.next_id,
            target,
            category,
            status: Status::Open,
            created_by: actor.user_id,
            created_at: now,
            updated_at: now,
            assignee: None,
            affected: Vec::new(),
            comments: Vec::new(),
            streams: Vec::new(),
        };
        report.push(Some(actor.user_id), text, Some(Event::Created), now);
        self.reports.push(report);
        Ok(Created::New(self.next_id))
    }

    /// Attaches the user's playback (replaces their earlier record).
    pub fn attach_stream(&mut self, id: u32, stream: Stream) -> Result<(), Rule> {
        let report = self.get_mut(id)?;
        report.streams.retain(|s| s.user_id != stream.user_id);
        report.streams.push(stream);
        Ok(())
    }

    /// Toggle "me too" (not for the author, who reported the problem themselves).
    pub fn affect(&mut self, actor: Actor, id: u32, on: bool) -> Result<(), Rule> {
        let report = self.get_mut(id)?;
        if report.created_by == actor.user_id || report.status.is_closed() {
            return Err(Rule::State);
        }
        report.affected.retain(|v| *v != actor.user_id);
        if on {
            report.affected.push(actor.user_id);
        }
        Ok(())
    }

    pub fn comment(
        &mut self,
        actor: Actor,
        id: u32,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<(), Rule> {
        let text = clean(text)?;
        if text.is_empty() {
            return Err(Rule::EmptyComment);
        }
        self.get_mut(id)?.push(Some(actor.user_id), text, None, now);
        Ok(())
    }

    /// Deleting a comment: the author or an operator. Status events stay (the description at reporting
    /// is only emptied).
    pub fn delete_comment(&mut self, actor: Actor, id: u32, comment_id: u32) -> Result<(), Rule> {
        let report = self.get_mut(id)?;
        let comment = report
            .comments
            .iter_mut()
            .find(|c| c.id == comment_id)
            .ok_or(Rule::NotFound)?;
        if comment.event.is_some_and(|e| e != Event::Created) {
            return Err(Rule::State);
        }
        if comment.user_id != Some(actor.user_id) && !actor.manager {
            return Err(Rule::Forbidden);
        }
        if comment.event.is_some() {
            comment.text.clear();
        } else {
            report.comments.retain(|c| c.id != comment_id);
        }
        Ok(())
    }

    /// An operator takes the report on (even from another operator).
    pub fn take(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        let report = self.managed(actor, id)?;
        if report.status.is_closed() || report.assignee == Some(actor.user_id) {
            return Err(Rule::State);
        }
        report.status = Status::InProgress;
        report.assignee = Some(actor.user_id);
        report.push(Some(actor.user_id), String::new(), Some(Event::Taken), now);
        Ok(())
    }

    /// Return to open (the operator will not solve it).
    pub fn release(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        let report = self.managed(actor, id)?;
        if report.status != Status::InProgress {
            return Err(Rule::State);
        }
        report.status = Status::Open;
        report.assignee = None;
        report.push(
            Some(actor.user_id),
            String::new(),
            Some(Event::Released),
            now,
        );
        Ok(())
    }

    /// Closing: resolved, or dismissed (with a reason).
    pub fn close(
        &mut self,
        actor: Actor,
        id: u32,
        resolved: bool,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<(), Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        let text = clean(text)?;
        if !resolved && text.is_empty() {
            return Err(Rule::ReasonRequired);
        }
        let report = self.get_mut(id)?;
        if report.status.is_closed() {
            return Err(Rule::State);
        }
        let (status, event) = if resolved {
            (Status::Resolved, Event::Resolved)
        } else {
            (Status::Dismissed, Event::Dismissed)
        };
        report.status = status;
        report.assignee.get_or_insert(actor.user_id);
        report.push(Some(actor.user_id), text, Some(event), now);
        Ok(())
    }

    pub fn reopen(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        let report = self.managed(actor, id)?;
        if !report.status.is_closed() {
            return Err(Rule::State);
        }
        report.status = Status::Open;
        report.assignee = None;
        report.push(
            Some(actor.user_id),
            String::new(),
            Some(Event::Reopened),
            now,
        );
        Ok(())
    }

    /// Unresolved reports of the item.
    fn active_ids(&self, item_id: Uuid) -> Vec<u32> {
        self.reports
            .iter()
            .filter(|r| r.target.item_id == item_id && !r.status.is_closed())
            .map(|r| r.id)
            .collect()
    }

    /// A file was added to the item: an event is written into unresolved reports (the status does not change,
    /// the operator confirms the fix). Returns the affected reports.
    pub fn file_added(&mut self, item_id: Uuid, now: OffsetDateTime) -> Vec<u32> {
        let ids = self.active_ids(item_id);
        for report in self.reports.iter_mut().filter(|r| ids.contains(&r.id)) {
            report.push(None, String::new(), Some(Event::FileAdded), now);
        }
        ids
    }

    /// The item disappeared from the library: unresolved reports are closed as resolved.
    pub fn removed(&mut self, item_id: Uuid, now: OffsetDateTime) -> Vec<u32> {
        let ids = self.active_ids(item_id);
        for report in self.reports.iter_mut().filter(|r| ids.contains(&r.id)) {
            report.status = Status::Resolved;
            report.push(None, String::new(), Some(Event::Removed), now);
        }
        ids
    }

    /// Items with an unresolved report (a quick decision whether a library event interests anyone).
    pub fn watched(&self) -> HashSet<Uuid> {
        self.reports
            .iter()
            .filter(|r| !r.status.is_closed())
            .map(|r| r.target.item_id)
            .collect()
    }

    /// Deletion: the author only while nobody is handling it, an operator any time.
    pub fn delete(&mut self, actor: Actor, id: u32) -> Result<(), Rule> {
        let report = self.get(id)?;
        let own_open = report.created_by == actor.user_id && report.status == Status::Open;
        if !actor.manager && !own_open {
            return Err(if report.created_by == actor.user_id {
                Rule::State
            } else {
                Rule::Forbidden
            });
        }
        self.reports.retain(|r| r.id != id);
        Ok(())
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

    pub fn episode(item: u128) -> Target {
        Target {
            item_id: Uuid::from_u128(item),
            kind: Kind::Episode,
            title: "Pilot".into(),
            year: None,
            series_id: Some(Uuid::from_u128(1000)),
            series_title: Some("Expanze".into()),
            season: Some(1),
            episode: Some(2),
        }
    }

    #[test]
    fn same_problem_joins_the_open_report() {
        let mut s = Store::default();
        let (eva, jan) = (user(1, false), user(2, false));
        assert_eq!(
            s.create(eva, episode(1), Category::Audio, "  nesedí zvuk  ", now()),
            Ok(Created::New(1))
        );
        assert_eq!(
            s.create(jan, episode(1), Category::Audio, "taky", now()),
            Ok(Created::Joined(1))
        );
        assert_eq!(
            s.create(eva, episode(1), Category::Audio, "", now()),
            Ok(Created::Joined(1))
        );
        let r = s.get(1).unwrap();
        assert_eq!(r.affected, vec![jan.user_id], "author is not listed again");
        assert_eq!(r.comments.len(), 2);
        assert_eq!(r.comments[0].text, "nesedí zvuk");
        assert_eq!(r.comments[0].event, Some(Event::Created));
        // a different kind of problem on the same item is a new report
        assert_eq!(
            s.create(jan, episode(1), Category::Subtitles, "", now()),
            Ok(Created::New(2))
        );
    }

    #[test]
    fn closed_report_can_be_reported_again() {
        let mut s = Store::default();
        let (eva, op) = (user(1, false), user(9, true));
        s.create(eva, episode(1), Category::Video, "", now())
            .unwrap();
        s.close(op, 1, true, "", now()).unwrap();
        assert_eq!(
            s.create(eva, episode(1), Category::Video, "", now()),
            Ok(Created::New(2))
        );
        // the id is not reused after deleting the last one
        s.delete(op, 2).unwrap();
        assert_eq!(
            s.create(eva, episode(2), Category::Video, "", now()),
            Ok(Created::New(3))
        );
    }

    #[test]
    fn operator_workflow() {
        let mut s = Store::default();
        let (eva, op, op2) = (user(1, false), user(9, true), user(8, true));
        s.create(eva, episode(1), Category::Playback, "", now())
            .unwrap();
        assert_eq!(s.take(eva, 1, now()), Err(Rule::Forbidden));
        s.take(op, 1, now()).unwrap();
        assert_eq!(s.take(op, 1, now()), Err(Rule::State), "already mine");
        s.take(op2, 1, now()).unwrap();
        assert_eq!(s.get(1).unwrap().assignee, Some(op2.user_id));
        s.release(op2, 1, now()).unwrap();
        assert_eq!(s.get(1).unwrap().status, Status::Open);
        assert_eq!(s.release(op2, 1, now()), Err(Rule::State));
        assert_eq!(
            s.close(op, 1, false, "  ", now()),
            Err(Rule::ReasonRequired)
        );
        s.close(op, 1, false, "soubor je v pořádku", now()).unwrap();
        let r = s.get(1).unwrap();
        assert_eq!(
            (r.status, r.assignee),
            (Status::Dismissed, Some(op.user_id))
        );
        assert_eq!(s.close(op, 1, true, "", now()), Err(Rule::State));
        assert_eq!(
            s.affect(user(3, false), 1, true),
            Err(Rule::State),
            "closed"
        );
        assert_eq!(s.reopen(eva, 1, now()), Err(Rule::Forbidden));
        s.reopen(op, 1, now()).unwrap();
        let events: Vec<_> = s
            .get(1)
            .unwrap()
            .comments
            .iter()
            .filter_map(|c| c.event)
            .collect();
        assert_eq!(
            events,
            vec![
                Event::Created,
                Event::Taken,
                Event::Taken,
                Event::Released,
                Event::Dismissed,
                Event::Reopened
            ]
        );
    }

    #[test]
    fn comments_and_deleting() {
        let mut s = Store::default();
        let (eva, jan, op) = (user(1, false), user(2, false), user(9, true));
        s.create(eva, episode(1), Category::Other, "popis", now())
            .unwrap();
        assert_eq!(s.comment(jan, 1, "   ", now()), Err(Rule::EmptyComment));
        let long = "x".repeat(COMMENT_MAX + 1);
        assert_eq!(s.comment(jan, 1, &long, now()), Err(Rule::CommentTooLong));
        s.comment(jan, 1, "taky", now()).unwrap();
        assert_eq!(s.delete_comment(eva, 1, 2), Err(Rule::Forbidden));
        s.delete_comment(jan, 1, 2).unwrap();
        s.delete_comment(op, 1, 1).unwrap();
        let r = s.get(1).unwrap();
        assert_eq!(
            (
                r.comments.len(),
                r.comments[0].event,
                r.comments[0].text.as_str()
            ),
            (1, Some(Event::Created), "")
        );
        s.take(op, 1, now()).unwrap();
        assert_eq!(s.delete_comment(op, 1, 2), Err(Rule::State), "events stay");
    }

    #[test]
    fn deleting_reports() {
        let mut s = Store::default();
        let (eva, jan, op) = (user(1, false), user(2, false), user(9, true));
        s.create(eva, episode(1), Category::Video, "", now())
            .unwrap();
        s.create(eva, episode(2), Category::Video, "", now())
            .unwrap();
        assert_eq!(s.delete(jan, 1), Err(Rule::Forbidden));
        s.delete(eva, 1).unwrap();
        s.take(op, 2, now()).unwrap();
        assert_eq!(s.delete(eva, 2), Err(Rule::State), "already being handled");
        s.delete(op, 2).unwrap();
        assert!(s.reports.is_empty());
        assert_eq!(s.delete(op, 2), Err(Rule::NotFound));
    }

    #[test]
    fn streams_one_per_user() {
        let mut s = Store::default();
        let (eva, jan) = (user(1, false), user(2, false));
        s.create(eva, episode(1), Category::Stream, "", now())
            .unwrap();
        let stream = |u: Actor, file: u128| Stream {
            user_id: u.user_id,
            file_id: Uuid::from_u128(file),
            label: Some("4K".into()),
            file_name: Some("a.mkv".into()),
            position_ms: Some(1000),
            played_at: now(),
        };
        s.attach_stream(1, stream(eva, 7)).unwrap();
        s.attach_stream(1, stream(jan, 7)).unwrap();
        s.attach_stream(1, stream(eva, 8)).unwrap();
        let files: Vec<_> = s
            .get(1)
            .unwrap()
            .streams
            .iter()
            .map(|s| s.file_id)
            .collect();
        assert_eq!(files, vec![Uuid::from_u128(7), Uuid::from_u128(8)]);
        assert_eq!(s.attach_stream(9, stream(eva, 7)), Err(Rule::NotFound));
    }

    #[test]
    fn affected_users() {
        let mut s = Store::default();
        let (eva, jan) = (user(1, false), user(2, false));
        s.create(eva, episode(1), Category::Audio, "", now())
            .unwrap();
        assert_eq!(s.affect(eva, 1, true), Err(Rule::State), "author");
        s.affect(jan, 1, true).unwrap();
        s.affect(jan, 1, true).unwrap();
        assert_eq!(s.get(1).unwrap().affected, vec![jan.user_id]);
        s.affect(jan, 1, false).unwrap();
        assert!(s.get(1).unwrap().affected.is_empty());
    }

    #[test]
    fn library_events() {
        let mut s = Store::default();
        let (eva, op) = (user(1, false), user(9, true));
        s.create(eva, episode(1), Category::Audio, "", now())
            .unwrap();
        s.create(eva, episode(1), Category::Video, "", now())
            .unwrap();
        s.create(eva, episode(2), Category::Video, "", now())
            .unwrap();
        s.close(op, 2, true, "", now()).unwrap();
        assert_eq!(
            s.watched(),
            [Uuid::from_u128(1), Uuid::from_u128(2)]
                .into_iter()
                .collect()
        );
        // new file: only an event for unresolved ones, the status stays
        assert_eq!(s.file_added(Uuid::from_u128(1), now()), vec![1]);
        let r = s.get(1).unwrap();
        assert_eq!(
            (r.status, r.comments.last().unwrap().event),
            (Status::Open, Some(Event::FileAdded))
        );
        assert_eq!(s.removed(Uuid::from_u128(2), now()), vec![3]);
        let r = s.get(3).unwrap();
        let last = r.comments.last().unwrap();
        assert_eq!(
            (r.status, last.user_id, last.event),
            (Status::Resolved, None, Some(Event::Removed))
        );
        assert_eq!(s.removed(Uuid::from_u128(2), now()), Vec::<u32>::new());
        assert_eq!(s.watched(), [Uuid::from_u128(1)].into_iter().collect());
    }

    #[test]
    fn display_names() {
        assert_eq!(episode(1).display(), "Expanze S01E02 – Pilot");
        let season = Target {
            kind: Kind::Season,
            title: "Řada 1".into(),
            episode: None,
            ..episode(1)
        };
        assert_eq!(season.display(), "Expanze – Řada 1");
        let movie = Target {
            kind: Kind::Movie,
            title: "Duna".into(),
            series_id: None,
            series_title: None,
            season: None,
            episode: None,
            ..episode(1)
        };
        assert_eq!(movie.display(), "Duna");
    }

    #[test]
    fn stored_json_round_trip() {
        let mut s = Store::default();
        s.create(user(1, false), episode(1), Category::Subtitles, "x", now())
            .unwrap();
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["reports"][0]["kind"], "episode");
        assert_eq!(json["reports"][0]["category"], "subtitles");
        assert_eq!(json["reports"][0]["status"], "open");
        let back: Store = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
    }
}
