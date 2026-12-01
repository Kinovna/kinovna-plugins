//! Requests and their rules (no I/O, so it can be tested).
//!
//! Status: `open` → `in_progress` (an operator took it on) → `done` / `rejected`. An operator
//! can release it (`release`) or reopen a closed one (`reopen`). Every status change is written
//! to the comment thread as an event, so it is visible who did what and when.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Longest comment (characters).
pub const COMMENT_MAX: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Movie,
    Series,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Open,
    InProgress,
    Done,
    Rejected,
}

impl Status {
    pub fn is_closed(self) -> bool {
        matches!(self, Self::Done | Self::Rejected)
    }
}

/// Status change in the thread (a comment without an event is plain text).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Created,
    Taken,
    Released,
    Done,
    Rejected,
    Reopened,
    /// The title was added to the library and the request closed itself (without an author).
    Available,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub id: u32,
    /// Author; `None` = a change by the plugin (the title was added to the library).
    pub user_id: Option<Uuid>,
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub event: Option<Event>,
    #[serde(with = "time::serde::rfc3339")]
    pub at: OffsetDateTime,
}

/// Title from TMDB that is being requested.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Title {
    pub kind: Kind,
    pub tmdb_id: u64,
    pub title: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub year: Option<u16>,
    /// Poster path on TMDB (`/abc.jpg`).
    #[serde(default)]
    pub poster: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    pub id: u32,
    #[serde(flatten)]
    pub title: Title,
    pub status: Status,
    pub created_by: Uuid,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Operator processing the request.
    #[serde(default)]
    pub assignee: Option<Uuid>,
    /// Who joined the request ("me too"), without the author.
    #[serde(default)]
    pub voters: Vec<Uuid>,
    #[serde(default)]
    pub comments: Vec<Comment>,
}

impl Request {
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
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub next_id: u32,
    #[serde(default)]
    pub requests: Vec<Request>,
}

/// Rule error; the UI translates the code (`errors.<code>`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    NotFound,
    Forbidden,
    /// A transition that makes no sense in the current status (already taken, already closed…).
    State,
    EmptyComment,
    CommentTooLong,
    /// Rejection without a reason.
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

/// Who performs the action: the user and whether they may process requests (operator).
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

/// Result of creating: a new request, or joining an existing open one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Created {
    New(u32),
    Joined(u32),
}

impl Store {
    pub fn get(&self, id: u32) -> Result<&Request, Rule> {
        self.requests
            .iter()
            .find(|r| r.id == id)
            .ok_or(Rule::NotFound)
    }

    fn get_mut(&mut self, id: u32) -> Result<&mut Request, Rule> {
        self.requests
            .iter_mut()
            .find(|r| r.id == id)
            .ok_or(Rule::NotFound)
    }

    /// Unprocessed request for the same title.
    pub fn active(&self, kind: Kind, tmdb_id: u64) -> Option<&Request> {
        self.requests
            .iter()
            .find(|r| r.title.kind == kind && r.title.tmdb_id == tmdb_id && !r.status.is_closed())
    }

    /// New request. A user only joins a title that someone already requests (and the note
    /// is added as a comment), so a single thread is created.
    pub fn create(
        &mut self,
        actor: Actor,
        title: Title,
        note: &str,
        now: OffsetDateTime,
    ) -> Result<Created, Rule> {
        let note = clean(note)?;
        if let Some(id) = self.active(title.kind, title.tmdb_id).map(|r| r.id) {
            let request = self.get_mut(id)?;
            if request.created_by != actor.user_id && !request.voters.contains(&actor.user_id) {
                request.voters.push(actor.user_id);
            }
            if !note.is_empty() {
                request.push(Some(actor.user_id), note, None, now);
            }
            return Ok(Created::Joined(id));
        }
        self.next_id = self
            .next_id
            .max(self.requests.iter().map(|r| r.id).max().unwrap_or(0))
            + 1;
        let mut request = Request {
            id: self.next_id,
            title,
            status: Status::Open,
            created_by: actor.user_id,
            created_at: now,
            updated_at: now,
            assignee: None,
            voters: Vec::new(),
            comments: Vec::new(),
        };
        request.push(Some(actor.user_id), note, Some(Event::Created), now);
        self.requests.push(request);
        Ok(Created::New(self.next_id))
    }

    /// Toggle "me too" (not for the author, who already requests the title themselves).
    pub fn vote(&mut self, actor: Actor, id: u32, on: bool) -> Result<(), Rule> {
        let request = self.get_mut(id)?;
        if request.created_by == actor.user_id || request.status.is_closed() {
            return Err(Rule::State);
        }
        request.voters.retain(|v| *v != actor.user_id);
        if on {
            request.voters.push(actor.user_id);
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

    /// Deleting a comment: the author or an operator. Status events stay.
    pub fn delete_comment(&mut self, actor: Actor, id: u32, comment_id: u32) -> Result<(), Rule> {
        let request = self.get_mut(id)?;
        let comment = request
            .comments
            .iter()
            .find(|c| c.id == comment_id)
            .ok_or(Rule::NotFound)?;
        if comment.event.is_some() {
            // the note at creation is only emptied, the event stays
            if comment.event != Some(Event::Created) {
                return Err(Rule::State);
            }
        }
        if comment.user_id != Some(actor.user_id) && !actor.manager {
            return Err(Rule::Forbidden);
        }
        match comment.event {
            Some(_) => {
                if let Some(c) = request.comments.iter_mut().find(|c| c.id == comment_id) {
                    c.text.clear();
                }
            }
            None => request.comments.retain(|c| c.id != comment_id),
        }
        Ok(())
    }

    /// An operator takes the request on (even from another operator).
    pub fn take(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        let request = self.get_mut(id)?;
        if request.status.is_closed() || request.assignee == Some(actor.user_id) {
            return Err(Rule::State);
        }
        request.status = Status::InProgress;
        request.assignee = Some(actor.user_id);
        request.push(Some(actor.user_id), String::new(), Some(Event::Taken), now);
        Ok(())
    }

    /// Return to open (the operator will not process it).
    pub fn release(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        let request = self.get_mut(id)?;
        if request.status != Status::InProgress {
            return Err(Rule::State);
        }
        request.status = Status::Open;
        request.assignee = None;
        request.push(
            Some(actor.user_id),
            String::new(),
            Some(Event::Released),
            now,
        );
        Ok(())
    }

    /// Closing: done, or rejected (with a reason).
    pub fn close(
        &mut self,
        actor: Actor,
        id: u32,
        done: bool,
        text: &str,
        now: OffsetDateTime,
    ) -> Result<(), Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        let text = clean(text)?;
        if !done && text.is_empty() {
            return Err(Rule::ReasonRequired);
        }
        let request = self.get_mut(id)?;
        if request.status.is_closed() {
            return Err(Rule::State);
        }
        request.status = if done { Status::Done } else { Status::Rejected };
        if request.assignee.is_none() {
            request.assignee = Some(actor.user_id);
        }
        let event = if done { Event::Done } else { Event::Rejected };
        request.push(Some(actor.user_id), text, Some(event), now);
        Ok(())
    }

    pub fn reopen(&mut self, actor: Actor, id: u32, now: OffsetDateTime) -> Result<(), Rule> {
        if !actor.manager {
            return Err(Rule::Forbidden);
        }
        let request = self.get_mut(id)?;
        if !request.status.is_closed() {
            return Err(Rule::State);
        }
        request.status = Status::Open;
        request.assignee = None;
        request.push(
            Some(actor.user_id),
            String::new(),
            Some(Event::Reopened),
            now,
        );
        Ok(())
    }

    /// The title was added to the library: the unprocessed request for it is closed as done.
    pub fn fulfil(&mut self, kind: Kind, tmdb_id: u64, now: OffsetDateTime) -> Option<u32> {
        let id = self.active(kind, tmdb_id)?.id;
        let request = self.get_mut(id).ok()?;
        request.status = Status::Done;
        request.push(None, String::new(), Some(Event::Available), now);
        Some(id)
    }

    /// Unprocessed titles (for a quick decision whether a library event interests anyone).
    pub fn wanted(&self) -> std::collections::HashSet<(Kind, u64)> {
        self.requests
            .iter()
            .filter(|r| !r.status.is_closed())
            .map(|r| (r.title.kind, r.title.tmdb_id))
            .collect()
    }

    /// Deletion: the author only while nobody is processing it, an operator any time.
    pub fn delete(&mut self, actor: Actor, id: u32) -> Result<(), Rule> {
        let request = self.get(id)?;
        let own_open = request.created_by == actor.user_id && request.status == Status::Open;
        if !actor.manager && !own_open {
            return Err(if request.created_by == actor.user_id {
                Rule::State
            } else {
                Rule::Forbidden
            });
        }
        self.requests.retain(|r| r.id != id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH
    }

    fn user(n: u128, manager: bool) -> Actor {
        Actor {
            user_id: Uuid::from_u128(n),
            manager,
        }
    }

    fn movie(tmdb_id: u64) -> Title {
        Title {
            kind: Kind::Movie,
            tmdb_id,
            title: "Dune".into(),
            original_title: None,
            year: Some(2021),
            poster: None,
            overview: None,
        }
    }

    #[test]
    fn same_title_joins_the_open_request() {
        let mut s = Store::default();
        let (eva, jan) = (user(1, false), user(2, false));
        assert_eq!(
            s.create(eva, movie(1), "  v 4K  ", now()),
            Ok(Created::New(1))
        );
        assert_eq!(
            s.create(jan, movie(1), "taky", now()),
            Ok(Created::Joined(1))
        );
        assert_eq!(s.create(eva, movie(1), "", now()), Ok(Created::Joined(1)));
        let r = s.get(1).unwrap();
        assert_eq!(r.voters, vec![jan.user_id], "author is not a voter");
        assert_eq!(r.comments.len(), 2);
        assert_eq!(r.comments[0].text, "v 4K");
        assert_eq!(r.comments[0].event, Some(Event::Created));
        // a series with the same TMDB ID is a different title
        let series = Title {
            kind: Kind::Series,
            ..movie(1)
        };
        assert_eq!(s.create(jan, series, "", now()), Ok(Created::New(2)));
    }

    #[test]
    fn closed_request_can_be_requested_again() {
        let mut s = Store::default();
        let (eva, op) = (user(1, false), user(9, true));
        s.create(eva, movie(1), "", now()).unwrap();
        s.close(op, 1, false, "není k sehnání", now()).unwrap();
        assert_eq!(s.create(eva, movie(1), "", now()), Ok(Created::New(2)));
        // the id is not reused after deleting the last one
        s.delete(op, 2).unwrap();
        assert_eq!(s.create(eva, movie(2), "", now()), Ok(Created::New(3)));
    }

    #[test]
    fn operator_workflow() {
        let mut s = Store::default();
        let (eva, op, op2) = (user(1, false), user(9, true), user(8, true));
        s.create(eva, movie(1), "", now()).unwrap();
        assert_eq!(s.take(eva, 1, now()), Err(Rule::Forbidden));
        s.take(op, 1, now()).unwrap();
        assert_eq!(s.take(op, 1, now()), Err(Rule::State), "already mine");
        let r = s.get(1).unwrap();
        assert_eq!(
            (r.status, r.assignee),
            (Status::InProgress, Some(op.user_id))
        );
        // the second operator takes over
        s.take(op2, 1, now()).unwrap();
        assert_eq!(s.get(1).unwrap().assignee, Some(op2.user_id));
        s.release(op2, 1, now()).unwrap();
        assert_eq!(s.get(1).unwrap().status, Status::Open);
        assert_eq!(s.release(op2, 1, now()), Err(Rule::State));
        assert_eq!(
            s.close(op, 1, false, "  ", now()),
            Err(Rule::ReasonRequired)
        );
        s.close(op, 1, true, "", now()).unwrap();
        let r = s.get(1).unwrap();
        assert_eq!((r.status, r.assignee), (Status::Done, Some(op.user_id)));
        assert_eq!(s.close(op, 1, true, "", now()), Err(Rule::State));
        assert_eq!(s.vote(user(3, false), 1, true), Err(Rule::State), "closed");
        s.reopen(op, 1, now()).unwrap();
        assert_eq!(s.get(1).unwrap().status, Status::Open);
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
                Event::Done,
                Event::Reopened
            ]
        );
    }

    #[test]
    fn comments_and_deleting() {
        let mut s = Store::default();
        let (eva, jan, op) = (user(1, false), user(2, false), user(9, true));
        s.create(eva, movie(1), "poznámka", now()).unwrap();
        assert_eq!(s.comment(jan, 1, "   ", now()), Err(Rule::EmptyComment));
        let long = "x".repeat(COMMENT_MAX + 1);
        assert_eq!(s.comment(jan, 1, &long, now()), Err(Rule::CommentTooLong));
        s.comment(jan, 1, "taky chci", now()).unwrap();
        assert_eq!(s.delete_comment(eva, 1, 2), Err(Rule::Forbidden));
        s.delete_comment(jan, 1, 2).unwrap();
        // note at creation: text gone, the event stays
        s.delete_comment(op, 1, 1).unwrap();
        let r = s.get(1).unwrap();
        assert_eq!(r.comments.len(), 1);
        assert_eq!(
            (r.comments[0].event, r.comments[0].text.as_str()),
            (Some(Event::Created), "")
        );
        s.take(op, 1, now()).unwrap();
        assert_eq!(
            s.delete_comment(op, 1, 2),
            Err(Rule::State),
            "status events stay"
        );
        // new comments do not take over the id of the deleted one
        s.comment(jan, 1, "další", now()).unwrap();
        assert_eq!(s.get(1).unwrap().comments.last().unwrap().id, 3);
    }

    #[test]
    fn deleting_requests() {
        let mut s = Store::default();
        let (eva, jan, op) = (user(1, false), user(2, false), user(9, true));
        s.create(eva, movie(1), "", now()).unwrap();
        s.create(eva, movie(2), "", now()).unwrap();
        assert_eq!(s.delete(jan, 1), Err(Rule::Forbidden));
        s.delete(eva, 1).unwrap();
        s.take(op, 2, now()).unwrap();
        assert_eq!(s.delete(eva, 2), Err(Rule::State), "already being handled");
        s.delete(op, 2).unwrap();
        assert!(s.requests.is_empty());
        assert_eq!(s.delete(op, 2), Err(Rule::NotFound));
    }

    #[test]
    fn votes() {
        let mut s = Store::default();
        let (eva, jan) = (user(1, false), user(2, false));
        s.create(eva, movie(1), "", now()).unwrap();
        assert_eq!(s.vote(eva, 1, true), Err(Rule::State), "author");
        s.vote(jan, 1, true).unwrap();
        s.vote(jan, 1, true).unwrap();
        assert_eq!(s.get(1).unwrap().voters, vec![jan.user_id]);
        s.vote(jan, 1, false).unwrap();
        assert!(s.get(1).unwrap().voters.is_empty());
    }

    #[test]
    fn stored_json_round_trip() {
        let mut s = Store::default();
        s.create(user(1, false), movie(1), "x", now()).unwrap();
        let json = serde_json::to_value(&s).unwrap();
        assert_eq!(json["requests"][0]["kind"], "movie");
        assert_eq!(json["requests"][0]["status"], "open");
        let back: Store = serde_json::from_value(json).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn title_in_library_closes_its_request() {
        let mut s = Store::default();
        let jan = user(1, false);
        s.create(jan, movie(10), "", now()).unwrap();
        s.create(jan, movie(11), "", now()).unwrap();
        s.close(user(9, true), 2, false, "ne", now()).unwrap();
        assert_eq!(s.wanted(), [(Kind::Movie, 10)].into_iter().collect());
        // a different kind with the same ID, nor a rejected request, gets closed
        assert_eq!(s.fulfil(Kind::Series, 10, now()), None);
        assert_eq!(s.fulfil(Kind::Movie, 11, now()), None);
        assert_eq!(s.fulfil(Kind::Movie, 10, now()), Some(1));
        let r = s.get(1).unwrap();
        assert_eq!(r.status, Status::Done);
        let last = r.comments.last().unwrap();
        assert_eq!((last.user_id, last.event), (None, Some(Event::Available)));
        // the second time there is nothing left to close
        assert_eq!(s.fulfil(Kind::Movie, 10, now()), None);
        assert!(s.wanted().is_empty());
    }

    #[test]
    fn old_comments_without_optional_author_still_load() {
        let json = serde_json::json!({ "id": 1, "user_id": Uuid::from_u128(1), "text": "x", "at": "2026-11-11T10:00:00Z" });
        let c: Comment = serde_json::from_value(json).unwrap();
        assert_eq!(c.user_id, Some(Uuid::from_u128(1)));
    }
}
