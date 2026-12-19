//! Translation queue in the plugin storage: the link file → `remote_id` is stored right after
//! `POST /jobs`, so nothing is uploaded again after a restart.

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

/// Local job states.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    /// `POST /jobs` sent (saved BEFORE sending: after an outage it is first looked up on the server).
    Uploading,
    Translating,
    Done,
    Error,
}

impl Status {
    pub fn active(self) -> bool {
        matches!(self, Self::Queued | Self::Uploading | Self::Translating)
    }
}

/// Job message for the user: a code (translated by the page and actions) and a detail (server text, numbers).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Note {
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

impl Note {
    pub fn new(code: &str, detail: impl Into<Option<String>>) -> Self {
        Self {
            code: code.into(),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: u64,
    /// Whose token is used.
    pub user_id: Uuid,
    /// Owner's language (notifications).
    #[serde(default)]
    pub lang: Option<String>,
    /// Library title (movie or episode) and its version.
    pub item_id: Uuid,
    pub file_id: Uuid,
    /// Series of the episode (status on the series and season page).
    #[serde(default)]
    pub series_id: Option<Uuid>,
    #[serde(default)]
    pub season: Option<u16>,
    /// Title label (`Show S01E02`, `Movie (2020)`).
    pub title: String,
    pub root_id: Uuid,
    /// Source subtitles and the translation (relative paths in the root).
    pub source_path: String,
    pub output_path: String,
    /// Track of the version (`emb_…`/`ext_…`) read through `host.files.subtitle_text`; then
    /// `source_path` only names it (the file name sent to svsub.net).
    #[serde(default)]
    pub source_track: Option<String>,
    pub provider: String,
    pub target_lang: String,
    #[serde(default)]
    pub source_lang: Option<String>,
    /// Own instructions (max 4000 characters); `None` = the general prompt from the svsub.net settings.
    #[serde(default)]
    pub system_prompt: Option<String>,
    pub overwrite: bool,
    /// Job ID at svsub.net, filled right after `POST /jobs`.
    #[serde(default)]
    pub remote_id: Option<String>,
    pub status: Status,
    #[serde(default)]
    pub progress: u8,
    #[serde(default)]
    pub cue_count: Option<u32>,
    #[serde(default)]
    pub translated_count: Option<u32>,
    /// New starts after an interruption by a server restart.
    #[serde(default)]
    pub restart_attempts: u8,
    /// Transient errors (network, 5xx) in a row.
    #[serde(default)]
    pub transient_errors: u8,
    /// Polling step (0 = 5 s, 1 = 10 s, 2 = 20 s, 3+ = 30 s).
    #[serde(default)]
    pub poll_step: u8,
    #[serde(default)]
    pub note: Option<Note>,
    /// Encoding of the source when it was not UTF-8.
    #[serde(default)]
    pub encoding: Option<String>,
    /// The translation is kept in the plugin storage (`out.<id>`) because it could not be written next to the video;
    /// it is offered in the subtitle search of the version.
    #[serde(default)]
    pub stored: bool,
    #[serde(with = "time::serde::rfc3339")]
    pub created_at: OffsetDateTime,
    #[serde(with = "time::serde::rfc3339")]
    pub updated_at: OffsetDateTime,
    /// Sending `POST /jobs` (duplicate lookup and timeout).
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub started_at: Option<OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub finished_at: Option<OffsetDateTime>,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub next_check_at: Option<OffsetDateTime>,
}

impl Job {
    pub fn due(&self, now: OffsetDateTime) -> bool {
        self.status.active() && self.next_check_at.is_none_or(|t| t <= now)
    }

    /// Back to the queue or polling (a new attempt).
    pub fn reset(&mut self, status: Status, now: OffsetDateTime) {
        self.status = status;
        self.note = None;
        self.transient_errors = 0;
        self.restart_attempts = 0;
        self.poll_step = 0;
        self.next_check_at = None;
        self.finished_at = None;
        self.updated_at = now;
        if status == Status::Translating {
            self.started_at = Some(now);
        }
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub jobs: Vec<Job>,
}

impl Store {
    pub fn get_mut(&mut self, id: u64) -> Option<&mut Job> {
        self.jobs.iter_mut().find(|j| j.id == id)
    }

    pub fn allocate(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    /// Is the same file already being translated into the same language?
    pub fn running(&self, root_id: Uuid, source: &str, target: &str) -> bool {
        self.jobs.iter().any(|j| {
            j.status.active()
                && j.root_id == root_id
                && j.source_path == source
                && j.target_lang == target
        })
    }
}

/// KV key of a translation kept in storage.
pub fn output_key(id: u64) -> String {
    format!("out.{id}")
}
