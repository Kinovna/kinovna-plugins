//! File manager as a Kinovna plugin: the "Files" page (web UI in the `ui/` folder) over
//! storage roots. Anyone with the `plugin.filemanager.use` permission may browse, changes only roles
//! with `plugin.filemanager.write`. Writes go only to roots marked writable,
//! and the path check and the library link are done by the server (`host.files.*`).
//!
//! Moving between roots (another disk) can take long: it runs in the background as an operation, the UI polls
//! its state (`operations`). Copies and archive extraction (7-Zip, see [`extract`]) run the same way.
//! Only [`MAX_RUNNING`] operations run at once, the others wait in a queue.

mod copy;
mod extract;
mod naming;
mod release;

use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::types::UserCtx;
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::search::search_files;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, FileTarget, FilesHost, Host, PermissionSpec, Plugin,
    PluginInfo, UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Semaphore;
use uuid::Uuid;

pub const ID: &str = "filemanager";
/// Permission for changes (new folder, rename, move, delete).
pub const WRITE: &str = "plugin.filemanager.write";
/// Core permission to remove versions from the library (deleting a file the library uses).
const LIBRARY_DELETE: &str = "library.delete";
/// Key of the name templates in plugin storage.
const NAMING: &str = "naming";
/// How many finished operations the plugin remembers.
const KEEP_OPERATIONS: usize = 20;
/// How many operations run at once (all users together). Each one reads and writes whole media files:
/// dozens in parallel (a season of archives selected at once) make the disks seek all the time, which
/// is slower overall and starves playback from the same storage.
const MAX_RUNNING: usize = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum OperationState {
    /// Waits for a free slot (see [`MAX_RUNNING`]).
    Queued,
    Running,
    Done,
    Failed,
}

impl OperationState {
    fn finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed)
    }
}

/// Background operation: move between roots, copy.
#[derive(Debug, Clone, Serialize)]
struct Operation {
    id: u64,
    /// `move`, `copy` or `extract`
    kind: &'static str,
    from: FileTarget,
    to: FileTarget,
    state: OperationState,
    /// 0–1 (copy), unknown for a move.
    progress: Option<f64>,
    error: Option<String>,
}

/// Operation progress report.
type Progress = Arc<dyn Fn(f64) + Send + Sync>;

struct FileManager {
    /// Shared with background tasks, which write the result into it.
    operations: Arc<Mutex<Vec<Operation>>>,
    next_id: AtomicU64,
    /// Slots for running operations; waiting ones get them in the order they were started.
    slots: Arc<Semaphore>,
}

impl Default for FileManager {
    fn default() -> Self {
        Self {
            operations: Arc::default(),
            next_id: AtomicU64::default(),
            slots: Arc::new(Semaphore::new(MAX_RUNNING)),
        }
    }
}

#[derive(Deserialize)]
struct PathParams {
    root_id: Uuid,
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct ReadParams {
    root_id: Uuid,
    path: String,
    /// Maximum bytes (a text preview is smaller than an image).
    #[serde(default)]
    max_bytes: Option<u64>,
}

#[derive(Deserialize)]
struct WriteParams {
    root_id: Uuid,
    path: String,
    /// Contents of a text file (saved as UTF-8).
    text: String,
}

/// Default and maximum preview limit (images).
const READ_DEFAULT: u64 = 2 * 1024 * 1024;
const READ_MAX: u64 = 20 * 1024 * 1024;

#[derive(Deserialize)]
struct MoveParams {
    from: FileTarget,
    to: FileTarget,
}

#[derive(Deserialize)]
struct DeleteParams {
    root_id: Uuid,
    path: String,
    #[serde(default)]
    recursive: bool,
}

#[derive(Deserialize)]
struct UploadParams {
    root_id: Uuid,
    /// Path of the new file (may contain subfolders, which are created: folder upload).
    path: String,
    size: u64,
}

/// Bulk operations on items of one folder (selection in the UI).
#[derive(Deserialize)]
struct ManyParams {
    root_id: Uuid,
    paths: Vec<String>,
}

#[derive(Deserialize)]
struct CopyManyParams {
    root_id: Uuid,
    paths: Vec<String>,
    /// Target folder (may be the same: a copy gets a suffix).
    to: FileTarget,
    /// Name suffix when the target already exists (`copy` → `Film (copy).mkv`), from the UI language.
    #[serde(default)]
    suffix: Option<String>,
}

/// Extracting archives next to them.
#[derive(Deserialize)]
struct ExtractParams {
    root_id: Uuid,
    paths: Vec<String>,
    /// Into a new folder named after the archive (otherwise directly into its folder).
    #[serde(default = "yes")]
    into_folder: bool,
    /// Password of password-protected archives.
    #[serde(default)]
    password: Option<String>,
}

fn yes() -> bool {
    true
}

/// Plugin data folder (the process working directory): the 7-Zip downloaded by the plugin.
fn data_dir() -> ExtResult<std::path::PathBuf> {
    std::env::current_dir().map_err(|e| ExtError::Other(e.to_string()))
}

#[derive(Deserialize)]
struct MoveManyParams {
    root_id: Uuid,
    paths: Vec<String>,
    /// Target folder (items keep their name).
    to: FileTarget,
}

/// Maximum items in one bulk operation.
const MANY_MAX: usize = 1000;

#[derive(Serialize)]
struct Failure {
    path: String,
    error: String,
}

/// Result of a bulk operation: what passed right away, what runs in the background and what failed.
#[derive(Serialize, Default)]
struct ManyResult {
    done: Vec<String>,
    operations: Vec<u64>,
    failed: Vec<Failure>,
}

fn check_many(paths: &[String]) -> ExtResult<()> {
    if paths.is_empty() || paths.len() > MANY_MAX {
        return Err(ExtError::Invalid(format!(
            "select between 1 and {MANY_MAX} items"
        )));
    }
    Ok(())
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

#[derive(Deserialize)]
struct ReleaseRenameParams {
    root_id: Uuid,
    path: String,
    /// New file name (from the preview, the user may have edited it).
    name: String,
}

/// Name suggestion from metadata: the video and files next to it (subtitles, audio).
#[derive(Serialize)]
struct ReleasePlan {
    name: String,
    title: String,
    /// Title from the library (otherwise recognized from the file name).
    library: bool,
    sidecars: Vec<Rename>,
}

#[derive(Serialize)]
struct Rename {
    path: String,
    name: String,
}

/// Deleting a library file removes its version from the title: without `library.delete` only files outside
/// the library (for a folder, anything from the library under it is looked for).
async fn check_library_delete(
    host: &Host,
    ctx: &UserCtx,
    root_id: Uuid,
    path: &str,
) -> ExtResult<()> {
    if ctx.can(LIBRARY_DELETE) {
        return Ok(());
    }
    let entry = host.stat(root_id, path).await?;
    let used = if entry.dir {
        let prefix = format!("{}/", path.trim_end_matches('/'));
        let mut after = None;
        loop {
            let page = host.library_files(Some(root_id), after, 500).await?;
            if page.iter().any(|f| f.rel_path.starts_with(&prefix)) {
                break true;
            }
            match page.last() {
                Some(last) if page.len() == 500 => after = Some(last.file_id),
                _ => break false,
            }
        }
    } else {
        entry.library.is_some()
    };
    if used {
        return Err(ExtError::Unauthorized(
            "the library uses this file and your role may not remove titles' versions".into(),
        ));
    }
    Ok(())
}

/// Release-style name: the title from the library, for a file outside the library from its name and folder;
/// tracks from file analysis.
async fn release_plan(host: &Host, root_id: Uuid, path: &str) -> ExtResult<ReleasePlan> {
    let naming = load_naming(host).await?;
    let entry = host.stat(root_id, path).await?;
    if entry.dir {
        return Err(ExtError::Invalid(
            "folders cannot be renamed by metadata".into(),
        ));
    }
    let from_library = match &entry.library {
        Some(link) => host
            .item(link.item_id)
            .await?
            .as_ref()
            .and_then(release::Title::from_item)
            .map(|t| (t, link.title.clone())),
        None => None,
    };
    let (title, label, library) = match from_library {
        Some((t, label)) => (t, label, true),
        None => {
            let folder = base_name(path.rsplit_once('/').map_or("", |(d, _)| d));
            let t = release::Title::from_name(&entry.name, folder).ok_or_else(|| {
                ExtError::Invalid("no title found in the file or folder name".into())
            })?;
            let label = match t.episode {
                Some((s, e)) => format!("{} S{s:02}E{e:02}", t.title),
                None => t
                    .year
                    .map_or(t.title.clone(), |y| format!("{} ({y})", t.title)),
            };
            (t, label, false)
        }
    };
    let media = host.media_info(root_id, path).await?;
    let name = release::release_name(&naming, &title, &media, &entry.name)
        .ok_or_else(|| ExtError::Invalid("not enough metadata for a release name".into()))?;
    let sidecars = media
        .external
        .iter()
        .filter_map(|t| {
            release::sidecar_name(&entry.name, &name, base_name(&t.path)).map(|n| Rename {
                path: t.path.clone(),
                name: n,
            })
        })
        .collect();
    Ok(ReleasePlan {
        name,
        title: label,
        library,
        sidecars,
    })
}

/// Saved name templates (otherwise the default release style).
async fn load_naming(host: &Host) -> ExtResult<naming::Naming> {
    let mut n: naming::Naming = kinovna_extensions::host::KvStore::get(host, NAMING)
        .await?
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    n.normalize();
    Ok(n)
}

#[derive(Deserialize)]
struct NamingParams {
    naming: naming::Naming,
}

/// Template settings for the UI: saved, presets, tokens.
fn naming_settings(current: naming::Naming) -> Value {
    let presets: Vec<Value> = naming::PRESETS
        .iter()
        .filter_map(|id| naming::preset(id).map(|n| json!({ "id": id, "naming": n })))
        .collect();
    json!({ "naming": current, "presets": presets, "tokens": naming::TOKENS })
}

/// Template preview on a sample movie and episode.
fn naming_preview(n: &naming::Naming) -> Vec<String> {
    naming::samples()
        .iter()
        .filter_map(|v| n.render(v).map(|name| format!("{name}.mkv")))
        .collect()
}

fn valid_name(name: &str) -> ExtResult<()> {
    let n = name.trim();
    if n.is_empty() || n == "." || n == ".." || n.contains(['/', '\\']) {
        return Err(ExtError::Invalid(format!("invalid file name: {name}")));
    }
    Ok(())
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

fn to_value<T: Serialize>(value: T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

impl FileManager {
    /// Background operation; `work` gets a progress reporter and returns an error as text.
    fn start<F, Fut>(&self, kind: &'static str, from: FileTarget, to: FileTarget, work: F) -> u64
    where
        F: FnOnce(Progress) -> Fut,
        Fut: Future<Output = Result<(), String>> + Send + 'static,
    {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed) + 1;
        {
            let mut ops = self.operations.lock().expect("operations");
            ops.push(Operation {
                id,
                kind,
                from,
                to,
                state: OperationState::Queued,
                progress: None,
                error: None,
            });
            // old finished operations removed
            while ops.len() > KEEP_OPERATIONS {
                let Some(i) = ops.iter().position(|o| o.state.finished()) else {
                    break;
                };
                ops.remove(i);
            }
        }
        let progress: Progress = {
            let ops = Arc::clone(&self.operations);
            Arc::new(move |p: f64| {
                if let Some(op) = ops
                    .lock()
                    .expect("operations")
                    .iter_mut()
                    .find(|o| o.id == id)
                {
                    op.progress = Some(p.clamp(0.0, 1.0));
                }
            })
        };
        let task = work(progress);
        let ops = Arc::clone(&self.operations);
        let slots = Arc::clone(&self.slots);
        tokio::spawn(async move {
            // held until the operation ends; the semaphore is never closed
            let _slot = slots.acquire_owned().await.expect("operation slots");
            if let Some(op) = ops
                .lock()
                .expect("operations")
                .iter_mut()
                .find(|o| o.id == id)
            {
                op.state = OperationState::Running;
            }
            let result = task.await;
            if let Some(op) = ops
                .lock()
                .expect("operations")
                .iter_mut()
                .find(|o| o.id == id)
            {
                match result {
                    Ok(()) => {
                        op.state = OperationState::Done;
                        op.progress = Some(1.0);
                    }
                    Err(e) => {
                        op.state = OperationState::Failed;
                        op.error = Some(e);
                    }
                }
            }
        });
        id
    }

    fn start_move(&self, host: &Host, from: FileTarget, to: FileTarget) -> u64 {
        let host = host.clone();
        let (f, t) = (from.clone(), to.clone());
        self.start("move", from, to, move |_| async move {
            host.move_to(ID, f, t)
                .await
                .map(|_| ())
                .map_err(|e| e.to_string())
        })
    }
}

#[async_trait]
impl Plugin for FileManager {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "File manager".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Browse storage roots, preview files (text editor, images, media tracks and languages), create folders, rename, move, copy and delete files (also many at once), upload files and folders, extract ZIP, RAR and 7z archives."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::FILES_READ.into(),
                permissions::FILES_WRITE.into(),
                permissions::LIBRARY_READ.into(),
                // downloading 7-Zip for archive extraction
                permissions::NETWORK.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "write".into(),
                title: "Manage files".into(),
                description:
                    "Create folders, rename, move, delete, upload, extract archives and edit text files in writable storage roots."
                        .into(),
            }],
            capabilities: Capabilities {
                pages: vec![PageSpec {
                    id: "files".into(),
                    title: "Files".into(),
                    icon: "folder-open".into(),
                    area: PageArea::Extensions,
                    order: 0,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let write = || {
            if call.ctx.can(WRITE) {
                Ok(())
            } else {
                Err(ExtError::Unauthorized(
                    "your role may not change files".into(),
                ))
            }
        };
        match call.method.as_str() {
            "roots" => to_value(host.roots().await?),
            "list" => {
                let p: PathParams = params(call.params)?;
                to_value(host.list(p.root_id, &p.path).await?)
            }
            // a file or a folder (opening the whole path from the server)
            "stat" => {
                let p: PathParams = params(call.params)?;
                to_value(host.stat(p.root_id, &p.path).await?)
            }
            "mkdir" => {
                write()?;
                let p: PathParams = params(call.params)?;
                to_value(host.mkdir(ID, p.root_id, &p.path).await?)
            }
            // rename and move within a root is immediate, between roots it runs in the background
            "move" => {
                write()?;
                let p: MoveParams = params(call.params)?;
                if p.from.root_id == p.to.root_id {
                    to_value(json!({ "entry": host.move_to(ID, p.from, p.to).await? }))
                } else {
                    Ok(json!({ "operation": self.start_move(host, p.from, p.to) }))
                }
            }
            "delete" => {
                write()?;
                let p: DeleteParams = params(call.params)?;
                check_library_delete(host, &call.ctx, p.root_id, &p.path).await?;
                host.delete(ID, p.root_id, &p.path, p.recursive).await?;
                Ok(Value::Null)
            }
            // preview: text and images (base64), media analysis (tracks, languages, subtitles)
            "read" => {
                let p: ReadParams = params(call.params)?;
                let max = p.max_bytes.unwrap_or(READ_DEFAULT).clamp(1, READ_MAX);
                to_value(host.read(p.root_id, &p.path, max).await?)
            }
            "media" => {
                let p: PathParams = params(call.params)?;
                to_value(host.media_info(p.root_id, &p.path).await?)
            }
            "write" => {
                write()?;
                let p: WriteParams = params(call.params)?;
                to_value(
                    host.write(ID, p.root_id, &p.path, p.text.into_bytes())
                        .await?,
                )
            }
            "download" => {
                let p: PathParams = params(call.params)?;
                let target = FileTarget {
                    root_id: p.root_id,
                    path: p.path,
                };
                to_value(host.download_link(call.ctx.user_id, target).await?)
            }
            "search" => to_value(search_files(host, params(call.params)?).await?),
            // the browser uploads data directly to the server, the plugin only checks permission and opens the upload
            "upload" => {
                write()?;
                let p: UploadParams = params(call.params)?;
                let target = FileTarget {
                    root_id: p.root_id,
                    path: p.path,
                };
                to_value(host.upload(ID, call.ctx.user_id, target, p.size).await?)
            }
            "delete_many" => {
                write()?;
                let p: ManyParams = params(call.params)?;
                check_many(&p.paths)?;
                let mut result = ManyResult::default();
                for path in p.paths {
                    let deleted =
                        match check_library_delete(host, &call.ctx, p.root_id, &path).await {
                            Ok(()) => host.delete(ID, p.root_id, &path, true).await,
                            Err(e) => Err(e),
                        };
                    match deleted {
                        Ok(()) => result.done.push(path),
                        Err(e) => result.failed.push(Failure {
                            path,
                            error: e.to_string(),
                        }),
                    }
                }
                to_value(result)
            }
            // within a root immediately, between roots each item as a background operation
            "move_many" => {
                write()?;
                let p: MoveManyParams = params(call.params)?;
                check_many(&p.paths)?;
                let mut result = ManyResult::default();
                for path in p.paths {
                    let from = FileTarget {
                        root_id: p.root_id,
                        path: path.clone(),
                    };
                    let to = FileTarget {
                        root_id: p.to.root_id,
                        path: join(&p.to.path, base_name(&path)),
                    };
                    if p.root_id != p.to.root_id {
                        result.operations.push(self.start_move(host, from, to));
                        continue;
                    }
                    match host.move_to(ID, from, to).await {
                        Ok(_) => result.done.push(path),
                        Err(e) => result.failed.push(Failure {
                            path,
                            error: e.to_string(),
                        }),
                    }
                }
                to_value(result)
            }
            // rename by metadata: suggestion (preview in the UI) and execution including files next to the video
            "release_name" => {
                write()?;
                let p: PathParams = params(call.params)?;
                to_value(release_plan(host, p.root_id, &p.path).await?)
            }
            // name templates for renaming by metadata
            "naming" => Ok(naming_settings(load_naming(host).await?)),
            "naming_preview" => {
                let mut p: NamingParams = params(call.params)?;
                p.naming.normalize();
                to_value(naming_preview(&p.naming))
            }
            "save_naming" => {
                write()?;
                let mut p: NamingParams = params(call.params)?;
                p.naming.normalize();
                kinovna_extensions::host::KvStore::set(host, NAMING, to_value(&p.naming)?).await?;
                Ok(naming_settings(p.naming))
            }
            "release_rename" => {
                write()?;
                let p: ReleaseRenameParams = params(call.params)?;
                let name = p.name.trim();
                valid_name(name)?;
                let plan = release_plan(host, p.root_id, &p.path).await?;
                let dir = p.path.rsplit_once('/').map_or("", |(d, _)| d);
                let mut result = ManyResult::default();
                // subtitles by the actual new name (the user may have edited the suggestion)
                let old = base_name(&p.path).to_owned();
                if old != name {
                    host.move_to(
                        ID,
                        FileTarget {
                            root_id: p.root_id,
                            path: p.path.clone(),
                        },
                        FileTarget {
                            root_id: p.root_id,
                            path: join(dir, name),
                        },
                    )
                    .await?;
                }
                result.done.push(p.path.clone());
                for s in plan.sidecars {
                    let Some(new) = release::sidecar_name(&old, name, base_name(&s.path)) else {
                        continue;
                    };
                    let sdir = s.path.rsplit_once('/').map_or("", |(d, _)| d);
                    if base_name(&s.path) == new {
                        continue;
                    }
                    match host
                        .move_to(
                            ID,
                            FileTarget {
                                root_id: p.root_id,
                                path: s.path.clone(),
                            },
                            FileTarget {
                                root_id: p.root_id,
                                path: join(sdir, &new),
                            },
                        )
                        .await
                    {
                        Ok(_) => result.done.push(s.path),
                        Err(e) => result.failed.push(Failure {
                            path: s.path,
                            error: e.to_string(),
                        }),
                    }
                }
                to_value(result)
            }
            // copy always in the background (large files, another disk), into the same folder with a name suffix
            "copy_many" => {
                write()?;
                let p: CopyManyParams = params(call.params)?;
                check_many(&p.paths)?;
                let suffix = p
                    .suffix
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty() && !s.contains(['/', '\\']))
                    .unwrap_or("copy")
                    .to_owned();
                let mut result = ManyResult::default();
                for path in p.paths {
                    match copy::plan(host, p.root_id, &path, &p.to, &suffix).await {
                        Ok(plan) => {
                            let from = FileTarget {
                                root_id: p.root_id,
                                path: path.clone(),
                            };
                            let to = plan.to.clone();
                            result.operations.push(self.start(
                                "copy",
                                from,
                                to,
                                move |progress| async move { copy::run(&plan, &*progress).await },
                            ));
                        }
                        Err(e) => result.failed.push(Failure {
                            path,
                            error: e.to_string(),
                        }),
                    }
                }
                to_value(result)
            }
            "extractor" => to_value(kinovna_plugin_archive_kit::status(&data_dir()?)),
            "install_extractor" => {
                write()?;
                let data = data_dir()?;
                let installed = kinovna_plugin_archive_kit::install(&data).await?;
                host.log(
                    "info",
                    &format!("7-Zip installed into the plugin data: {installed}"),
                )
                .await;
                to_value(kinovna_plugin_archive_kit::status(&data))
            }
            // extraction always in the background (large archives)
            "extract_many" => {
                write()?;
                let p: ExtractParams = params(call.params)?;
                check_many(&p.paths)?;
                let program = kinovna_plugin_archive_kit::find(&data_dir()?)
                    .ok_or_else(|| ExtError::NotConfigured("7-Zip is not installed".into()))?;
                let password = p.password.filter(|pw| !pw.is_empty());
                let mut result = ManyResult::default();
                for path in p.paths {
                    match extract::plan(host, p.root_id, &path, p.into_folder).await {
                        Ok(plan) => {
                            let from = FileTarget {
                                root_id: p.root_id,
                                path: path.clone(),
                            };
                            let to = plan.to.clone();
                            let (program, password) = (program.clone(), password.clone());
                            result.operations.push(self.start(
                                "extract",
                                from,
                                to,
                                move |progress| async move {
                                    extract::run(&program, &plan, password.as_deref(), &*progress)
                                        .await
                                },
                            ));
                        }
                        Err(e) => result.failed.push(Failure {
                            path,
                            error: e.to_string(),
                        }),
                    }
                }
                to_value(result)
            }
            "operations" => to_value(self.operations.lock().expect("operations").clone()),
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(FileManager::default());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target() -> FileTarget {
        FileTarget {
            root_id: Uuid::nil(),
            path: "a.zip".into(),
        }
    }

    fn count(files: &FileManager, state: OperationState) -> usize {
        let ops = files.operations.lock().unwrap();
        ops.iter().filter(|o| o.state == state).count()
    }

    /// A whole season selected at once: only `MAX_RUNNING` run, the rest wait and all of them finish.
    #[tokio::test]
    async fn operations_wait_for_a_free_slot() {
        let files = FileManager::default();
        let release = Arc::new(Semaphore::new(0));
        for _ in 0..24 {
            let release = Arc::clone(&release);
            files.start("extract", target(), target(), move |_| async move {
                release.acquire().await.unwrap().forget();
                Ok(())
            });
        }
        let settle = || tokio::time::sleep(std::time::Duration::from_millis(50));
        settle().await;
        // waiting operations are not dropped from the list, even over KEEP_OPERATIONS
        assert_eq!(count(&files, OperationState::Running), MAX_RUNNING);
        assert_eq!(count(&files, OperationState::Queued), 24 - MAX_RUNNING);

        release.add_permits(1);
        settle().await;
        assert_eq!(count(&files, OperationState::Done), 1);
        assert_eq!(count(&files, OperationState::Running), MAX_RUNNING);

        release.add_permits(23);
        settle().await;
        assert_eq!(count(&files, OperationState::Done), 24);
    }
}
