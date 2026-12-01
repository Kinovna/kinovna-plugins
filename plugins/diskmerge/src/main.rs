//! Disk merge as a Kinovna plugin: finds series and movies whose files lie on several
//! storages (e.g. episodes of a series on MEDIA0 and others on MEDIA3), and merges them with one click –
//! one by one or in bulk – into a folder on a single storage.
//!
//! The plugin is independent of the application: it reads library files via `host.library.files`, moves
//! them via `host.files.move` (the core itself updates version paths in the library). Moves run in the
//! background in a queue, one title after another.

mod merge;
mod notes;
mod plan;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use kinovna_extensions::host::{KvStore, LibraryHost};
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, FilesHost, Host, PermissionSpec, Plugin, PluginInfo,
    UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::plan::Group;

pub const ID: &str = "diskmerge";
/// Permission for searching and merging (the page is only for them).
const MERGE: &str = "plugin.diskmerge.merge";
/// Key of the list of titles the user hid (intentionally on several disks, a different title…).
const IGNORED: &str = "ignored";
/// How many library files to load at once.
const PAGE: u32 = 500;
/// Result of the last search in the plugin data folder (survives a server restart and an update).
const SAVED: &str = "scan.json";

/// Stored search result.
#[derive(Serialize, Deserialize)]
struct Saved {
    files: usize,
    #[serde(with = "time::serde::rfc3339::option")]
    finished_at: Option<time::OffsetDateTime>,
    groups: Vec<Group>,
}

/// Stores the search result (without a lock: the data is passed in ready).
async fn save(saved: Saved) {
    match serde_json::to_vec(&saved) {
        Ok(bytes) => {
            if let Err(e) = tokio::fs::write(SAVED, bytes).await {
                eprintln!("diskmerge: saving {SAVED} failed: {e}");
            }
        }
        Err(e) => eprintln!("diskmerge: serializing scan failed: {e}"),
    }
}

/// Removes a title from the search result (merged, or the user marked it as done) and returns
/// the data to save.
fn forget(s: &mut State, key: Uuid) -> Saved {
    s.groups.retain(|g| g.key != key);
    snapshot(s)
}

/// Search result to save.
/// The title is in the queue or is being merged right now.
fn busy(s: &State, key: Uuid) -> bool {
    s.jobs
        .iter()
        .any(|j| j.key == key && matches!(j.state, "queued" | "running"))
}

/// The file belongs to title `key` in the stored search result.
fn has_file(s: &State, key: Uuid, root: Uuid, path: &str) -> bool {
    s.groups.iter().filter(|g| g.key == key).any(|g| {
        g.parts
            .iter()
            .any(|part| part.root_id == root && part.files.iter().any(|f| f.rel_path == path))
    })
}

/// Adjusts the title parts after a deletion (`edit`), drops empty parts; when only one storage
/// is left for the title, it disappears from the search result. Returns the data to save.
fn prune(s: &mut State, key: Uuid, edit: impl Fn(&mut plan::Part)) -> Saved {
    let mut single = false;
    if let Some(group) = s.groups.iter_mut().find(|g| g.key == key) {
        group.parts.iter_mut().for_each(&edit);
        group.parts.retain(|part| !part.files.is_empty());
        let roots: std::collections::HashSet<Uuid> =
            group.parts.iter().map(|part| part.root_id).collect();
        single = roots.len() < 2;
        if !roots.contains(&group.target)
            && let Some(part) = group.parts.first()
        {
            group.target = part.root_id;
        }
    }
    if single { forget(s, key) } else { snapshot(s) }
}

fn snapshot(s: &State) -> Saved {
    Saved {
        files: s.scan.files,
        finished_at: s.scan.finished_at,
        groups: s.groups.clone(),
    }
}

/// State after start: the last saved search (a missing or corrupted file = none).
fn load_saved() -> State {
    let mut state = State::default();
    if let Some(saved) = std::fs::read(SAVED)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Saved>(&bytes).ok())
    {
        state.scan.files = saved.files;
        state.scan.finished_at = saved.finished_at;
        state.groups = saved.groups;
    }
    state
}

#[derive(Debug, Default, Clone, Serialize)]
struct ScanState {
    running: bool,
    /// File sizes are being filled into an older saved search.
    sizing: bool,
    /// Loaded library files.
    files: usize,
    error: Option<String>,
    #[serde(with = "time::serde::rfc3339::option")]
    finished_at: Option<time::OffsetDateTime>,
}

#[derive(Debug, Clone, Serialize)]
struct Job {
    id: u64,
    key: Uuid,
    title: String,
    target: Uuid,
    /// What the task is doing.
    mode: Mode,
    /// `queued`, `running`, `done`, `failed`, `cancelled`
    state: &'static str,
    current: Option<String>,
    #[serde(flatten)]
    outcome: merge::Outcome,
    #[serde(skip)]
    group: Group,
    #[serde(skip)]
    cancel: Arc<AtomicBool>,
}

/// Task kind in the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    /// Moving files into a folder on the target storage.
    Merge,
    /// Deleting equally sized copies outside the target storage (everything is already on the target).
    Dedupe,
}

#[derive(Default)]
struct State {
    scan: ScanState,
    groups: Vec<Group>,
    jobs: Vec<Job>,
    next_id: u64,
    worker: bool,
}

#[derive(Default, Clone)]
struct DiskMerge {
    state: Arc<Mutex<State>>,
    /// Note writes one after another (reading and saving the whole list).
    notes: Arc<tokio::sync::Mutex<()>>,
}

#[derive(Deserialize)]
struct NoteIdParams {
    id: Uuid,
}

#[derive(Deserialize)]
struct MergeItem {
    key: Uuid,
    target: Uuid,
}

#[derive(Deserialize)]
struct MergeParams {
    items: Vec<MergeItem>,
}

#[derive(Deserialize)]
struct IdParams {
    id: u64,
}

#[derive(Deserialize)]
struct LeftoverParams {
    job: u64,
    /// Which leftovers to delete (without a list, all from the task).
    #[serde(default)]
    items: Option<Vec<merge::Leftover>>,
}

#[derive(Deserialize)]
struct FolderParams {
    key: Uuid,
    root_id: Uuid,
    folder: String,
}

/// File in a storage (sizes, media analysis).
#[derive(Deserialize)]
struct FileRef {
    root_id: Uuid,
    path: String,
}

#[derive(Deserialize)]
struct FileParams {
    key: Uuid,
    root_id: Uuid,
    path: String,
}

#[derive(Deserialize)]
struct DuplicateParams {
    key: Uuid,
    /// The copy being deleted.
    root_id: Uuid,
    path: String,
    /// The copy that stays.
    keep: FileRef,
}

#[derive(Deserialize)]
struct SizesParams {
    files: Vec<FileRef>,
}

/// File sizes in the same order (`null` = file is missing). Reads whole folders, so the episodes
/// of one season cost a single listing.
async fn sizes(host: &Host, files: &[FileRef]) -> Vec<Option<u64>> {
    let mut dirs: HashMap<(Uuid, &str), HashMap<String, Option<u64>>> = HashMap::new();
    for f in files {
        let dir = f.path.rfind('/').map_or("", |i| &f.path[..i]);
        if let std::collections::hash_map::Entry::Vacant(slot) = dirs.entry((f.root_id, dir)) {
            let entries = host.list(f.root_id, dir).await.unwrap_or_default();
            slot.insert(entries.into_iter().map(|e| (e.path, e.size)).collect());
        }
    }
    files
        .iter()
        .map(|f| {
            let dir = f.path.rfind('/').map_or("", |i| &f.path[..i]);
            dirs.get(&(f.root_id, dir))
                .and_then(|entries| entries.get(&f.path).copied().flatten())
        })
        .collect()
}

/// Fills in the sizes of all group files (folders are read once).
async fn fill_sizes(host: &Host, groups: &mut [Group]) {
    let refs: Vec<FileRef> = groups
        .iter()
        .flat_map(|g| &g.parts)
        .flat_map(|part| {
            part.files.iter().map(|f| FileRef {
                root_id: part.root_id,
                path: f.rel_path.clone(),
            })
        })
        .collect();
    let mut found = sizes(host, &refs).await.into_iter();
    for file in groups
        .iter_mut()
        .flat_map(|g| &mut g.parts)
        .flat_map(|part| &mut part.files)
    {
        file.size = found.next().flatten();
    }
}

#[derive(Deserialize)]
struct KeyParams {
    key: Uuid,
}

#[derive(Deserialize)]
struct IgnoreParams {
    key: Uuid,
    ignored: bool,
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

fn to_value<T: Serialize>(value: T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

/// Task progress into its record (the UI sees it when asking for the status).
struct JobProgress {
    state: Arc<Mutex<State>>,
    id: u64,
}

impl merge::Progress for JobProgress {
    fn current(&self, what: &str) {
        if let Some(job) = lock(&self.state).jobs.iter_mut().find(|j| j.id == self.id) {
            job.current = Some(what.to_owned());
        }
    }
}

fn lock(state: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    state
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl DiskMerge {
    async fn notes(host: &Host) -> ExtResult<Vec<notes::Note>> {
        Ok(KvStore::get(host, notes::KEY)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    /// Modifies the note list and saves it; returns the whole new list.
    async fn change_notes(
        &self,
        host: &Host,
        change: impl FnOnce(&mut Vec<notes::Note>) -> Result<(), notes::Invalid>,
    ) -> ExtResult<Value> {
        let _guard = self.notes.lock().await;
        let mut list = Self::notes(host).await?;
        change(&mut list).map_err(|e| ExtError::Invalid(e.code().into()))?;
        KvStore::set(host, notes::KEY, to_value(&list)?).await?;
        to_value(list)
    }

    async fn ignored(host: &Host) -> ExtResult<Vec<Uuid>> {
        Ok(KvStore::get(host, IGNORED)
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    /// Goes through all library files (page by page) and builds the groups.
    fn start_scan(&self, host: &Host) {
        {
            let mut s = lock(&self.state);
            if s.scan.running {
                return;
            }
            s.scan = ScanState {
                running: true,
                ..Default::default()
            };
        }
        let (state, host) = (self.state.clone(), host.clone());
        tokio::spawn(async move {
            let mut files = Vec::new();
            let mut after = None;
            let result = loop {
                match host.library_files(None, after, PAGE).await {
                    Ok(page) if page.is_empty() => break Ok(()),
                    Ok(page) => {
                        after = page.last().map(|f| f.file_id);
                        files.extend(page);
                        lock(&state).scan.files = files.len();
                    }
                    Err(e) => break Err(e.to_string()),
                }
            };
            let mut groups = result.is_ok().then(|| plan::groups(&files));
            drop(files);
            // file sizes (used to recognize an equal copy on another disk)
            if let Some(groups) = groups.as_mut() {
                fill_sizes(&host, groups).await;
            }
            let saved = {
                let mut s = lock(&state);
                s.scan.running = false;
                s.scan.finished_at = Some(time::OffsetDateTime::now_utc());
                match result {
                    Ok(()) => {
                        s.groups = groups.unwrap_or_default();
                        Some(snapshot(&s))
                    }
                    Err(e) => {
                        s.scan.error = Some(e);
                        None
                    }
                }
            };
            if let Some(saved) = saved {
                save(saved).await;
            }
        });
    }

    /// Older saved search without file sizes: fills them in the background (without a new search).
    fn start_sizes(&self, host: &Host) {
        let mut groups = {
            let mut s = lock(&self.state);
            let sized = s
                .groups
                .iter()
                .flat_map(|g| &g.parts)
                .flat_map(|part| &part.files)
                .any(|f| f.size.is_some());
            if s.scan.running || s.scan.sizing || s.groups.is_empty() || sized {
                return;
            }
            s.scan.sizing = true;
            s.groups.clone()
        };
        let (state, host) = (self.state.clone(), host.clone());
        tokio::spawn(async move {
            fill_sizes(&host, &mut groups).await;
            let found: HashMap<(Uuid, String), Option<u64>> = groups
                .into_iter()
                .flat_map(|g| g.parts)
                .flat_map(|part| {
                    part.files
                        .into_iter()
                        .map(move |f| ((part.root_id, f.rel_path), f.size))
                })
                .collect();
            let saved = {
                let mut s = lock(&state);
                s.scan.sizing = false;
                // parts may have shrunk in the meantime (deletion, merge): only those that are left are filled in
                for part in s.groups.iter_mut().flat_map(|g| &mut g.parts) {
                    for file in &mut part.files {
                        if let Some(size) = found.get(&(part.root_id, file.rel_path.clone())) {
                            file.size = *size;
                        }
                    }
                }
                snapshot(&s)
            };
            save(saved).await;
        });
    }

    /// Deletes task leftovers (files that stayed in the source because they already exist in the target).
    /// When nothing is left after them, the title is merged and disappears from the overview.
    async fn delete_leftovers(&self, host: &Host, p: LeftoverParams) -> ExtResult<Value> {
        let leftovers: Vec<merge::Leftover> = {
            let s = lock(&self.state);
            let job = s
                .jobs
                .iter()
                .find(|j| j.id == p.job)
                .ok_or_else(|| ExtError::Invalid(format!("unknown merge {}", p.job)))?;
            if matches!(job.state, "queued" | "running") {
                return Err(ExtError::Invalid("the merge is still running".into()));
            }
            job.outcome
                .skipped
                .iter()
                .filter(|l| p.items.as_ref().is_none_or(|items| items.contains(l)))
                .cloned()
                .collect()
        };
        let mut deleted = Vec::new();
        let mut errors = Vec::new();
        for leftover in leftovers {
            match merge::delete_leftover(host, &leftover).await {
                Ok(()) => deleted.push(leftover),
                Err(e) => errors.push(e),
            }
        }
        let saved = {
            let mut s = lock(&self.state);
            let mut finished = None;
            if let Some(job) = s.jobs.iter_mut().find(|j| j.id == p.job) {
                job.outcome.skipped.retain(|l| !deleted.contains(l));
                if job.outcome.skipped.is_empty()
                    && job.outcome.errors.is_empty()
                    && job.state == "done"
                {
                    finished = Some(job.key);
                }
            }
            finished.map(|key| forget(&mut s, key))
        };
        if let Some(saved) = saved {
            save(saved).await;
        }
        host.log(
            "info",
            &format!("deleted {} leftovers of merge {}", deleted.len(), p.job),
        )
        .await;
        Ok(json!({ "deleted": deleted.len(), "errors": errors }))
    }

    /// Manual "Delete folder": the title part's own folder with its contents (the core removes the versions in it
    /// from the library). Shared folders (`Movies/` with files of other titles) cannot be deleted.
    async fn delete_folder(&self, host: &Host, p: FolderParams) -> ExtResult<Value> {
        {
            let s = lock(&self.state);
            if busy(&s, p.key) {
                return Err(ExtError::Invalid("the title is being merged".into()));
            }
            let own = s
                .groups
                .iter()
                .find(|g| g.key == p.key)
                .and_then(|g| {
                    g.parts
                        .iter()
                        .find(|part| part.root_id == p.root_id && part.folder == p.folder)
                })
                .is_some_and(|part| part.own_folder);
            if !own {
                return Err(ExtError::Invalid(format!(
                    "{}: not a folder of its own of this title",
                    p.folder
                )));
            }
        }
        merge::delete_folder(host, p.root_id, &p.folder)
            .await
            .map_err(ExtError::Other)?;
        host.log(
            "info",
            &format!("deleted folder {} on {}", p.folder, p.root_id),
        )
        .await;
        let saved = prune(&mut lock(&self.state), p.key, |part| {
            if part.root_id == p.root_id && part.folder == p.folder {
                part.files.clear();
            }
        });
        save(saved).await;
        Ok(json!({ "deleted": true }))
    }

    /// Manual "Delete file": one version of the title (the core removes it from the library).
    async fn delete_file(&self, host: &Host, p: FileParams) -> ExtResult<Value> {
        {
            let s = lock(&self.state);
            if busy(&s, p.key) {
                return Err(ExtError::Invalid("the title is being merged".into()));
            }
            if !has_file(&s, p.key, p.root_id, &p.path) {
                return Err(ExtError::Invalid("the file is not in this title".into()));
            }
        }
        FilesHost::delete(host, ID, p.root_id, &p.path, false).await?;
        host.log("info", &format!("deleted file {} on {}", p.path, p.root_id))
            .await;
        let saved = prune(&mut lock(&self.state), p.key, |part| {
            if part.root_id == p.root_id {
                part.files.retain(|f| f.rel_path != p.path);
            }
        });
        save(saved).await;
        Ok(json!({ "deleted": true }))
    }

    /// Deletes one of two equally sized copies of an episode (the other stays). Both must belong to the title,
    /// lie elsewhere and have the same non-zero size on disk.
    async fn delete_duplicate(&self, host: &Host, p: DuplicateParams) -> ExtResult<Value> {
        {
            let s = lock(&self.state);
            if busy(&s, p.key) {
                return Err(ExtError::Invalid("the title is being merged".into()));
            }
            if !has_file(&s, p.key, p.root_id, &p.path)
                || !has_file(&s, p.key, p.keep.root_id, &p.keep.path)
            {
                return Err(ExtError::Invalid("the files are not in this title".into()));
            }
        }
        if p.root_id == p.keep.root_id && p.path == p.keep.path {
            return Err(ExtError::Invalid("both copies are the same file".into()));
        }
        let size = host.stat(p.root_id, &p.path).await?.size;
        let kept = host.stat(p.keep.root_id, &p.keep.path).await?.size;
        if size.is_none_or(|s| s == 0) || size != kept {
            return Err(ExtError::Invalid(format!(
                "{}: the copies differ in size, nothing deleted",
                p.path
            )));
        }
        FilesHost::delete(host, ID, p.root_id, &p.path, false).await?;
        host.log(
            "info",
            &format!(
                "deleted duplicate {} on {} (kept {} on {})",
                p.path, p.root_id, p.keep.path, p.keep.root_id
            ),
        )
        .await;
        let saved = prune(&mut lock(&self.state), p.key, |part| {
            if part.root_id == p.root_id {
                part.files.retain(|f| f.rel_path != p.path);
            }
        });
        save(saved).await;
        Ok(json!({ "deleted": true }))
    }

    fn enqueue(&self, host: &Host, items: Vec<MergeItem>, mode: Mode) -> ExtResult<usize> {
        let mut s = lock(&self.state);
        let mut added = 0;
        for item in items {
            let busy = s
                .jobs
                .iter()
                .any(|j| j.key == item.key && matches!(j.state, "queued" | "running"));
            if busy {
                continue;
            }
            let Some(group) = s.groups.iter().find(|g| g.key == item.key).cloned() else {
                return Err(ExtError::Invalid(format!(
                    "title {} is not in the last scan",
                    item.key
                )));
            };
            if !group.parts.iter().any(|p| p.root_id == item.target) {
                return Err(ExtError::Invalid(format!(
                    "{}: the target storage holds no files of this title",
                    group.title
                )));
            }
            s.next_id += 1;
            let id = s.next_id;
            s.jobs.push(Job {
                id,
                key: group.key,
                title: group.title.clone(),
                target: item.target,
                mode,
                state: "queued",
                current: None,
                outcome: merge::Outcome::default(),
                group,
                cancel: Arc::new(AtomicBool::new(false)),
            });
            added += 1;
        }
        if !s.worker && added > 0 {
            s.worker = true;
            drop(s);
            self.spawn_worker(host);
        }
        Ok(added)
    }

    /// Queue: one title after another (moves between disks are long and load the NAS).
    fn spawn_worker(&self, host: &Host) {
        let (state, host) = (self.state.clone(), host.clone());
        tokio::spawn(async move {
            loop {
                let next = {
                    let mut s = lock(&state);
                    match s.jobs.iter_mut().find(|j| j.state == "queued") {
                        Some(job) => {
                            job.state = "running";
                            Some((
                                job.id,
                                job.group.clone(),
                                job.target,
                                job.mode,
                                job.cancel.clone(),
                            ))
                        }
                        None => {
                            s.worker = false;
                            None
                        }
                    }
                };
                let Some((id, group, target, mode, cancel)) = next else {
                    break;
                };
                let progress = JobProgress {
                    state: state.clone(),
                    id,
                };
                let result = match host.roots().await {
                    Ok(roots) => match mode {
                        Mode::Merge => {
                            merge::merge(&host, &roots, &group, target, &progress, &cancel).await
                        }
                        Mode::Dedupe => {
                            merge::dedupe(&host, &roots, &group, target, &progress, &cancel).await
                        }
                    },
                    Err(e) => Err(e.to_string()),
                };
                let cancelled = cancel.load(Ordering::Relaxed);
                let summary = format!("{result:?}");
                let saved = {
                    let mut s = lock(&state);
                    let clean =
                        matches!(&result, Ok(o) if o.errors.is_empty() && o.skipped.is_empty());
                    if let Some(job) = s.jobs.iter_mut().find(|j| j.id == id) {
                        job.current = None;
                        match result {
                            Ok(outcome) => {
                                job.state = if cancelled {
                                    "cancelled"
                                } else if outcome.errors.is_empty() {
                                    "done"
                                } else {
                                    "failed"
                                };
                                job.outcome = outcome;
                            }
                            Err(e) => {
                                job.state = "failed";
                                job.outcome.errors.push(e);
                            }
                        }
                    }
                    // titles merged without leftovers disappear from the overview; others show up in the next search
                    (clean && !cancelled).then(|| forget(&mut s, group.key))
                };
                if let Some(saved) = saved {
                    save(saved).await;
                }
                host.log(
                    "info",
                    &format!("{mode:?} of {} into {target}: {summary}", group.title),
                )
                .await;
            }
        });
    }
}

#[async_trait]
impl Plugin for DiskMerge {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Disk merge".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Finds series and movies whose files are spread over several storage roots and merges each into one folder on one root – one by one or in a batch."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::FILES_READ.into(),
                permissions::FILES_WRITE.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "merge".into(),
                title: "Merge titles across storage roots".into(),
                description: "Scan the library for titles spread over several storage roots and move their files into one folder.".into(),
            }],
            capabilities: Capabilities {
                pages: vec![
                    PageSpec {
                        id: "merge".into(),
                        title: "Disk merge".into(),
                        icon: "hard-drive".into(),
                        area: PageArea::Admin,
                        order: 40,
                        permission: Some("merge".into()),
                        entry: "index.html".into(),
                    },
                    PageSpec {
                        id: "notes".into(),
                        title: "Notes".into(),
                        icon: "notebook-pen".into(),
                        area: PageArea::Admin,
                        order: 41,
                        permission: Some("merge".into()),
                        entry: "index.html".into(),
                    },
                ],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        if !call.ctx.can(MERGE) {
            return Err(ExtError::Unauthorized(
                "your role may not merge titles".into(),
            ));
        }
        match call.method.as_str() {
            "roots" => to_value(host.roots().await?),
            "state" => {
                self.start_sizes(host);
                let ignored = Self::ignored(host).await?;
                let s = lock(&self.state);
                Ok(
                    json!({ "scan": s.scan, "groups": s.groups, "jobs": s.jobs, "ignored": ignored }),
                )
            }
            "scan" => {
                self.start_scan(host);
                Ok(json!({ "started": true }))
            }
            "merge" => {
                let p: MergeParams = params(call.params)?;
                Ok(json!({ "queued": self.enqueue(host, p.items, Mode::Merge)? }))
            }
            // bulk cleanup: for titles that also lie entirely on the target, deletes copies elsewhere
            "dedupe" => {
                let p: MergeParams = params(call.params)?;
                Ok(json!({ "queued": self.enqueue(host, p.items, Mode::Dedupe)? }))
            }
            "cancel" => {
                let p: IdParams = params(call.params)?;
                let mut s = lock(&self.state);
                if let Some(job) = s.jobs.iter_mut().find(|j| j.id == p.id) {
                    job.cancel.store(true, Ordering::Relaxed);
                    if job.state == "queued" {
                        job.state = "cancelled";
                    }
                }
                Ok(json!({ "cancelled": true }))
            }
            // file sizes (after expanding a title) and media analysis on demand
            "sizes" => {
                let p: SizesParams = params(call.params)?;
                to_value(sizes(host, &p.files).await)
            }
            // free space of the storages (which of the equal copies to delete)
            "space" => {
                let roots = host.roots().await?;
                let free: HashMap<Uuid, Option<u64>> = roots
                    .into_iter()
                    .map(|r| (r.id, fs4::available_space(&r.path).ok()))
                    .collect();
                to_value(free)
            }
            "delete_duplicate" => self.delete_duplicate(host, params(call.params)?).await,
            "media" => {
                let p: FileRef = params(call.params)?;
                to_value(host.media_info(p.root_id, &p.path).await?)
            }
            "delete_file" => self.delete_file(host, params(call.params)?).await,
            "delete_folder" => self.delete_folder(host, params(call.params)?).await,
            "delete_leftovers" => self.delete_leftovers(host, params(call.params)?).await,
            "clear_jobs" => {
                lock(&self.state)
                    .jobs
                    .retain(|j| matches!(j.state, "queued" | "running"));
                Ok(json!({ "cleared": true }))
            }
            // manual "done": files stay, the title just disappears from the stored search result
            "dismiss" => {
                let p: KeyParams = params(call.params)?;
                let saved = forget(&mut lock(&self.state), p.key);
                save(saved).await;
                Ok(json!({ "dismissed": true }))
            }
            "ignore" => {
                let p: IgnoreParams = params(call.params)?;
                let mut ignored = Self::ignored(host).await?;
                ignored.retain(|k| *k != p.key);
                if p.ignored {
                    ignored.push(p.key);
                }
                KvStore::set(host, IGNORED, json!(ignored)).await?;
                Ok(json!({ "ignored": ignored }))
            }
            // admin notes (optionally for a title and an episode)
            "notes" => to_value(Self::notes(host).await?),
            "note_save" => {
                let input: notes::NoteInput = params(call.params)?;
                let now = time::OffsetDateTime::now_utc();
                self.change_notes(host, |list| notes::save(list, input, now).map(drop))
                    .await
            }
            "note_delete" => {
                let p: NoteIdParams = params(call.params)?;
                self.change_notes(host, |list| {
                    notes::delete(list, p.id)
                        .then_some(())
                        .ok_or(notes::Invalid::NotFound)
                })
                .await
            }
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    // the core starts the plugin in its data folder: the stored search is there too
    kinovna_plugin_sdk::run(DiskMerge {
        state: Arc::new(Mutex::new(load_saved())),
        notes: Arc::default(),
    });
}
