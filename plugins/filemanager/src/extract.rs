//! Extracting archives (ZIP, RAR, 7z, multi-part from the first part) with 7-Zip, see
//! [`kinovna_plugin_archive_kit`]. Extraction happens next to the archive: into a new folder named after the archive
//! (`Film.rar` → `Film/`, a taken name gets a suffix), or directly into its folder.
//! Paths are verified by the core (`host.files`), the archive must be in writable storage.

use std::path::{Path, PathBuf};

use kinovna_plugin_archive_kit as archive_kit;
use kinovna_plugin_sdk::{ExtError, ExtResult, FileTarget, FilesHost, Host};
use uuid::Uuid;

use crate::copy::{on_disk, parts};

/// Verified extraction.
pub struct Plan {
    pub archive: PathBuf,
    /// Target folder on disk.
    pub dest: PathBuf,
    /// The plugin creates the target folder (and deletes it on error).
    pub create: bool,
    /// Target in storage (for the UI).
    pub to: FileTarget,
}

/// Archive name without archive and part extensions (`Film.part01.rar` → `Film`, `x.tar.gz` → `x`).
pub fn stem(name: &str) -> &str {
    let lower = name.to_ascii_lowercase();
    let mut end = name.len();
    // numbered part (`.001`)
    if let Some(dot) = lower[..end].rfind('.')
        && lower[dot + 1..end].len() == 3
        && lower[dot + 1..end].chars().all(|c| c.is_ascii_digit())
    {
        end = dot;
    }
    for ext in [".zip", ".rar", ".7z", ".gz", ".tgz", ".xz", ".bz2", ".tar"] {
        if lower[..end].ends_with(ext) {
            end -= ext.len();
        }
    }
    // `.part01`
    if let Some(dot) = lower[..end].rfind(".part")
        && !lower[dot + 5..end].is_empty()
        && lower[dot + 5..end].chars().all(|c| c.is_ascii_digit())
    {
        end = dot;
    }
    let stem = name[..end].trim();
    if stem.is_empty() { name } else { stem }
}

/// A folder that does not exist yet: `Film`, `Film (2)`, `Film (3)`…
fn free_dir(parent: &Path, name: &str) -> PathBuf {
    (1..1000)
        .map(|n| {
            if n == 1 {
                parent.join(name)
            } else {
                parent.join(format!("{name} ({n})"))
            }
        })
        .find(|p| !p.exists())
        .unwrap_or_else(|| parent.join(name))
}

/// Verifies the archive and finds the target folder.
pub async fn plan(host: &Host, root_id: Uuid, path: &str, into_folder: bool) -> ExtResult<Plan> {
    let roots = host.roots().await?;
    let root = roots
        .iter()
        .find(|r| r.id == root_id)
        .ok_or(ExtError::NotFound)?;
    if !root.writable {
        return Err(ExtError::Invalid("the storage root is read-only".into()));
    }
    let src = parts(path)?;
    let Some((name, dir)) = src.split_last() else {
        return Err(ExtError::Invalid("choose an archive".into()));
    };
    let entry = host.stat(root_id, &src.join("/")).await?;
    if entry.dir {
        return Err(ExtError::Invalid("choose an archive, not a folder".into()));
    }
    let archive = on_disk(root, &src)?;
    let parent = on_disk(root, dir)?;
    let (dest, create) = if into_folder {
        (free_dir(&parent, stem(name)), true)
    } else {
        (parent, false)
    };
    let rel = dest
        .strip_prefix(&root.path)
        .map(|r| r.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    Ok(Plan {
        archive,
        dest,
        create,
        to: FileTarget {
            root_id,
            path: rel.trim_start_matches('/').to_owned(),
        },
    })
}

/// Extracts the archive; `progress` reports 0–1. A newly created folder is deleted on error.
pub async fn run(
    program: &Path,
    plan: &Plan,
    password: Option<&str>,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<(), String> {
    if plan.create {
        tokio::fs::create_dir(&plan.dest)
            .await
            .map_err(|e| e.to_string())?;
    }
    let result = archive_kit::extract(program, &plan.archive, &plan.dest, password, progress).await;
    if result.is_err() && plan.create {
        let _ = tokio::fs::remove_dir_all(&plan.dest).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_archive_extensions() {
        assert_eq!(stem("Film.2024.1080p.rar"), "Film.2024.1080p");
        assert_eq!(stem("Film.part01.rar"), "Film");
        assert_eq!(stem("Film.7z.001"), "Film");
        assert_eq!(stem("Film.zip.001"), "Film");
        assert_eq!(stem("Balík.tar.gz"), "Balík");
        assert_eq!(stem("Seriál S01.ZIP"), "Seriál S01");
        assert_eq!(stem(".rar"), ".rar");
        assert_eq!(stem("Film.parts.rar"), "Film.parts");
    }
}
