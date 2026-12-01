//! Media editing as a Kinovna plugin: a "Media editing" page over files in the storage.
//! MKV tracks (name, language, default/forced) are changed immediately without rewriting the file (`mkvpropedit`),
//! adding subtitles or audio, removing and reordering tracks creates a new file (`mkvmerge`) that
//! replaces the original (optionally a backup is kept). Tracks can also be extracted to a file next to the video.
//!
//! The plugin is independent of the application: it finds files via `host.files` (core path checks),
//! uses the MKVToolNix tools from the system, otherwise downloads them on request into its data folder.
//! A changed library file shows up in Kinovna at the next library check (or after
//! "Re-analyze" on the title version).

mod bus;
mod jobs;
mod mkv;
mod tools;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use kinovna_plugin_bus::local_api::{self, Announce};
use kinovna_plugin_bus::{routes, tracks};
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::search::search_files;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, FileEntry, FilesHost, Host, PermissionSpec, Plugin,
    PluginInfo, StorageRoot, UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::jobs::{Handle, Jobs, run_tool};
use crate::mkv::{AddTrack, Identity, Plan, Slot, TrackEdit};
use crate::tools::{ToolsStatus, Toolset};

pub const ID: &str = "mediaedit";
/// Permission for file changes (track edits, extraction, tool installation).
pub const EDIT: &str = "plugin.mediaedit.edit";
/// Version of the plugin's own interface in `api.json` (bus services only).
const API_VERSION: u32 = 1;

struct MediaEdit {
    /// Plugin data folder (process working directory): tools.
    data: PathBuf,
    jobs: Arc<Jobs>,
}

#[derive(Deserialize)]
struct PathParams {
    root_id: Uuid,
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct ApplyParams {
    root_id: Uuid,
    path: String,
    tracks: Vec<TrackEdit>,
    #[serde(default)]
    add: Vec<AddTrack>,
    #[serde(default)]
    order: Vec<Slot>,
    /// Keep the original file as `<name>.bak` (only for a new file).
    #[serde(default)]
    keep_backup: bool,
}

#[derive(Deserialize)]
struct ExtractParams {
    root_id: Uuid,
    path: String,
    id: u32,
}

#[derive(Deserialize)]
struct JobParams {
    id: u64,
}

/// File next to the video that can be added as a track.
#[derive(Serialize)]
struct Sidecar {
    path: String,
    name: String,
    kind: &'static str,
    language: String,
    forced: bool,
}

/// Open file for the editor.
#[derive(Serialize)]
struct Opened {
    name: String,
    path: String,
    size: Option<u64>,
    /// The root is writable (otherwise read-only).
    writable: bool,
    /// The file belongs to a title in the library (title name).
    library: Option<String>,
    identity: Option<Identity>,
    /// Why tracks cannot be loaded (missing tools, unsupported format...).
    error: Option<String>,
    sidecars: Vec<Sidecar>,
    busy: bool,
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

fn to_value<T: Serialize>(value: T) -> ExtResult<Value> {
    serde_json::to_value(value).map_err(|e| ExtError::Other(e.to_string()))
}

/// `a/b/c.mkv` without `..`, `.`, backslashes and drives.
fn normalize(path: &str) -> ExtResult<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts.is_empty()
        || parts
            .iter()
            .any(|p| *p == "." || *p == ".." || p.contains(['\\', ':']))
    {
        return Err(ExtError::Invalid(format!("invalid path: {path}")));
    }
    Ok(parts)
}

/// File in the storage: root, verified item (core path check) and path on disk.
struct Located {
    root: StorageRoot,
    entry: FileEntry,
    rel: String,
    abs: PathBuf,
}

async fn locate(host: &Host, root_id: Uuid, path: &str, write: bool) -> ExtResult<Located> {
    let parts = normalize(path)?;
    let root = host
        .roots()
        .await?
        .into_iter()
        .find(|r| r.id == root_id)
        .ok_or(ExtError::NotFound)?;
    if write && !root.writable {
        return Err(ExtError::Invalid(
            "this storage root is read-only (mark it as writable in Storage)".into(),
        ));
    }
    if root.path.is_empty() {
        return Err(ExtError::Unavailable(
            "the storage root has no local path".into(),
        ));
    }
    let rel = parts.join("/");
    let entry = host.stat(root_id, &rel).await?;
    if entry.dir {
        return Err(ExtError::Invalid("a file is required, not a folder".into()));
    }
    let mut abs = PathBuf::from(&root.path);
    abs.extend(&parts);
    Ok(Located {
        root,
        entry,
        rel,
        abs,
    })
}

fn parent(rel: &str) -> &str {
    rel.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Free name next to the file (`x.srt`, `x.2.srt`...).
fn unique(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..1000)
        .map(|n| dir.join(format!("{stem}.{n}.{ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

impl MediaEdit {
    async fn tools(&self) -> Toolset {
        tools::detect(&self.data).await
    }

    async fn open(&self, host: &Host, root_id: Uuid, path: &str) -> ExtResult<Opened> {
        let file = locate(host, root_id, path, false).await?;
        let set = self.tools().await;
        let (identity, error) = match &set.mkvmerge {
            None => (None, Some("MKVToolNix is not installed".to_owned())),
            Some(merge) => match mkv::identify(merge, &file.abs).await {
                Ok(id) => (Some(id), None),
                Err(e) => (None, Some(e)),
            },
        };
        let dir = parent(&file.rel);
        let base = stem(&file.entry.name).to_lowercase();
        let mut sidecars: Vec<Sidecar> = host
            .list(root_id, dir)
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|e| !e.dir && e.path != file.rel)
            .filter_map(|e| {
                let kind = mkv::addable(&e.name)?;
                let (language, forced) = mkv::guess(&e.name);
                Some(Sidecar {
                    path: e.path,
                    name: e.name,
                    kind,
                    language,
                    forced,
                })
            })
            .collect();
        // files with the same name start as the video first
        sidecars.sort_by_key(|s| (!s.name.to_lowercase().starts_with(&base), s.name.clone()));
        Ok(Opened {
            name: file.entry.name.clone(),
            path: file.rel.clone(),
            size: file.entry.size,
            writable: file.root.writable,
            library: file.entry.library.as_ref().map(|l| l.title.clone()),
            identity,
            error,
            sidecars,
            busy: self.jobs.busy(root_id, &file.rel),
        })
    }

    async fn apply(&self, host: &Host, p: ApplyParams) -> ExtResult<Value> {
        let file = locate(host, p.root_id, &p.path, true).await?;
        if self.jobs.busy(p.root_id, &file.rel) {
            return Err(ExtError::Invalid("the file is already being edited".into()));
        }
        let set = self.tools().await;
        let (Some(merge), Some(propedit)) = (set.mkvmerge.clone(), set.mkvpropedit.clone()) else {
            return Err(ExtError::Unavailable("MKVToolNix is not installed".into()));
        };
        let current = mkv::identify(&merge, &file.abs)
            .await
            .map_err(ExtError::Invalid)?;
        let mut adds = Vec::with_capacity(p.add.len());
        for add in p.add {
            let found = locate(host, p.root_id, &add.path, false).await?;
            adds.push((add, found.abs));
        }
        let plan = mkv::plan(&current, &p.tracks, &adds, &p.order, &file.abs)
            .map_err(ExtError::Invalid)?;
        let abs = file.abs.clone();
        let name = file.entry.name.clone();
        let keep_backup = p.keep_backup;
        let job = match plan {
            Plan::Nothing => return Ok(json!({ "job": null })),
            Plan::Header(args) => {
                self.jobs
                    .start("apply", Some(p.root_id), file.rel, move |job| async move {
                        job.progress(0.0, Some("header"));
                        run_tool(&propedit, args, &job).await?;
                        Ok(Some("header".into()))
                    })
            }
            Plan::Remux(args) => {
                self.jobs
                    .start("apply", Some(p.root_id), file.rel, move |job| async move {
                        remux(&merge, &abs, &name, args, keep_backup, &job).await
                    })
            }
        };
        Ok(json!({ "job": job }))
    }

    async fn extract(&self, host: &Host, p: ExtractParams) -> ExtResult<Value> {
        let file = locate(host, p.root_id, &p.path, true).await?;
        let set = self.tools().await;
        let (Some(merge), Some(extract)) = (set.mkvmerge.clone(), set.mkvextract.clone()) else {
            return Err(ExtError::Unavailable("MKVToolNix is not installed".into()));
        };
        let identity = mkv::identify(&merge, &file.abs)
            .await
            .map_err(ExtError::Invalid)?;
        let track = identity
            .tracks
            .iter()
            .find(|t| t.id == p.id)
            .ok_or(ExtError::NotFound)?;
        let ext = mkv::extension(track.codec_id.as_deref())
            .ok_or_else(|| ExtError::Invalid("this track cannot be extracted to a file".into()))?;
        let dir = file.abs.parent().ok_or(ExtError::NotFound)?.to_path_buf();
        let mut out_stem = format!(
            "{}.{}",
            stem(&file.entry.name),
            mkv::ietf(&track.language).unwrap_or(&track.language)
        );
        if track.forced {
            out_stem.push_str(".forced");
        }
        let out = unique(&dir, &out_stem, ext);
        let out_name = out
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let mut spec = OsString::from(format!("{}:", track.id));
        spec.push(&out);
        let args: Vec<OsString> = vec![file.abs.clone().into(), "tracks".into(), spec];
        let job = self.jobs.start(
            "extract",
            Some(p.root_id),
            file.rel,
            move |job| async move {
                run_tool(&extract, args, &job).await?;
                Ok(Some(out_name))
            },
        );
        Ok(json!({ "job": job }))
    }

    fn install_tools(&self) -> u64 {
        if let Some(running) = self
            .jobs
            .list()
            .into_iter()
            .find(|j| j.kind == "install" && j.state == jobs::JobState::Running)
        {
            return running.id;
        }
        let data = self.data.clone();
        self.jobs
            .start("install", None, String::new(), move |job| async move {
                let report = {
                    let job = job.clone();
                    move |p: f64, step: &str| job.progress(p, Some(step))
                };
                tools::install(&data, &report, &job.cancel).await.map(Some)
            })
    }
}

/// New file via `mkvmerge` into a temporary file next to the original, then a swap.
async fn remux(
    merge: &tools::Tool,
    abs: &Path,
    name: &str,
    args: Vec<OsString>,
    keep_backup: bool,
    job: &Handle,
) -> Result<Option<String>, String> {
    let dir = abs.parent().ok_or("no folder")?;
    let tmp = dir.join(format!(".{}.mediaedit.tmp.mkv", stem(name)));
    let _ = tokio::fs::remove_file(&tmp).await;
    let mut full: Vec<OsString> = vec!["-o".into(), tmp.clone().into()];
    full.extend(args);
    job.progress(0.0, Some("remux"));
    if let Err(e) = run_tool(merge, full, job).await {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    job.progress(1.0, Some("replace"));
    let backup = if keep_backup {
        let backup = unique(dir, name, "bak");
        tokio::fs::rename(abs, &backup)
            .await
            .map_err(|e| format!("cannot keep the original: {e}"))?;
        Some(backup)
    } else {
        None
    };
    if let Err(e) = tokio::fs::rename(&tmp, abs).await {
        // restore the original, leave the new file out
        if let Some(b) = &backup {
            let _ = tokio::fs::rename(b, abs).await;
        }
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(format!("cannot replace the file: {e}"));
    }
    Ok(Some(backup.map_or_else(
        || "remux".to_owned(),
        |b| {
            b.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        },
    )))
}

#[async_trait]
impl Plugin for MediaEdit {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Media editor".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Edit tracks of MKV files: names, languages and default/forced flags without rewriting the file; add subtitles and audio, remove and reorder tracks, extract subtitles. Uses MKVToolNix, which the plugin can install by itself."
                .into(),
            author: "Kinovna".into(),
            permissions: vec![
                permissions::FILES_READ.into(),
                permissions::FILES_WRITE.into(),
                permissions::NETWORK.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "edit".into(),
                title: "Edit media files".into(),
                description:
                    "Change tracks of media files in writable storage roots, extract tracks and install MKVToolNix."
                        .into(),
            }],
            capabilities: Capabilities {
                pages: vec![PageSpec {
                    id: "edit".into(),
                    title: "Media editor".into(),
                    icon: "film".into(),
                    area: PageArea::Extensions,
                    order: 10,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            ..Default::default()
        }
    }

    /// Bus service `tracks` for other plugins (removal of subtitles in other languages).
    async fn started(&self, host: &Host) -> ExtResult<()> {
        let router = routes::tracks_routes(Arc::new(bus::BusTracks {
            host: host.clone(),
            data: self.data.clone(),
            jobs: self.jobs.clone(),
            gate: Arc::new(tokio::sync::Semaphore::new(1)),
        }));
        let announce = Announce {
            version: API_VERSION,
            name: "Media editor",
            services: &[tracks::SERVICE],
        };
        if let Err(e) = local_api::serve(router, &self.data, announce, host).await {
            host.log("error", &format!("bus service not available: {e}"))
                .await;
        }
        Ok(())
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let edit = || {
            if call.ctx.can(EDIT) {
                Ok(())
            } else {
                Err(ExtError::Unauthorized(
                    "your role may not edit media files".into(),
                ))
            }
        };
        match call.method.as_str() {
            "roots" => to_value(host.roots().await?),
            "list" => {
                let p: PathParams = params(call.params)?;
                to_value(host.list(p.root_id, &p.path).await?)
            }
            "files_search" => to_value(search_files(host, params(call.params)?).await?),
            "tools" => to_value(ToolsStatus::from(&self.tools().await)),
            "install_tools" => {
                edit()?;
                Ok(json!({ "job": self.install_tools() }))
            }
            "open" => {
                let p: PathParams = params(call.params)?;
                to_value(self.open(host, p.root_id, &p.path).await?)
            }
            "apply" => {
                edit()?;
                self.apply(host, params(call.params)?).await
            }
            "extract" => {
                edit()?;
                self.extract(host, params(call.params)?).await
            }
            "jobs" => to_value(self.jobs.list()),
            "cancel" => {
                edit()?;
                let p: JobParams = params(call.params)?;
                Ok(json!({ "cancelled": self.jobs.cancel(p.id) }))
            }
            other => Err(ExtError::Unsupported(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    // the core starts the plugin in its data folder
    let data = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    kinovna_plugin_sdk::run(MediaEdit {
        data,
        jobs: Arc::new(Jobs::default()),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        assert!(normalize("a/../b.mkv").is_err());
        assert!(normalize("").is_err());
        assert!(normalize("a\\b.mkv").is_err());
        assert!(normalize("C:/x.mkv").is_err());
        assert_eq!(normalize("/a//b.mkv").unwrap(), ["a", "b.mkv"]);
    }
}
