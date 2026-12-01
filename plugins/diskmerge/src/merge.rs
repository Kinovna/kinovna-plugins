//! Merging a title into one folder of the target storage via `host.files` (a move between disks
//! copies and deletes the original; the core updates version paths in the library itself).
//!
//! Nothing is overwritten: whatever already exists with the same name in the target stays in place and is listed.
//! The title's own folder is merged whole (including subtitles, images, NFO); from a shared folder
//! (e.g. a movie file directly in `Movies/`) only the title's files and files next to them with the same
//! name prefix. Emptied source folders are deleted.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use kinovna_plugin_sdk::{FileTarget, FilesHost, StorageRoot};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ID;
use crate::plan::{Group, Part, PartFile};

#[derive(Debug, Default, Clone, Serialize)]
pub struct Outcome {
    /// Moved files and folders.
    pub moved: usize,
    /// Deleted copies (duplicate cleanup).
    pub deleted: usize,
    /// What stayed in place because something with the same name already exists in the target.
    pub skipped: Vec<Leftover>,
    pub errors: Vec<String>,
}

/// Leftover in the source folder (a file or folder with the same name is already in the target).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Leftover {
    pub root_id: Uuid,
    pub path: String,
    pub dir: bool,
}

/// Progress: what is being moved right now.
pub trait Progress: Send + Sync {
    fn current(&self, what: &str);
}

fn join(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |i| &path[..i])
}

fn stem(name: &str) -> &str {
    name.rfind('.').map_or(name, |i| &name[..i])
}

/// Video by extension (same as `VIDEO` in plugin-ui).
fn is_video(name: &str) -> bool {
    const VIDEO: [&str; 10] = [
        "mkv", "mk3d", "webm", "mp4", "m4v", "mov", "avi", "ts", "m2ts", "wmv",
    ];
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| VIDEO.iter().any(|v| ext.eq_ignore_ascii_case(v)))
}

/// Is there any video in the folder (including subfolders)? An unreadable folder counts as yes (nothing is deleted).
async fn has_media<H: FilesHost + ?Sized>(host: &H, root: Uuid, dir: &str) -> bool {
    let mut stack = vec![dir.to_owned()];
    while let Some(dir) = stack.pop() {
        let Ok(list) = host.list(root, &dir).await else {
            return true;
        };
        for entry in list {
            if entry.dir {
                stack.push(entry.path);
            } else if is_video(&entry.name) {
                return true;
            }
        }
    }
    false
}

/// Deletes the title folder with its contents (manual "Delete folder" and cleanup after a merge).
pub async fn delete_folder<H: FilesHost + ?Sized>(
    host: &H,
    root: Uuid,
    dir: &str,
) -> Result<(), String> {
    if !dir.contains('/') {
        // neither `Shows`, `Movies`… nor the storage root are deleted
        return Err(format!("{dir}: refusing to delete a top-level folder"));
    }
    host.delete(ID, root, dir, true)
        .await
        .map_err(|e| format!("{dir}: {e}"))
}

struct Merger<'a, H: FilesHost + ?Sized> {
    host: &'a H,
    names: HashMap<Uuid, String>,
    progress: &'a dyn Progress,
    cancel: &'a AtomicBool,
    out: Outcome,
}

impl<H: FilesHost + ?Sized> Merger<'_, H> {
    fn label(&self, root: Uuid, path: &str) -> String {
        format!(
            "{}: {path}",
            self.names.get(&root).map_or("?", String::as_str)
        )
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Folder in the target (missing parents are created).
    async fn ensure_dir(&self, root: Uuid, path: &str) -> Result<(), String> {
        let mut missing = Vec::new();
        let mut at = path;
        while !at.is_empty() && self.host.stat(root, at).await.is_err() {
            missing.push(at);
            at = parent(at);
        }
        for dir in missing.into_iter().rev() {
            self.host
                .mkdir(ID, root, dir)
                .await
                .map_err(|e| format!("{}: {e}", self.label(root, dir)))?;
        }
        Ok(())
    }

    async fn move_one(&mut self, from: (Uuid, &str), to: (Uuid, &str)) {
        self.progress.current(&self.label(from.0, from.1));
        let result = self
            .host
            .move_to(
                ID,
                FileTarget {
                    root_id: from.0,
                    path: from.1.to_owned(),
                },
                FileTarget {
                    root_id: to.0,
                    path: to.1.to_owned(),
                },
            )
            .await;
        match result {
            Ok(_) => self.out.moved += 1,
            Err(e) => self
                .out
                .errors
                .push(format!("{}: {e}", self.label(from.0, from.1))),
        }
    }

    /// Contents of folder `src` into folder `dst`; subfolders with the same name are merged in.
    async fn merge_dir(&mut self, src: (Uuid, String), dst: (Uuid, String)) -> Result<(), String> {
        let mut stack = vec![(src.1.clone(), dst.1.clone())];
        // emptied folders are deleted from the deepest
        let mut emptied = Vec::new();
        while let Some((sdir, tdir)) = stack.pop() {
            self.ensure_dir(dst.0, &tdir).await?;
            let existing: HashMap<String, bool> = self
                .host
                .list(dst.0, &tdir)
                .await
                .map_err(|e| format!("{}: {e}", self.label(dst.0, &tdir)))?
                .into_iter()
                .map(|e| (e.name, e.dir))
                .collect();
            let children = self
                .host
                .list(src.0, &sdir)
                .await
                .map_err(|e| format!("{}: {e}", self.label(src.0, &sdir)))?;
            for child in children {
                if self.cancelled() {
                    return Ok(());
                }
                let target = join(&tdir, &child.name);
                match existing.get(&child.name) {
                    None => self.move_one((src.0, &child.path), (dst.0, &target)).await,
                    Some(true) if child.dir => stack.push((child.path, target)),
                    Some(_) => self.out.skipped.push(Leftover {
                        root_id: src.0,
                        path: child.path,
                        dir: child.dir,
                    }),
                }
            }
            emptied.push(sdir);
        }
        for dir in emptied.into_iter().rev() {
            self.remove_if_empty(src.0, &dir).await;
        }
        Ok(())
    }

    async fn remove_if_empty(&mut self, root: Uuid, dir: &str) {
        if dir.is_empty() {
            return;
        }
        if let Ok(list) = self.host.list(root, dir).await
            && list.is_empty()
            && let Err(e) = self.host.delete(ID, root, dir, false).await
        {
            self.out
                .errors
                .push(format!("{}: {e}", self.label(root, dir)));
        }
    }

    /// From a shared folder only the title's files and files next to them with the same name prefix
    /// (subtitles `Film.cs.srt`, `Film.nfo`…); the path below the part's folder is kept.
    async fn merge_files(&mut self, part: &Part, dst: (Uuid, String)) -> Result<(), String> {
        for file in &part.files {
            if self.cancelled() {
                return Ok(());
            }
            let dir = parent(&file.rel_path);
            let relative = dir
                .strip_prefix(part.folder.as_str())
                .unwrap_or(dir)
                .trim_start_matches('/');
            let tdir = if relative.is_empty() {
                dst.1.clone()
            } else {
                join(&dst.1, relative)
            };
            self.ensure_dir(dst.0, &tdir).await?;
            let existing: Vec<String> = self
                .host
                .list(dst.0, &tdir)
                .await
                .map_err(|e| format!("{}: {e}", self.label(dst.0, &tdir)))?
                .into_iter()
                .map(|e| e.name)
                .collect();
            let base = stem(name_of(&file.rel_path));
            let siblings = self
                .host
                .list(part.root_id, dir)
                .await
                .map_err(|e| format!("{}: {e}", self.label(part.root_id, dir)))?;
            for entry in siblings {
                let same = entry.name == name_of(&file.rel_path)
                    || entry
                        .name
                        .strip_prefix(base)
                        .is_some_and(|rest| rest.starts_with('.'));
                if entry.dir || !same {
                    continue;
                }
                if existing.contains(&entry.name) {
                    self.out.skipped.push(Leftover {
                        root_id: part.root_id,
                        path: entry.path,
                        dir: false,
                    });
                } else {
                    let target = join(&tdir, &entry.name);
                    self.move_one((part.root_id, &entry.path), (dst.0, &target))
                        .await;
                }
            }
            self.remove_if_empty(part.root_id, dir).await;
        }
        Ok(())
    }
}

/// Deletes the leftover and then empty parent folders (at most up to the title folder: the second level
/// like `Shows/Name` – `Shows` itself stays).
pub async fn delete_leftover<H: FilesHost + ?Sized>(
    host: &H,
    leftover: &Leftover,
) -> Result<(), String> {
    host.delete(ID, leftover.root_id, &leftover.path, leftover.dir)
        .await
        .map_err(|e| format!("{}: {e}", leftover.path))?;
    let mut dir = parent(&leftover.path);
    while dir.contains('/') {
        match host.list(leftover.root_id, dir).await {
            Ok(list) if list.is_empty() => {
                if host.delete(ID, leftover.root_id, dir, false).await.is_err() {
                    break;
                }
            }
            _ => break,
        }
        dir = parent(dir);
    }
    Ok(())
}

/// Duplicate cleanup: a title where every file outside `target` has the same episode with the same
/// non-zero size on `target`. All copies are verified first (on a single difference nothing is deleted),
/// then the copies outside the target are deleted. The own folder without other videos disappears whole (subtitles, NFO,
/// images), from a shared folder only the file and files next to it with the same name prefix.
pub async fn dedupe<H: FilesHost + ?Sized>(
    host: &H,
    roots: &[StorageRoot],
    group: &Group,
    target: Uuid,
    progress: &dyn Progress,
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let names: HashMap<Uuid, String> = roots.iter().map(|r| (r.id, r.name.clone())).collect();
    let root_name = |root: Uuid| names.get(&root).map_or("?", String::as_str);
    let label = |root: Uuid, path: &str| format!("{}: {path}", root_name(root));
    let unit = |f: &PartFile| (f.season, f.episode);
    // episode sizes on the target
    let mut kept: HashMap<(Option<u16>, Option<u16>), Vec<u64>> = HashMap::new();
    for part in group.parts.iter().filter(|p| p.root_id == target) {
        for file in &part.files {
            if let Some(size) = size_of(host, target, &file.rel_path).await {
                kept.entry(unit(file)).or_default().push(size);
            }
        }
    }
    if kept.is_empty() {
        return Err("the target storage holds no readable files of this title".into());
    }
    let others: Vec<&Part> = group.parts.iter().filter(|p| p.root_id != target).collect();
    for part in &others {
        if !roots.iter().any(|r| r.id == part.root_id && r.writable) {
            return Err(format!("{} is read-only", root_name(part.root_id)));
        }
        for file in &part.files {
            progress.current(&label(part.root_id, &file.rel_path));
            let same = size_of(host, part.root_id, &file.rel_path)
                .await
                .is_some_and(|size| kept.get(&unit(file)).is_some_and(|k| k.contains(&size)));
            if !same {
                return Err(format!(
                    "{}: no copy of the same size on {}, nothing deleted",
                    label(part.root_id, &file.rel_path),
                    root_name(target)
                ));
            }
        }
    }
    let mut out = Outcome::default();
    for part in others {
        for file in &part.files {
            if cancel.load(Ordering::Relaxed) {
                return Ok(out);
            }
            progress.current(&label(part.root_id, &file.rel_path));
            // in the own folder the accompanying files vanish with the folder, in a shared one only those with the
            // same name prefix
            let siblings = if part.own_folder {
                Vec::new()
            } else {
                sidecars(host, part.root_id, &file.rel_path).await
            };
            match host.delete(ID, part.root_id, &file.rel_path, false).await {
                Ok(()) => out.deleted += 1,
                Err(e) => {
                    out.errors
                        .push(format!("{}: {e}", label(part.root_id, &file.rel_path)));
                    continue;
                }
            }
            for path in siblings {
                if let Err(e) = host.delete(ID, part.root_id, &path, false).await {
                    out.errors
                        .push(format!("{}: {e}", label(part.root_id, &path)));
                }
            }
        }
        if part.own_folder
            && host.stat(part.root_id, &part.folder).await.is_ok()
            && !has_media(host, part.root_id, &part.folder).await
            && let Err(e) = delete_folder(host, part.root_id, &part.folder).await
        {
            out.errors.push(e);
        }
    }
    Ok(out)
}

/// Non-zero file size (`None` = missing or unknown).
async fn size_of<H: FilesHost + ?Sized>(host: &H, root: Uuid, path: &str) -> Option<u64> {
    host.stat(root, path)
        .await
        .ok()
        .and_then(|e| e.size)
        .filter(|s| *s > 0)
}

/// Files next to `path` with the same name prefix (`Film.cs.srt`, `Film.nfo`).
async fn sidecars<H: FilesHost + ?Sized>(host: &H, root: Uuid, path: &str) -> Vec<String> {
    let name = name_of(path);
    let base = stem(name);
    host.list(root, parent(path))
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|e| {
            !e.dir
                && e.name != name
                && e.name
                    .strip_prefix(base)
                    .is_some_and(|rest| rest.starts_with('.'))
        })
        .map(|e| e.path)
        .collect()
}

/// Merges all parts of the title into the folder of the largest part on storage `target`.
pub async fn merge<H: FilesHost + ?Sized>(
    host: &H,
    roots: &[StorageRoot],
    group: &Group,
    target: Uuid,
    progress: &dyn Progress,
    cancel: &AtomicBool,
) -> Result<Outcome, String> {
    let writable = |id: Uuid| roots.iter().any(|r| r.id == id && r.writable);
    let name = |id: Uuid| {
        roots
            .iter()
            .find(|r| r.id == id)
            .map_or_else(|| id.to_string(), |r| r.name.clone())
    };
    // parts are sorted from the largest: the first one on the target determines the target folder
    let Some(main) = group.parts.iter().find(|p| p.root_id == target) else {
        return Err("the target storage holds no files of this title".into());
    };
    if main.folder.is_empty() {
        return Err(format!(
            "{}: the title has no folder of its own on the target storage",
            name(target)
        ));
    }
    for part in &group.parts {
        if !writable(part.root_id) {
            return Err(format!("{} is read-only", name(part.root_id)));
        }
    }
    let mut merger = Merger {
        host,
        names: roots.iter().map(|r| (r.id, r.name.clone())).collect(),
        progress,
        cancel,
        out: Outcome::default(),
    };
    let dst = (target, main.folder.clone());
    for part in &group.parts {
        if merger.cancelled() {
            break;
        }
        if part.root_id == target && part.folder == main.folder {
            continue;
        }
        let nested = |a: &str, b: &str| b.starts_with(&format!("{a}/"));
        if part.root_id == target
            && (nested(&part.folder, &main.folder) || nested(&main.folder, &part.folder))
        {
            merger.out.errors.push(format!(
                "{}: {} is nested in {}",
                name(target),
                part.folder,
                main.folder
            ));
            continue;
        }
        let result = if part.own_folder {
            merger
                .merge_dir((part.root_id, part.folder.clone()), dst.clone())
                .await
        } else {
            merger.merge_files(part, dst.clone()).await
        };
        if let Err(e) = result {
            merger.out.errors.push(e);
            continue;
        }
        // no video is left in the title's own folder (only images, NFO, subtitles that are already in the
        // target): it is deleted whole with the leftovers
        if part.own_folder
            && !merger.cancelled()
            && merger.host.stat(part.root_id, &part.folder).await.is_ok()
            && !has_media(merger.host, part.root_id, &part.folder).await
        {
            match delete_folder(merger.host, part.root_id, &part.folder).await {
                Ok(()) => {
                    let prefix = format!("{}/", part.folder);
                    merger
                        .out
                        .skipped
                        .retain(|l| !(l.root_id == part.root_id && l.path.starts_with(&prefix)));
                }
                Err(e) => merger.out.errors.push(e),
            }
        }
    }
    Ok(merger.out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    use kinovna_plugin_sdk::{ExtError, ExtResult, FileEntry, async_trait};

    use super::*;

    /// In-memory disk: (storage, path) → folder?
    #[derive(Default)]
    struct Fake(
        Mutex<BTreeMap<(Uuid, String), bool>>,
        /// File sizes (otherwise unknown).
        Mutex<HashMap<(Uuid, String), u64>>,
    );

    fn entry(path: &str, dir: bool) -> FileEntry {
        FileEntry {
            name: name_of(path).into(),
            path: path.into(),
            dir,
            size: None,
            modified: None,
            library: None,
        }
    }

    #[async_trait]
    impl FilesHost for Fake {
        async fn roots(&self) -> ExtResult<Vec<StorageRoot>> {
            Ok(vec![])
        }
        async fn list(&self, root: Uuid, path: &str) -> ExtResult<Vec<FileEntry>> {
            let all = self.0.lock().unwrap();
            Ok(all
                .iter()
                .filter(|((r, p), _)| *r == root && parent(p) == path && !p.is_empty())
                .map(|((_, p), d)| entry(p, *d))
                .collect())
        }
        async fn stat(&self, root: Uuid, path: &str) -> ExtResult<FileEntry> {
            let all = self.0.lock().unwrap();
            let size = self
                .1
                .lock()
                .unwrap()
                .get(&(root, path.to_owned()))
                .copied();
            all.get(&(root, path.to_owned()))
                .map(|d| FileEntry {
                    size,
                    ..entry(path, *d)
                })
                .ok_or_else(|| ExtError::Invalid("missing".into()))
        }
        async fn mkdir(&self, _: &str, root: Uuid, path: &str) -> ExtResult<FileEntry> {
            self.0.lock().unwrap().insert((root, path.to_owned()), true);
            Ok(entry(path, true))
        }
        async fn move_to(&self, _: &str, from: FileTarget, to: FileTarget) -> ExtResult<FileEntry> {
            let mut all = self.0.lock().unwrap();
            assert!(
                !all.contains_key(&(to.root_id, to.path.clone())),
                "target exists"
            );
            let prefix = format!("{}/", from.path);
            let moved: Vec<_> = all
                .keys()
                .filter(|(r, p)| *r == from.root_id && (*p == from.path || p.starts_with(&prefix)))
                .cloned()
                .collect();
            for key in moved {
                let dir = all.remove(&key).unwrap();
                let rest = &key.1[from.path.len()..];
                all.insert((to.root_id, format!("{}{rest}", to.path)), dir);
            }
            Ok(entry(&to.path, false))
        }
        async fn delete(&self, _: &str, root: Uuid, path: &str, recursive: bool) -> ExtResult<()> {
            let prefix = format!("{path}/");
            self.0.lock().unwrap().retain(|(r, p), _| {
                !(*r == root && (p == path || (recursive && p.starts_with(&prefix))))
            });
            Ok(())
        }
    }

    struct Quiet;
    impl Progress for Quiet {
        fn current(&self, _: &str) {}
    }

    const A: Uuid = Uuid::from_u128(1);
    const B: Uuid = Uuid::from_u128(2);

    fn disk(items: &[(Uuid, &str, bool)]) -> Fake {
        let fake = Fake::default();
        for (r, p, d) in items {
            fake.0.lock().unwrap().insert((*r, (*p).to_owned()), *d);
        }
        fake
    }

    fn file(path: &str) -> PartFile {
        PartFile {
            file_id: Uuid::nil(),
            rel_path: path.into(),
            label: None,
            season: None,
            episode: None,
            size: None,
        }
    }

    fn roots() -> Vec<StorageRoot> {
        [A, B]
            .iter()
            .map(|id| StorageRoot {
                id: *id,
                name: id.to_string(),
                writable: true,
                path: String::new(),
            })
            .collect()
    }

    fn part(root: Uuid, folder: &str, own: bool, files: &[&str]) -> Part {
        Part {
            root_id: root,
            folder: folder.into(),
            own_folder: own,
            files: files.iter().map(|f| file(f)).collect(),
        }
    }

    fn movie_group(parts: Vec<Part>) -> Group {
        Group {
            key: Uuid::nil(),
            kind: "movie".into(),
            title: "Film".into(),
            year: None,
            target: A,
            unique_elsewhere: 0,
            duplicates: 1,
            parts,
        }
    }

    #[tokio::test]
    async fn dedupe_deletes_same_size_copies() {
        let host = disk(&[
            (A, "Movies", true),
            (A, "Movies/Film", true),
            (A, "Movies/Film/Film.mkv", false),
            (B, "Movies", true),
            (B, "Movies/Film", true),
            (B, "Movies/Film/Film.mkv", false),
            (B, "Movies/Film/Film.nfo", false),
            (B, "Movies/Other.mkv", false),
            (B, "Movies/Film2.mkv", false),
            (B, "Movies/Film2.cs.srt", false),
        ]);
        for (r, p) in [
            (A, "Movies/Film/Film.mkv"),
            (B, "Movies/Film/Film.mkv"),
            (B, "Movies/Film2.mkv"),
        ] {
            host.1.lock().unwrap().insert((r, p.into()), 1000);
        }
        let group = movie_group(vec![
            part(A, "Movies/Film", true, &["Movies/Film/Film.mkv"]),
            part(B, "Movies/Film", true, &["Movies/Film/Film.mkv"]),
            part(B, "Movies", false, &["Movies/Film2.mkv"]),
        ]);
        let out = dedupe(&host, &roots(), &group, A, &Quiet, &AtomicBool::new(false))
            .await
            .unwrap();
        assert_eq!(out.deleted, 2);
        assert!(out.errors.is_empty());
        let all = host.0.lock().unwrap();
        assert!(all.contains_key(&(A, "Movies/Film/Film.mkv".into())));
        // the own folder vanished whole, from the shared one only the movie and its subtitles
        assert!(!all.contains_key(&(B, "Movies/Film".into())));
        assert!(!all.contains_key(&(B, "Movies/Film/Film.nfo".into())));
        assert!(!all.contains_key(&(B, "Movies/Film2.cs.srt".into())));
        assert!(all.contains_key(&(B, "Movies/Other.mkv".into())));
    }

    #[tokio::test]
    async fn dedupe_deletes_nothing_when_sizes_differ() {
        let host = disk(&[
            (A, "Movies/Film/Film.mkv", false),
            (B, "Movies/Film/Film.mkv", false),
        ]);
        host.1
            .lock()
            .unwrap()
            .insert((A, "Movies/Film/Film.mkv".into()), 1000);
        host.1
            .lock()
            .unwrap()
            .insert((B, "Movies/Film/Film.mkv".into()), 999);
        let group = movie_group(vec![
            part(A, "Movies/Film", true, &["Movies/Film/Film.mkv"]),
            part(B, "Movies/Film", true, &["Movies/Film/Film.mkv"]),
        ]);
        let result = dedupe(&host, &roots(), &group, A, &Quiet, &AtomicBool::new(false)).await;
        assert!(result.is_err());
        assert_eq!(host.0.lock().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn merges_folders_without_overwriting() {
        let host = disk(&[
            (A, "Shows", true),
            (A, "Shows/X", true),
            (A, "Shows/X/Season 1", true),
            (A, "Shows/X/Season 1/e1.mkv", false),
            (B, "Shows", true),
            (B, "Shows/X2", true),
            (B, "Shows/X2/Season 1", true),
            (B, "Shows/X2/Season 1/e1.mkv", false),
            (B, "Shows/X2/Season 1/e2.mkv", false),
            (B, "Shows/X2/Season 2", true),
            (B, "Shows/X2/Season 2/e1.mkv", false),
            (B, "Shows/X2/poster.jpg", false),
        ]);
        let group = Group {
            key: Uuid::nil(),
            kind: "series".into(),
            title: "X".into(),
            year: None,
            parts: vec![
                Part {
                    root_id: A,
                    folder: "Shows/X".into(),
                    own_folder: true,
                    files: vec![file("Shows/X/Season 1/e1.mkv")],
                },
                Part {
                    root_id: B,
                    folder: "Shows/X2".into(),
                    own_folder: true,
                    files: vec![],
                },
            ],
            target: A,
            unique_elsewhere: 0,
            duplicates: 0,
        };
        let out = merge(&host, &roots(), &group, A, &Quiet, &AtomicBool::new(false))
            .await
            .unwrap();
        {
            let all = host.0.lock().unwrap();
            assert!(all.contains_key(&(A, "Shows/X/Season 1/e2.mkv".into())));
            assert!(all.contains_key(&(A, "Shows/X/Season 2/e1.mkv".into())));
            assert!(all.contains_key(&(A, "Shows/X/poster.jpg".into())));
            // the same name in the target stayed in place
            assert!(all.contains_key(&(B, "Shows/X2/Season 1/e1.mkv".into())));
            assert_eq!(out.skipped.len(), 1);
            assert_eq!(out.moved, 3);
            assert!(out.errors.is_empty());
        }
        // deleting a leftover also cleans up empty folders above it, but `Shows` stays
        delete_leftover(&host, &out.skipped[0]).await.unwrap();
        let all = host.0.lock().unwrap();
        assert!(
            !all.keys()
                .any(|(r, p)| *r == B && p.starts_with("Shows/X2"))
        );
        assert!(all.contains_key(&(B, "Shows".into())));
    }

    #[tokio::test]
    async fn source_folder_without_videos_is_deleted() {
        let host = disk(&[
            (A, "Shows", true),
            (A, "Shows/X", true),
            (A, "Shows/X/e1.mkv", false),
            (A, "Shows/X/folder.jpg", false),
            (B, "Shows", true),
            (B, "Shows/X", true),
            (B, "Shows/X/e2.mkv", false),
            (B, "Shows/X/folder.jpg", false),
        ]);
        let group = Group {
            key: Uuid::nil(),
            kind: "series".into(),
            title: "X".into(),
            year: None,
            parts: vec![
                Part {
                    root_id: A,
                    folder: "Shows/X".into(),
                    own_folder: true,
                    files: vec![file("Shows/X/e1.mkv")],
                },
                Part {
                    root_id: B,
                    folder: "Shows/X".into(),
                    own_folder: true,
                    files: vec![file("Shows/X/e2.mkv")],
                },
            ],
            target: A,
            unique_elsewhere: 1,
            duplicates: 0,
        };
        let out = merge(&host, &roots(), &group, A, &Quiet, &AtomicBool::new(false))
            .await
            .unwrap();
        let all = host.0.lock().unwrap();
        assert!(all.contains_key(&(A, "Shows/X/e2.mkv".into())));
        assert!(
            !all.keys().any(|(r, p)| *r == B && p.starts_with("Shows/X")),
            "junk folder deleted"
        );
        assert!(all.contains_key(&(B, "Shows".into())));
        assert!(out.skipped.is_empty());
        assert!(out.errors.is_empty());
    }

    #[test]
    fn videos_by_extension() {
        assert!(is_video("a.MKV"));
        assert!(is_video("b.m2ts"));
        assert!(!is_video("folder.jpg"));
        assert!(!is_video("mkv"));
    }

    #[tokio::test]
    async fn shared_folder_moves_only_title_files() {
        let host = disk(&[
            (A, "Movies", true),
            (A, "Movies/Film (2020)", true),
            (A, "Movies/Film (2020)/Film 4K.mkv", false),
            (B, "Movies", true),
            (B, "Movies/Film.mkv", false),
            (B, "Movies/Film.cs.srt", false),
            (B, "Movies/Other.mkv", false),
        ]);
        let group = Group {
            key: Uuid::nil(),
            kind: "movie".into(),
            title: "Film".into(),
            year: None,
            parts: vec![
                Part {
                    root_id: A,
                    folder: "Movies/Film (2020)".into(),
                    own_folder: true,
                    files: vec![file("Movies/Film (2020)/Film 4K.mkv")],
                },
                Part {
                    root_id: B,
                    folder: "Movies".into(),
                    own_folder: false,
                    files: vec![file("Movies/Film.mkv")],
                },
            ],
            target: A,
            unique_elsewhere: 0,
            duplicates: 0,
        };
        let out = merge(&host, &roots(), &group, A, &Quiet, &AtomicBool::new(false))
            .await
            .unwrap();
        let all = host.0.lock().unwrap();
        assert!(all.contains_key(&(A, "Movies/Film (2020)/Film.mkv".into())));
        assert!(all.contains_key(&(A, "Movies/Film (2020)/Film.cs.srt".into())));
        assert!(all.contains_key(&(B, "Movies/Other.mkv".into())));
        assert!(
            all.contains_key(&(B, "Movies".into())),
            "shared folder stays"
        );
        assert_eq!(out.moved, 2);
    }
}
