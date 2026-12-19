//! Processing the translation queue through the SubTranslate API: upload → polling with a backoff → download
//! next to the video. The state is in the plugin storage, so after a restart the jobs in progress continue
//! and nothing is uploaded again (svsub-net `docs/api-automation.md`).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use kinovna_extensions::files::FilesHost;
use kinovna_extensions::host::{KvStore, UserSettings};
use kinovna_extensions::notify::{Notifier, Notify};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::{Mutex, Notify as Wake};
use uuid::Uuid;

use crate::ID;
use crate::api::{self, ApiError, Client, CreateJob, RemoteJob};
use crate::library::Index;
use crate::settings::{self, Settings};
use crate::store::{Job, Note, Status, Store, output_key};
use crate::subs;
use crate::texts::{self, Locale};

const STORE_KEY: &str = "store";
const RESTART_INTERRUPTION: &str = "interrupted by a server restart";
const MAX_RESTART_ATTEMPTS: u8 = 2;
const MAX_TRANSIENT_ERRORS: u8 = 3;
const POLL_DELAYS: [i64; 4] = [5, 10, 20, 30];
const TRANSIENT_BACKOFF: [i64; 3] = [2, 8, 30];
const HARD_TIMEOUT: time::Duration = time::Duration::hours(6);
/// Largest source read from storage (SubTranslate's own limit is 5 MB).
const MAX_SOURCE: u64 = 8 * 1024 * 1024;
const MAX_NOTE: usize = 2000;

/// Shared plugin state: the queue, the worker and the library index.
pub struct Engine {
    pub host: Host,
    pub client: Client,
    pub store: Mutex<Store>,
    pub index: Index,
    wake: Wake,
    /// Rate limit (429) applies to the token, not the job: the whole user waits.
    blocked: Mutex<HashMap<Uuid, OffsetDateTime>>,
}

/// Result of one job step.
enum Step {
    Keep,
    /// API error to be handled with the knowledge of the other jobs.
    Api(ApiError),
}

fn now() -> OffsetDateTime {
    OffsetDateTime::now_utc()
}

fn secs(s: i64) -> time::Duration {
    time::Duration::seconds(s)
}

fn kb(bytes: usize) -> String {
    format!("{} KB", bytes / 1024)
}

impl Engine {
    pub async fn load(host: Host) -> Arc<Self> {
        let store = match KvStore::get(&host, STORE_KEY).await {
            Ok(Some(v)) => serde_json::from_value(v).unwrap_or_else(|e| {
                eprintln!("svsub: unreadable queue, starting empty: {e}");
                Store::default()
            }),
            _ => Store::default(),
        };
        Arc::new(Self {
            host,
            client: Client::new(),
            store: Mutex::new(store),
            index: Index::default(),
            wake: Wake::new(),
            blocked: Mutex::new(HashMap::new()),
        })
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    pub async fn persist(&self, store: &Store) -> ExtResult<()> {
        let value = serde_json::to_value(store).map_err(|e| ExtError::Other(e.to_string()))?;
        self.host.set(STORE_KEY, value).await
    }

    /// The job (by ID) is written back into the queue and the queue is saved. A job deleted in the meantime stays deleted.
    async fn save(&self, job: &Job) {
        let mut store = self.store.lock().await;
        let Some(slot) = store.get_mut(job.id) else {
            return;
        };
        *slot = job.clone();
        slot.updated_at = now();
        if let Err(e) = self.persist(&store).await {
            eprintln!("svsub: saving the queue failed: {e}");
        }
    }

    pub async fn token(&self, user_id: Uuid) -> Option<String> {
        self.host
            .get_str(user_id, settings::TOKEN)
            .await
            .ok()
            .flatten()
            .map(|t| t.trim().to_owned())
            .filter(|t| !t.is_empty())
    }

    /// Worker loop: due jobs every 2 s or right after waking up (a new job, a retry).
    pub async fn run(self: Arc<Self>) {
        let index = Arc::clone(&self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60 * 60)).await;
                if let Err(e) = index.index.rebuild_if_stale(&index.host).await {
                    eprintln!("svsub: rebuilding the library index failed: {e}");
                }
            }
        });
        loop {
            self.process_due().await;
            tokio::select! {
                () = self.wake.notified() => {}
                () = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
    }

    async fn process_due(&self) {
        let now = now();
        let (due, mut running) = {
            let store = self.store.lock().await;
            let mut due: Vec<u64> = store
                .jobs
                .iter()
                .filter(|j| j.due(now))
                .map(|j| j.id)
                .collect();
            due.sort_unstable();
            let mut running: HashMap<Uuid, u32> = HashMap::new();
            for j in &store.jobs {
                if matches!(j.status, Status::Uploading | Status::Translating) {
                    *running.entry(j.user_id).or_default() += 1;
                }
            }
            (due, running)
        };
        if due.is_empty() {
            return;
        }
        let cfg = Settings::load(&self.host).await;
        let mut tokens: HashMap<Uuid, Option<String>> = HashMap::new();
        for id in due {
            let Some(mut job) = self
                .store
                .lock()
                .await
                .jobs
                .iter()
                .find(|j| j.id == id)
                .cloned()
            else {
                continue;
            };
            // a bulk failure (401, missing key) may have ended it in the meantime
            if !job.status.active() {
                continue;
            }
            if self
                .blocked
                .lock()
                .await
                .get(&job.user_id)
                .is_some_and(|until| *until > now)
            {
                continue;
            }
            if let std::collections::hash_map::Entry::Vacant(slot) = tokens.entry(job.user_id) {
                slot.insert(self.token(job.user_id).await);
            }
            let Some(token) = tokens.get(&job.user_id).cloned().flatten() else {
                self.fail(&mut job, Note::new("no_token", None)).await;
                self.save(&job).await;
                continue;
            };
            if job.status == Status::Queued {
                let count = running.entry(job.user_id).or_default();
                if *count >= cfg.max_concurrent {
                    continue;
                }
                *count += 1;
            }
            let step = match job.status {
                Status::Queued => self.upload(&cfg, &mut job, &token).await,
                Status::Uploading => self.recover_upload(&cfg, &mut job, &token).await,
                Status::Translating => self.poll(&cfg, &mut job, &token).await,
                Status::Done | Status::Error => Step::Keep,
            };
            if let Step::Api(err) = step {
                self.api_error(&mut job, &err).await;
            }
            self.save(&job).await;
        }
    }

    /// Source subtitles as text: a track through the server, otherwise the file next to the video.
    /// `None` = the job was failed or postponed.
    async fn source_text(&self, cfg: &Settings, job: &mut Job) -> Option<(String, &'static str)> {
        if let Some(track) = job.source_track.clone() {
            return match self.host.subtitle_text(&track).await {
                Ok(t) => Some((t.text, "utf-8")),
                Err(ExtError::NotFound) => {
                    self.fail(job, Note::new("source_missing", None)).await;
                    None
                }
                Err(ExtError::Invalid(e)) => {
                    self.fail(job, Note::new("file_error", e)).await;
                    None
                }
                Err(e) => {
                    self.transient(job, &e.to_string()).await;
                    None
                }
            };
        }
        let content = match self
            .host
            .read(job.root_id, &job.source_path, MAX_SOURCE)
            .await
        {
            Ok(c) => c,
            Err(ExtError::NotFound) => {
                self.fail(job, Note::new("source_missing", None)).await;
                return None;
            }
            Err(e) => {
                self.transient(job, &e.to_string()).await;
                return None;
            }
        };
        let bytes = match base64::engine::general_purpose::STANDARD.decode(&content.data_base64) {
            Ok(b) if !content.truncated => b,
            _ => {
                self.fail(
                    job,
                    Note::new(
                        "too_large",
                        format!("{}|{}", kb(content.size as usize), kb(cfg.max_upload)),
                    ),
                )
                .await;
                return None;
            }
        };
        let (text, encoding) = subs::decode(&bytes);
        Some((text, encoding))
    }

    /// `POST /jobs`. The state `uploading` is saved BEFORE sending: if the connection or the plugin fails
    /// between sending and the response, the next attempt first looks up whether the job was created (POST is not idempotent).
    async fn upload(&self, cfg: &Settings, job: &mut Job, token: &str) -> Step {
        if !job.overwrite && self.exists(job.root_id, &job.output_path).await {
            let name = subs::file_name(&job.output_path).to_owned();
            self.fail(job, Note::new("output_exists", name)).await;
            return Step::Keep;
        }
        let Some((text, encoding)) = self.source_text(cfg, job).await else {
            return Step::Keep;
        };
        if text.len() > cfg.max_upload {
            self.fail(
                job,
                Note::new(
                    "too_large",
                    format!("{}|{}", kb(text.len()), kb(cfg.max_upload)),
                ),
            )
            .await;
            return Step::Keep;
        }
        job.status = Status::Uploading;
        job.started_at = Some(now());
        self.save(job).await;

        let request = CreateJob {
            file_name: subs::file_name(&job.source_path),
            content: &text,
            provider: &job.provider,
            target_lang: &job.target_lang,
            source_lang: job.source_lang.as_deref(),
            system_prompt: job.system_prompt.as_deref(),
            auto_start: true,
        };
        match self.client.create_job(&cfg.base_url, token, &request).await {
            Ok(created) => {
                job.encoding = (encoding != "utf-8").then(|| encoding.to_owned());
                eprintln!(
                    "svsub: job {} uploaded as {} ({} cues, {encoding})",
                    job.id, created.id, created.cue_count
                );
                self.adopt(job, created.id, created.cue_count).await;
                Step::Keep
            }
            Err(e) => Step::Api(e),
        }
    }

    /// A job stuck in `uploading` (network or plugin outage): first look whether it was created on the server.
    async fn recover_upload(&self, cfg: &Settings, job: &mut Job, token: &str) -> Step {
        let name = subs::file_name(&job.source_path).to_owned();
        let since = job.started_at.unwrap_or_else(now) - time::Duration::minutes(2);
        let remote = match self.client.jobs(&cfg.base_url, token, 20).await {
            Ok(r) => r,
            Err(e) => return Step::Api(e),
        };
        let adopted: Vec<String> = self
            .store
            .lock()
            .await
            .jobs
            .iter()
            .filter(|j| j.user_id == job.user_id)
            .filter_map(|j| j.remote_id.clone())
            .collect();
        let found = remote
            .into_iter()
            .filter(|r| {
                r.file_name.as_deref() == Some(name.as_str())
                    && r.target_lang
                        .as_deref()
                        .is_some_and(|t| t.eq_ignore_ascii_case(&job.target_lang))
                    && r.created_at.is_some_and(|c| c >= since)
                    && !adopted.contains(&r.id)
            })
            .max_by_key(|r| r.created_at);
        if let Some(found) = found {
            eprintln!(
                "svsub: job {}: found the already created remote job {}, not uploading again",
                job.id, found.id
            );
            self.adopt(job, found.id, found.cue_count).await;
            return Step::Keep;
        }
        self.upload(cfg, job, token).await
    }

    async fn adopt(&self, job: &mut Job, remote_id: String, cues: u32) {
        job.remote_id = Some(remote_id);
        job.cue_count = Some(cues);
        job.status = Status::Translating;
        job.transient_errors = 0;
        job.poll_step = 0;
        job.note = job.encoding.clone().map(|e| Note::new("converted", e));
        schedule(job);
        if cues == 0 {
            self.fail(job, Note::new("empty", None)).await;
        }
    }

    async fn poll(&self, cfg: &Settings, job: &mut Job, token: &str) -> Step {
        let Some(remote_id) = job.remote_id.clone() else {
            job.reset(Status::Queued, now());
            return Step::Keep;
        };
        let remote = match self.client.job(&cfg.base_url, token, &remote_id).await {
            Ok(r) => r,
            Err(e) => return Step::Api(e),
        };
        job.transient_errors = 0;
        job.cue_count = Some(remote.cue_count);
        job.translated_count = Some(remote.translated_count);
        job.progress = remote.progress.clamp(0, 100) as u8;
        match remote.status.as_str() {
            api::status::PENDING => {
                if let Err(e) = self.client.start(&cfg.base_url, token, &remote_id).await {
                    return Step::Api(e);
                }
                job.poll_step = 0;
                schedule(job);
            }
            api::status::TRANSLATING => self.check_timeout(job).await,
            api::status::DONE => return self.download(cfg, job, &remote, token).await,
            api::status::ERROR => {
                let error = remote
                    .error_message
                    .clone()
                    .unwrap_or_else(|| "Translation failed.".into());
                if error.to_lowercase().contains(RESTART_INTERRUPTION)
                    && job.restart_attempts < MAX_RESTART_ATTEMPTS
                {
                    job.restart_attempts += 1;
                    job.note = Some(Note::new(
                        "restarted",
                        format!("{}/{MAX_RESTART_ATTEMPTS}", job.restart_attempts),
                    ));
                    if let Err(e) = self.client.start(&cfg.base_url, token, &remote_id).await {
                        return Step::Api(e);
                    }
                    job.started_at = Some(now());
                    job.poll_step = 0;
                    schedule(job);
                } else {
                    self.fail(job, Note::new("remote_error", error)).await;
                }
            }
            _ => schedule(job),
        }
        Step::Keep
    }

    /// Indicative time 2 min + 1 s per cue; after it keep waiting, only less often. Hard end after 6 h.
    async fn check_timeout(&self, job: &mut Job) {
        let started = job.started_at.unwrap_or(job.created_at);
        let expected =
            started + time::Duration::minutes(2) + secs(i64::from(job.cue_count.unwrap_or(0)));
        let now = now();
        if now - started > HARD_TIMEOUT {
            self.fail(job, Note::new("timeout", None)).await;
        } else if now > expected {
            job.note = Some(Note::new("slow", None));
            job.next_check_at = Some(now + secs(60));
        } else {
            schedule(job);
        }
    }

    async fn download(
        &self,
        cfg: &Settings,
        job: &mut Job,
        remote: &RemoteJob,
        token: &str,
    ) -> Step {
        let url = remote
            .download_url
            .clone()
            .unwrap_or_else(|| format!("/api/v1/jobs/{}/download", remote.id));
        let data = match self.client.download(&cfg.base_url, token, &url).await {
            Ok(d) => d,
            Err(e) => return Step::Api(e),
        };
        if !job.overwrite && self.exists(job.root_id, &job.output_path).await {
            let name = subs::file_name(&job.output_path).to_owned();
            self.fail(job, Note::new("output_appeared", name)).await;
            return Step::Keep;
        }
        // written atomically by the core (temporary file next to it and a rename); the folder watcher attaches
        // it to the version, outside a writable root it stays in storage for the subtitle search
        match self
            .host
            .write(ID, job.root_id, &job.output_path, data.clone())
            .await
        {
            Ok(_) => {
                job.stored = false;
                job.note = None;
            }
            Err(e) => {
                let value = Value::String(base64::engine::general_purpose::STANDARD.encode(&data));
                if let Err(err) = self.host.set(&output_key(job.id), value).await {
                    self.fail(job, Note::new("file_error", format!("{e}; {err}")))
                        .await;
                    return Step::Keep;
                }
                job.stored = true;
                job.note = Some(Note::new("stored", e.to_string()));
            }
        }
        job.status = Status::Done;
        job.progress = 100;
        job.finished_at = Some(now());
        job.next_check_at = None;
        if remote.translated_count < remote.cue_count && !job.stored {
            job.note = Some(Note::new(
                "partial",
                format!("{}/{}", remote.translated_count, remote.cue_count),
            ));
        }
        eprintln!("svsub: job {} done: {}", job.id, job.output_path);
        self.notify_owner(job).await;
        Step::Keep
    }

    async fn api_error(&self, job: &mut Job, err: &ApiError) {
        if err.is_auth() {
            // 401 is never retried: the same token cannot succeed. Pending jobs of the user stop too.
            let note = Note::new("token_invalid", err.code.clone());
            self.fail(job, note.clone()).await;
            self.fail_queued(job, |j| j.user_id == job.user_id, note)
                .await;
            return;
        }
        if err.code == "no_key_for_provider" {
            let note = Note::new("no_key", job.provider.clone());
            self.fail(job, note.clone()).await;
            let (user, provider) = (job.user_id, job.provider.clone());
            self.fail_queued(job, |j| j.user_id == user && j.provider == provider, note)
                .await;
            return;
        }
        if err.is_rate_limited() {
            let until = now() + time::Duration::try_from(err.retry_after()).unwrap_or(secs(60));
            self.blocked.lock().await.insert(job.user_id, until);
            job.next_check_at = Some(until);
            let at = format!(
                "{:02}:{:02}:{:02} UTC",
                until.hour(),
                until.minute(),
                until.second()
            );
            job.note = Some(Note::new("rate_limited", at));
            return;
        }
        if err.code == "not_ready" {
            schedule(job);
            return;
        }
        if err.is_transient() {
            self.transient(job, &err.describe()).await;
            return;
        }
        if err.is_not_found() {
            self.fail(job, Note::new("remote_missing", None)).await;
            return;
        }
        // other 4xx (invalid_body, unsupported_format, empty_file, file_too_large…): a retry will not help
        self.fail(job, Note::new("api", err.describe())).await;
    }

    async fn fail_queued(&self, current: &Job, filter: impl Fn(&Job) -> bool, note: Note) {
        let mut store = self.store.lock().await;
        let time = now();
        let mut failed = Vec::new();
        for j in store
            .jobs
            .iter_mut()
            .filter(|j| j.status == Status::Queued && j.id != current.id && filter(j))
        {
            j.status = Status::Error;
            j.note = Some(note.clone());
            j.finished_at = Some(time);
            j.next_check_at = None;
            j.updated_at = time;
            failed.push(j.clone());
        }
        if !failed.is_empty() {
            let _ = self.persist(&store).await;
        }
    }

    /// Network or 5xx: at most 3 attempts with a backoff of 2 s → 8 s → 30 s.
    async fn transient(&self, job: &mut Job, message: &str) {
        job.transient_errors += 1;
        if job.transient_errors > MAX_TRANSIENT_ERRORS {
            self.fail(job, Note::new("api", message.to_owned())).await;
            return;
        }
        let delay = TRANSIENT_BACKOFF
            [usize::from(job.transient_errors - 1).min(TRANSIENT_BACKOFF.len() - 1)];
        job.next_check_at = Some(now() + secs(delay));
        job.note = Some(Note::new(
            "transient",
            format!("{}/{MAX_TRANSIENT_ERRORS}: {message}", job.transient_errors),
        ));
        eprintln!("svsub: job {}: temporary error: {message}", job.id);
    }

    async fn fail(&self, job: &mut Job, mut note: Note) {
        if let Some(d) = &mut note.detail
            && d.chars().count() > MAX_NOTE
        {
            *d = d.chars().take(MAX_NOTE).collect();
        }
        eprintln!(
            "svsub: job {} failed: {} {}",
            job.id,
            note.code,
            note.detail.as_deref().unwrap_or("")
        );
        job.status = Status::Error;
        job.note = Some(note);
        job.finished_at = Some(now());
        job.next_check_at = None;
        self.notify_owner(job).await;
    }

    pub async fn exists(&self, root_id: Uuid, path: &str) -> bool {
        self.host.stat(root_id, path).await.is_ok()
    }

    /// Notification to the job owner (the bell): done or failed, with a link to the title.
    async fn notify_owner(&self, job: &Job) {
        let l = Locale::parse(job.lang.as_deref());
        let (title, body) = match job.status {
            Status::Done => (
                texts::fill(
                    l.pick([
                        "Titulky přeloženy: {0}",
                        "Titulky preložené: {0}",
                        "Subtitles translated: {0}",
                    ]),
                    &[&job.title],
                ),
                job.note
                    .as_ref()
                    .map(|n| texts::note(l, n))
                    .unwrap_or_else(|| subs::file_name(&job.output_path).to_owned()),
            ),
            Status::Error => (
                texts::fill(
                    l.pick([
                        "Překlad titulků selhal: {0}",
                        "Preklad titulkov zlyhal: {0}",
                        "Subtitle translation failed: {0}",
                    ]),
                    &[&job.title],
                ),
                job.note
                    .as_ref()
                    .map(|n| texts::note(l, n))
                    .unwrap_or_default(),
            ),
            _ => return,
        };
        let notify = Notify {
            users: vec![job.user_id],
            title,
            body: Some(body),
            link: Some(format!("/items/{}", job.item_id)),
            ..Default::default()
        };
        if let Err(e) = self.host.notify(ID, notify).await {
            eprintln!("svsub: notification failed: {e}");
        }
    }

    /// New attempt of a failed job. A job that is done on the server is only downloaded again;
    /// `POST /translate` is called only on `pending`/`error` (otherwise it would spend AI credit again).
    pub async fn retry(&self, id: u64) -> ExtResult<()> {
        let mut job = self
            .store
            .lock()
            .await
            .jobs
            .iter()
            .find(|j| j.id == id)
            .cloned()
            .ok_or(ExtError::NotFound)?;
        if job.status != Status::Error {
            return Err(ExtError::Invalid("not_failed".into()));
        }
        let token = self
            .token(job.user_id)
            .await
            .ok_or_else(|| ExtError::Invalid("no_token".into()))?;
        let cfg = Settings::load(&self.host).await;
        match job.remote_id.clone() {
            Some(remote_id) => match self.client.job(&cfg.base_url, &token, &remote_id).await {
                Ok(remote) => {
                    if matches!(
                        remote.status.as_str(),
                        api::status::PENDING | api::status::ERROR
                    ) {
                        self.client
                            .start(&cfg.base_url, &token, &remote_id)
                            .await
                            .map_err(|e| ExtError::Unavailable(e.describe()))?;
                    }
                    job.reset(Status::Translating, now());
                }
                Err(e) if e.is_not_found() => {
                    // the job vanished on the server: upload again
                    job.remote_id = None;
                    job.reset(Status::Queued, now());
                }
                Err(e) => return Err(ExtError::Unavailable(e.describe())),
            },
            None => job.reset(Status::Queued, now()),
        }
        self.blocked.lock().await.remove(&job.user_id);
        self.save(&job).await;
        self.wake();
        Ok(())
    }

    /// Removes the job (optionally also on svsub.net) and its stored translation.
    pub async fn delete(&self, id: u64, remote: bool) -> ExtResult<()> {
        let job = {
            let mut store = self.store.lock().await;
            let pos = store
                .jobs
                .iter()
                .position(|j| j.id == id)
                .ok_or(ExtError::NotFound)?;
            let job = store.jobs.remove(pos);
            self.persist(&store).await?;
            job
        };
        if job.stored {
            let _ = KvStore::delete(&self.host, &output_key(job.id)).await;
        }
        if remote
            && let Some(remote_id) = &job.remote_id
            && let Some(token) = self.token(job.user_id).await
        {
            let cfg = Settings::load(&self.host).await;
            match self.client.delete(&cfg.base_url, &token, remote_id).await {
                Ok(()) => {}
                Err(e) if e.is_not_found() => {}
                Err(e) => eprintln!("svsub: deleting remote job {remote_id} failed: {e}"),
            }
        }
        Ok(())
    }

    /// Removes finished jobs older than `days` (with their stored translations). Returns the count.
    pub async fn cleanup(&self, days: i64) -> ExtResult<usize> {
        let limit = now() - time::Duration::days(days);
        let removed: Vec<Job> = {
            let mut store = self.store.lock().await;
            let (old, keep): (Vec<Job>, Vec<Job>) = std::mem::take(&mut store.jobs)
                .into_iter()
                .partition(|j| !j.status.active() && j.finished_at.unwrap_or(j.updated_at) < limit);
            store.jobs = keep;
            if !old.is_empty() {
                self.persist(&store).await?;
            }
            old
        };
        for job in removed.iter().filter(|j| j.stored) {
            let _ = KvStore::delete(&self.host, &output_key(job.id)).await;
        }
        Ok(removed.len())
    }
}

fn schedule(job: &mut Job) {
    let delay = POLL_DELAYS[usize::from(job.poll_step).min(POLL_DELAYS.len() - 1)];
    job.poll_step = job.poll_step.saturating_add(1);
    job.next_check_at = Some(now() + secs(delay));
}
