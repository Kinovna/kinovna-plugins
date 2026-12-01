//! Copying files and folders. The host API has no copy, so the plugin does it itself on disk:
//! it verifies paths via `host.files` (the core's path check, writable target), then copies
//! in blocks with progress. Symbolic links are skipped (they do not lead out of storage), an unfinished
//! copy is deleted. A target that already exists gets a name with a suffix (`Film (copy).mkv`).

use std::path::{Path, PathBuf};

use kinovna_plugin_sdk::{ExtError, ExtResult, FileTarget, FilesHost, Host, StorageRoot};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Copy block size.
const CHUNK: usize = 4 * 1024 * 1024;

/// Verified copy: source and a free target on disk.
pub struct Plan {
    pub source: PathBuf,
    pub target: PathBuf,
    /// Target in storage (for the UI).
    pub to: FileTarget,
}

/// `a/b` without `..`, `.`, backslashes and drive letters (empty = storage root).
pub fn parts(path: &str) -> ExtResult<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .iter()
        .any(|p| *p == "." || *p == ".." || p.contains(['\\', ':']))
    {
        return Err(ExtError::Invalid(format!("invalid path: {path}")));
    }
    Ok(parts)
}

pub fn on_disk(root: &StorageRoot, parts: &[&str]) -> ExtResult<PathBuf> {
    if root.path.is_empty() {
        return Err(ExtError::Unavailable(
            "the storage root has no local path".into(),
        ));
    }
    let mut abs = PathBuf::from(&root.path);
    abs.extend(parts);
    Ok(abs)
}

/// A name that is not yet in the target folder: `Film.mkv` → `Film (copy).mkv`, `Film (copy 2).mkv`.
fn free_name(dir: &Path, name: &str, is_dir: bool, suffix: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !is_dir && !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (1..1000)
        .map(|n| {
            let tag = if n == 1 {
                suffix.to_owned()
            } else {
                format!("{suffix} {n}")
            };
            dir.join(format!("{stem} ({tag}){ext}"))
        })
        .find(|p| !p.exists())
        .unwrap_or(first)
}

/// Verifies the source and target folder and finds a free target name.
pub async fn plan(
    host: &Host,
    root_id: uuid::Uuid,
    path: &str,
    to_dir: &FileTarget,
    suffix: &str,
) -> ExtResult<Plan> {
    let roots = host.roots().await?;
    let find = |id| roots.iter().find(|r| r.id == id).ok_or(ExtError::NotFound);
    let (from_root, to_root) = (find(root_id)?, find(to_dir.root_id)?);
    if !to_root.writable {
        return Err(ExtError::Invalid(
            "the target storage root is read-only".into(),
        ));
    }
    let src_parts = parts(path)?;
    if src_parts.is_empty() {
        return Err(ExtError::Invalid("choose a file or folder".into()));
    }
    let dst_parts = parts(&to_dir.path)?;
    // existence and the storage boundary are verified by the core
    let entry = host.stat(root_id, &src_parts.join("/")).await?;
    if !dst_parts.is_empty() && !host.stat(to_dir.root_id, &dst_parts.join("/")).await?.dir {
        return Err(ExtError::Invalid("the target is not a folder".into()));
    }
    let src_rel = src_parts.join("/");
    let dst_rel = dst_parts.join("/");
    if entry.dir
        && root_id == to_dir.root_id
        && (dst_rel == src_rel || dst_rel.starts_with(&format!("{src_rel}/")))
    {
        return Err(ExtError::Invalid(
            "a folder cannot be copied into itself".into(),
        ));
    }
    let source = on_disk(from_root, &src_parts)?;
    let target_dir = on_disk(to_root, &dst_parts)?;
    let target = free_name(&target_dir, &entry.name, entry.dir, suffix);
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Plan {
        source,
        target,
        to: FileTarget {
            root_id: to_dir.root_id,
            path: if dst_rel.is_empty() {
                name
            } else {
                format!("{dst_rel}/{name}")
            },
        },
    })
}

/// Total size (files in a folder without symbolic links).
async fn size(path: &Path) -> std::io::Result<u64> {
    let meta = tokio::fs::symlink_metadata(path).await?;
    if meta.is_file() {
        return Ok(meta.len());
    }
    let mut total = 0;
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&dir).await?;
        while let Some(e) = entries.next_entry().await? {
            let m = tokio::fs::symlink_metadata(e.path()).await?;
            if m.is_dir() {
                stack.push(e.path());
            } else if m.is_file() {
                total += m.len();
            }
        }
    }
    Ok(total)
}

async fn copy_file(
    from: &Path,
    to: &Path,
    done: &mut u64,
    report: &(dyn Fn(u64) + Send + Sync),
) -> std::io::Result<()> {
    let mut input = tokio::fs::File::open(from).await?;
    let mut output = tokio::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .await?;
    let mut buf = vec![0u8; CHUNK];
    loop {
        let n = input.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        output.write_all(&buf[..n]).await?;
        *done += n as u64;
        report(*done);
    }
    output.flush().await?;
    // modification time as the original (sorting and library check)
    if let Ok(modified) = tokio::fs::metadata(from).await.and_then(|m| m.modified()) {
        let _ = output.into_std().await.set_modified(modified);
    }
    Ok(())
}

async fn copy_tree(
    from: &Path,
    to: &Path,
    done: &mut u64,
    report: &(dyn Fn(u64) + Send + Sync),
) -> std::io::Result<()> {
    let meta = tokio::fs::symlink_metadata(from).await?;
    if meta.is_file() {
        return copy_file(from, to, done, report).await;
    }
    tokio::fs::create_dir(to).await?;
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((src, dst)) = stack.pop() {
        let mut entries = tokio::fs::read_dir(&src).await?;
        while let Some(e) = entries.next_entry().await? {
            let m = tokio::fs::symlink_metadata(e.path()).await?;
            let target = dst.join(e.file_name());
            if m.is_dir() {
                tokio::fs::create_dir(&target).await?;
                stack.push((e.path(), target));
            } else if m.is_file() {
                copy_file(&e.path(), &target, done, report).await?;
            }
        }
    }
    Ok(())
}

/// Performs the copy; `progress` reports 0–1. On error the unfinished target is deleted.
pub async fn run(plan: &Plan, progress: &(dyn Fn(f64) + Send + Sync)) -> Result<(), String> {
    let total = size(&plan.source).await.map_err(|e| e.to_string())?.max(1);
    let report = |done: u64| progress(done as f64 / total as f64);
    let mut done = 0;
    if let Err(e) = copy_tree(&plan.source, &plan.target, &mut done, &report).await {
        let _ = if plan.target.is_dir() {
            tokio::fs::remove_dir_all(&plan.target).await
        } else {
            tokio::fs::remove_file(&plan.target).await
        };
        return Err(e.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_paths() {
        assert!(parts("a/../b").is_err());
        assert!(parts("a\\b").is_err());
        assert_eq!(parts("").unwrap(), Vec::<&str>::new());
        assert_eq!(parts("/a//b/").unwrap(), ["a", "b"]);
    }

    #[tokio::test]
    async fn copies_folder_with_free_names() {
        let base = std::env::temp_dir().join(format!("fm-copy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src = base.join("src");
        std::fs::create_dir_all(src.join("sub")).unwrap();
        std::fs::write(src.join("a.mkv"), vec![7u8; 10_000]).unwrap();
        std::fs::write(src.join("sub/b.srt"), b"1\n").unwrap();

        // same folder: the file gets a suffix
        assert_eq!(
            free_name(&src, "a.mkv", false, "kopie"),
            src.join("a (kopie).mkv")
        );
        assert_eq!(
            free_name(&base, "src", true, "copy"),
            base.join("src (copy)")
        );

        let plan = Plan {
            source: src.clone(),
            target: base.join("dst"),
            to: FileTarget {
                root_id: uuid::Uuid::nil(),
                path: "dst".into(),
            },
        };
        let last = std::sync::Mutex::new(0.0);
        run(&plan, &|p| *last.lock().unwrap() = p).await.unwrap();
        assert_eq!(std::fs::read(base.join("dst/a.mkv")).unwrap().len(), 10_000);
        assert_eq!(std::fs::read(base.join("dst/sub/b.srt")).unwrap(), b"1\n");
        assert!((*last.lock().unwrap() - 1.0_f64).abs() < 1e-9);
        let _ = std::fs::remove_dir_all(&base);
    }
}
