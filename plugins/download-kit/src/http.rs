//! Queue of file downloads over HTTP (Webshare, FastShare, ...) into Kinovna storage.
//!
//! The plugin supplies only a [`Resolver`]: source verification on add and a fresh direct link on every
//! (including resumed) download, because hosting links expire. The queue handles the rest: at most
//! `max_active` downloads run, a file is downloaded to `<name>.part` and renamed when done,
//! an interrupted download (pause, plugin restart, network error) resumes from where
//! it left off (`Range`). The plugin can still process the finished file ([`Resolver::process`],
//! e.g. decryption). State is kept in the plugin's KV (`http_jobs`), the notification goes to whoever
//! added the download. The queue is directly the backend of the bus `download` service.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use kinovna_extensions::host::KvStore;
use kinovna_plugin_bus::download::{AddRequest, BackendInfo, Item, Source, State};
use kinovna_plugin_bus::routes::DownloadBackend;
use kinovna_plugin_sdk::{ExtError, ExtResult, Host, Notifier, Notify, async_trait};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use uuid::Uuid;

use crate::{Finished, now, rel_in_root, safe_name, target};

const KEY: &str = "http_jobs";
const TICK: Duration = Duration::from_secs(1);
/// How often progress is saved.
const SAVE_EVERY: Duration = Duration::from_secs(10);
const PART: &str = ".part";

/// What the plugin knows about the source on add.
pub struct Prepared {
    /// File name (without path).
    pub name: String,
    pub size: Option<u64>,
}

/// Direct download link (with headers, e.g. a login cookie).
pub struct DirectLink {
    pub url: String,
    pub headers: Vec<(String, String)>,
}

impl From<String> for DirectLink {
    fn from(url: String) -> Self {
        Self {
            url,
            headers: Vec::new(),
        }
    }
}

/// The part of a download supplied by the hosting plugin.
#[async_trait]
pub trait Resolver: Send + Sync + 'static {
    /// Verifies the source (kind, link, password) and determines the file name; `user` = who is adding.
    async fn prepare(&self, source: &Source, user: Option<Uuid>) -> ExtResult<Prepared>;
    /// Fresh direct download link.
    async fn link(&self, source: &Source, user: Option<Uuid>) -> ExtResult<DirectLink>;
    /// Processing of the downloaded file before completion (e.g. decryption); `file` is still `.part`
    /// and is renamed on return. Default: nothing.
    async fn process(&self, _source: &Source, _file: &Path) -> ExtResult<()> {
        Ok(())
    }
}

/// Backend description and notification texts.
pub struct Options {
    /// Plugin ID (notifications).
    pub plugin: &'static str,
    /// Human-readable name ("Webshare").
    pub name: &'static str,
    /// Accepted source kinds.
    pub accepts: &'static [&'static str],
    pub finished: Finished<'static>,
    pub failed: Finished<'static>,
    /// Where the notification leads (Kinovna page).
    pub link: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Job {
    id: String,
    /// File name.
    name: String,
    source: Source,
    state: State,
    size: u64,
    done: u64,
    error: Option<String>,
    root_id: Uuid,
    /// Target folder in the storage.
    folder: String,
    /// Target folder on disk.
    dir: PathBuf,
    /// Completed file (name in `dir`).
    file: Option<String>,
    added: u64,
    completed: Option<u64>,
    user: Option<Uuid>,
    lang: Option<String>,
    origin: Option<String>,
    #[serde(default)]
    notified: bool,
}

impl Job {
    fn part(&self) -> PathBuf {
        self.dir.join(format!("{}{PART}", self.name))
    }

    fn item(&self, speed: u64) -> Item {
        let path = match &self.file {
            Some(file) if self.folder.is_empty() => file.clone(),
            Some(file) => format!("{}/{file}", self.folder),
            None => self.folder.clone(),
        };
        let eta = (speed > 0 && self.size > self.done).then(|| (self.size - self.done) / speed);
        Item {
            id: self.id.clone(),
            name: self.name.clone(),
            state: self.state,
            size: self.size,
            done: self.done,
            speed,
            eta,
            error: self.error.clone(),
            root_id: Some(self.root_id),
            path,
            added: self.added,
            completed: self.completed,
            user: self.user,
            origin: self.origin.clone(),
        }
    }
}

struct Inner {
    host: Host,
    options: Options,
    resolver: Arc<dyn Resolver>,
    http: reqwest::Client,
    jobs: Mutex<Vec<Job>>,
    /// Running download: stop flag.
    running: Mutex<HashMap<String, Arc<AtomicBool>>>,
    /// Speeds (B/s) for the last tick.
    speeds: Mutex<HashMap<String, u64>>,
    max_active: AtomicUsize,
}

/// Queue of downloads over HTTP.
#[derive(Clone)]
pub struct HttpQueue(Arc<Inner>);

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Free file name in `dir` (`Film.mkv`, taken → `Film (2).mkv`).
fn free_file(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_owned();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    (2..1000)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|n| !dir.join(n).exists())
        .unwrap_or_else(|| name.to_owned())
}

impl HttpQueue {
    /// Loads the queue from KV and starts the scheduler (runs as long as the plugin runs).
    pub async fn start(
        host: Host,
        options: Options,
        resolver: Arc<dyn Resolver>,
        max_active: usize,
    ) -> ExtResult<Self> {
        let mut jobs: Vec<Job> = KvStore::get(&host, KEY)
            .await
            .ok()
            .flatten()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        // interrupted downloads resume
        for job in &mut jobs {
            if job.state == State::Downloading {
                job.state = State::Queued;
            }
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(120))
            .user_agent(concat!("Kinovna/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| ExtError::Other(e.to_string()))?;
        let queue = Self(Arc::new(Inner {
            host,
            options,
            resolver,
            http,
            jobs: Mutex::new(jobs),
            running: Mutex::default(),
            speeds: Mutex::default(),
            max_active: AtomicUsize::new(max_active.max(1)),
        }));
        let scheduler = queue.clone();
        tokio::spawn(async move { scheduler.schedule().await });
        Ok(queue)
    }

    pub fn set_max_active(&self, max: usize) {
        self.0.max_active.store(max.max(1), Ordering::Relaxed);
    }

    async fn save(&self) {
        let value = serde_json::to_value(&*lock(&self.0.jobs)).unwrap_or_default();
        let _ = KvStore::set(&self.0.host, KEY, value).await;
    }

    async fn schedule(self) {
        let mut saved = Instant::now();
        let mut last_done: HashMap<String, u64> = HashMap::new();
        loop {
            tokio::time::sleep(TICK).await;
            // rychlosti
            {
                let jobs = lock(&self.0.jobs);
                let mut speeds = lock(&self.0.speeds);
                speeds.clear();
                for job in jobs.iter().filter(|j| j.state == State::Downloading) {
                    let before = last_done.get(&job.id).copied().unwrap_or(job.done);
                    speeds.insert(job.id.clone(), job.done.saturating_sub(before));
                }
                last_done = jobs.iter().map(|j| (j.id.clone(), j.done)).collect();
            }
            // new downloads
            let start: Vec<String> = {
                let jobs = lock(&self.0.jobs);
                let running = lock(&self.0.running);
                let free = self
                    .0
                    .max_active
                    .load(Ordering::Relaxed)
                    .saturating_sub(running.len());
                jobs.iter()
                    .filter(|j| j.state == State::Queued && !running.contains_key(&j.id))
                    .take(free)
                    .map(|j| j.id.clone())
                    .collect()
            };
            for id in start {
                let stop = Arc::new(AtomicBool::new(false));
                lock(&self.0.running).insert(id.clone(), stop.clone());
                self.update(&id, |j| {
                    j.state = State::Downloading;
                    j.error = None;
                });
                let queue = self.clone();
                tokio::spawn(async move {
                    let result = queue.download(&id, &stop).await;
                    lock(&queue.0.running).remove(&id);
                    queue
                        .finish(&id, result, stop.load(Ordering::Relaxed))
                        .await;
                });
            }
            if saved.elapsed() >= SAVE_EVERY {
                saved = Instant::now();
                self.save().await;
            }
        }
    }

    fn update(&self, id: &str, change: impl FnOnce(&mut Job)) {
        if let Some(job) = lock(&self.0.jobs).iter_mut().find(|j| j.id == id) {
            change(job);
        }
    }

    fn job(&self, id: &str) -> ExtResult<Job> {
        lock(&self.0.jobs)
            .iter()
            .find(|j| j.id == id)
            .cloned()
            .ok_or(ExtError::NotFound)
    }

    /// Downloads the file (resumes in `.part`); `Ok(true)` = done, `Ok(false)` = stopped.
    async fn download(&self, id: &str, stop: &AtomicBool) -> ExtResult<bool> {
        let job = self.job(id)?;
        let link = self.0.resolver.link(&job.source, job.user).await?;
        let part = job.part();
        let have = tokio::fs::metadata(&part).await.map_or(0, |m| m.len());
        let mut request = self.0.http.get(&link.url);
        for (name, value) in &link.headers {
            request = request.header(name, value);
        }
        if have > 0 {
            request = request.header(reqwest::header::RANGE, format!("bytes={have}-"));
        }
        let fail = |e: reqwest::Error| {
            ExtError::Unavailable(format!("download failed: {}", e.without_url()))
        };
        let mut response = request.send().await.map_err(fail)?;
        let status = response.status();
        let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT && have > 0;
        if !status.is_success() {
            return Err(ExtError::Unavailable(format!(
                "download failed: HTTP {status}"
            )));
        }
        let offset = if resumed { have } else { 0 };
        let total = response.content_length().map(|l| l + offset);
        let mut file = tokio::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(resumed)
            .truncate(!resumed)
            .open(&part)
            .await
            .map_err(|e| ExtError::Other(format!("cannot write {}: {e}", part.display())))?;
        let mut done = offset;
        self.update(id, |j| {
            j.done = done;
            if let Some(total) = total {
                j.size = total;
            }
        });
        while let Some(chunk) = response.chunk().await.map_err(fail)? {
            if stop.load(Ordering::Relaxed) {
                let _ = file.flush().await;
                return Ok(false);
            }
            file.write_all(&chunk)
                .await
                .map_err(|e| ExtError::Other(format!("cannot write the file: {e}")))?;
            done += chunk.len() as u64;
            self.update(id, |j| j.done = done);
        }
        file.flush()
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?;
        drop(file);
        if total.is_some_and(|t| done < t) {
            return Err(ExtError::Unavailable("the download ended early".into()));
        }
        self.update(id, |j| j.state = State::Processing);
        self.0.resolver.process(&job.source, &part).await?;
        let done = tokio::fs::metadata(&part).await.map_or(done, |m| m.len());
        let name = free_file(&job.dir, &job.name);
        tokio::fs::rename(&part, job.dir.join(&name))
            .await
            .map_err(|e| ExtError::Other(format!("cannot finish the file: {e}")))?;
        self.update(id, |j| {
            j.file = Some(name);
            j.size = done;
        });
        Ok(true)
    }

    async fn finish(&self, id: &str, result: ExtResult<bool>, stopped: bool) {
        let host = &self.0.host;
        let finished = match result {
            Ok(false) => None,
            // a stopped (paused, removed) download is not an error
            Err(_) if stopped => None,
            Ok(true) => Some(None),
            Err(e) => Some(Some(e.to_string())),
        };
        let Some(error) = finished else {
            return;
        };
        let mut notify = None;
        self.update(id, |j| {
            j.state = if error.is_some() {
                State::Failed
            } else {
                State::Completed
            };
            j.error.clone_from(&error);
            j.completed = Some(now());
            if !j.notified {
                j.notified = true;
                notify = Some(j.clone());
            }
        });
        self.save().await;
        let Some(job) = notify else { return };
        let ok = error.is_none();
        host.log(
            if ok { "info" } else { "warn" },
            &format!(
                "{} download {}: {}{}",
                self.0.options.name,
                if ok { "finished" } else { "failed" },
                job.name,
                error.map(|e| format!(" ({e})")).unwrap_or_default()
            ),
        )
        .await;
        if let Some(user) = job.user {
            let texts = if ok {
                &self.0.options.finished
            } else {
                &self.0.options.failed
            };
            let (title, body) = texts.text(job.lang.as_deref(), &job.name);
            let _ = host
                .notify(
                    self.0.options.plugin,
                    Notify {
                        users: vec![user],
                        permission: None,
                        except: Vec::new(),
                        title,
                        body: Some(body),
                        link: self.0.options.link.clone(),
                    },
                )
                .await;
        }
    }

    fn stop(&self, id: &str) {
        if let Some(flag) = lock(&self.0.running).get(id) {
            flag.store(true, Ordering::Relaxed);
        }
    }

    fn speed(&self, id: &str) -> u64 {
        lock(&self.0.speeds).get(id).copied().unwrap_or(0)
    }
}

#[async_trait]
impl DownloadBackend for HttpQueue {
    fn info(&self) -> BackendInfo {
        BackendInfo {
            name: self.0.options.name.into(),
            accepts: self
                .0
                .options
                .accepts
                .iter()
                .map(|k| (*k).to_owned())
                .collect(),
        }
    }

    async fn list(&self) -> ExtResult<Vec<Item>> {
        let jobs = lock(&self.0.jobs).clone();
        let mut items: Vec<Item> = jobs.iter().map(|j| j.item(self.speed(&j.id))).collect();
        items.sort_by_key(|i| std::cmp::Reverse(i.added));
        Ok(items)
    }

    async fn get(&self, id: &str) -> ExtResult<Item> {
        Ok(self.job(id)?.item(self.speed(id)))
    }

    async fn add(&self, add: AddRequest) -> ExtResult<Item> {
        if !self.0.options.accepts.contains(&add.source.kind.as_str()) {
            return Err(ExtError::Invalid(format!(
                "{} cannot download {} sources",
                self.0.options.name, add.source.kind
            )));
        }
        let target = target::resolve(&self.0.host, add.root_id, &add.path).await?;
        let prepared = self.0.resolver.prepare(&add.source, add.user).await?;
        let job = Job {
            id: Uuid::now_v7().simple().to_string(),
            name: safe_name(&prepared.name),
            source: add.source,
            state: if add.paused {
                State::Paused
            } else {
                State::Queued
            },
            size: prepared.size.unwrap_or(0),
            done: 0,
            error: None,
            root_id: add.root_id,
            folder: rel_in_root(&target.root, &target.dir).unwrap_or(target.rel),
            dir: target.dir,
            file: None,
            added: now(),
            completed: None,
            user: add.user,
            lang: add.lang,
            origin: add.origin,
            notified: false,
        };
        let item = job.item(0);
        lock(&self.0.jobs).push(job);
        self.save().await;
        Ok(item)
    }

    async fn pause(&self, id: &str) -> ExtResult<()> {
        let job = self.job(id)?;
        if matches!(job.state, State::Queued | State::Downloading) {
            self.stop(id);
            self.update(id, |j| j.state = State::Paused);
            self.save().await;
        }
        Ok(())
    }

    async fn resume(&self, id: &str) -> ExtResult<()> {
        let job = self.job(id)?;
        if matches!(job.state, State::Paused | State::Failed) {
            self.update(id, |j| {
                j.state = State::Queued;
                j.error = None;
                j.notified = false;
            });
            self.save().await;
        }
        Ok(())
    }

    async fn remove(&self, id: &str, delete_files: bool) -> ExtResult<()> {
        let job = self.job(id)?;
        self.stop(id);
        lock(&self.0.jobs).retain(|j| j.id != id);
        self.save().await;
        // a running download ends at the next data block; nobody writes the file afterwards
        tokio::time::sleep(Duration::from_millis(200)).await;
        let _ = tokio::fs::remove_file(job.part()).await;
        if delete_files && let Some(file) = &job.file {
            let _ = tokio::fs::remove_file(job.dir.join(file)).await;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_free_file_names() {
        let dir = std::env::temp_dir().join(format!("kinovna-kit-http-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_file(&dir, "Film.mkv"), "Film.mkv");
        std::fs::write(dir.join("Film.mkv"), b"x").unwrap();
        assert_eq!(free_file(&dir, "Film.mkv"), "Film (2).mkv");
        std::fs::write(dir.join("README"), b"x").unwrap();
        assert_eq!(free_file(&dir, "README"), "README (2)");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
