//! Download target folder in writable Kinovna storage.

use std::path::PathBuf;

use kinovna_plugin_sdk::{ExtError, ExtResult, FilesHost, Host};
use uuid::Uuid;

use crate::safe_dir;

/// Verified target folder.
pub struct Resolved {
    /// Storage root on the server disk.
    pub root: PathBuf,
    /// Folder in the storage (relative, `/` as the separator; empty = root).
    pub rel: String,
    /// Folder on disk.
    pub dir: PathBuf,
}

/// Verifies that the storage is writable and has a server path and that the folder exists.
pub async fn resolve(host: &Host, root_id: Uuid, path: &str) -> ExtResult<Resolved> {
    let roots = host.roots().await?;
    let root = roots
        .iter()
        .find(|r| r.id == root_id)
        .ok_or_else(|| ExtError::Invalid("unknown storage root".into()))?;
    if !root.writable {
        return Err(ExtError::Invalid("the storage root is read-only".into()));
    }
    if root.path.is_empty() {
        return Err(ExtError::Unavailable(
            "the storage root has no local path on the server".into(),
        ));
    }
    let parts = safe_dir(path)?;
    let rel = parts.join("/");
    if !rel.is_empty() {
        let entry = match host.stat(root_id, &rel).await {
            Err(ExtError::NotFound) => {
                return Err(ExtError::Invalid(format!("folder {rel} does not exist")));
            }
            other => other?,
        };
        if !entry.dir {
            return Err(ExtError::Invalid("the target is not a folder".into()));
        }
    }
    let mut dir = PathBuf::from(&root.path);
    dir.extend(&parts);
    Ok(Resolved {
        root: PathBuf::from(&root.path),
        rel,
        dir,
    })
}
