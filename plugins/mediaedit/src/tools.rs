//! MKVToolNix: locating (system, otherwise the plugin data folder) and installation on request.
//!
//! Installation works without admin rights: on Linux (x86_64) the official AppImage from mkvtoolnix.download,
//! verified by SHA-1 from the `.zsync` file, is extracted (`--appimage-extract`, without FUSE) into
//! `tools/mkvtoolnix` in the data folder and the tools run with its libraries (`LD_LIBRARY_PATH`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::Serialize;
use sha1::{Digest, Sha1};
use tokio::process::Command;

use crate::jobs::Cancel;

const RELEASES: &str = "https://mkvtoolnix.download/latest-release.xml";
const APPIMAGE: &str = "https://mkvtoolnix.download/appimage";
/// Downloads page (where automatic installation is not available, e.g. Windows).
pub const DOWNLOAD_PAGE: &str = "https://mkvtoolnix.download/downloads.html";

/// Runnable tool (for an extracted AppImage with its own libraries).
#[derive(Debug, Clone)]
pub struct Tool {
    program: PathBuf,
    lib: Option<PathBuf>,
}

impl Tool {
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(&self.program);
        if let Some(lib) = &self.lib {
            cmd.env("LD_LIBRARY_PATH", lib);
        }
        cmd.kill_on_drop(true);
        cmd
    }
}

/// Tools found.
#[derive(Debug, Clone, Default)]
pub struct Toolset {
    pub mkvmerge: Option<Tool>,
    pub mkvpropedit: Option<Tool>,
    pub mkvextract: Option<Tool>,
    pub version: Option<String>,
    /// `system` or `plugin`.
    pub source: Option<&'static str>,
}

impl Toolset {
    pub fn complete(&self) -> bool {
        self.mkvmerge.is_some() && self.mkvpropedit.is_some() && self.mkvextract.is_some()
    }
}

/// State for the UI.
#[derive(Debug, Serialize)]
pub struct ToolsStatus {
    pub installed: bool,
    pub version: Option<String>,
    pub source: Option<&'static str>,
    pub missing: Vec<&'static str>,
    /// The plugin can download and install the tools itself (Linux x86_64).
    pub can_install: bool,
    pub download_page: &'static str,
}

impl From<&Toolset> for ToolsStatus {
    fn from(t: &Toolset) -> Self {
        let missing = [
            ("mkvmerge", t.mkvmerge.is_none()),
            ("mkvpropedit", t.mkvpropedit.is_none()),
            ("mkvextract", t.mkvextract.is_none()),
        ]
        .into_iter()
        .filter_map(|(n, m)| m.then_some(n))
        .collect();
        ToolsStatus {
            installed: t.complete(),
            version: t.version.clone(),
            source: t.source,
            missing,
            can_install: can_install(),
            download_page: DOWNLOAD_PAGE,
        }
    }
}

pub fn can_install() -> bool {
    cfg!(all(target_os = "linux", target_arch = "x86_64"))
}

fn tools_dir(data: &Path) -> PathBuf {
    data.join("tools")
}

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Tool in the system (PATH, on Windows also the usual install folder).
fn system(name: &str) -> Option<Tool> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).collect())
        .unwrap_or_default();
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(base) = std::env::var_os(var) {
                dirs.push(PathBuf::from(base).join("MKVToolNix"));
            }
        }
    }
    dirs.into_iter()
        .map(|d| d.join(exe(name)))
        .find(|p| p.is_file())
        .map(|program| Tool { program, lib: None })
}

/// Tool from the extracted AppImage in the data folder.
fn bundled(data: &Path, name: &str) -> Option<Tool> {
    let root = tools_dir(data)
        .join("mkvtoolnix")
        .join("squashfs-root")
        .join("usr");
    let program = root.join("bin").join(name);
    program.is_file().then(|| Tool {
        program,
        lib: Some(root.join("lib")),
    })
}

/// Finds the tools: the whole set from the system, otherwise from the plugin data folder.
pub async fn detect(data: &Path) -> Toolset {
    let names = ["mkvmerge", "mkvpropedit", "mkvextract"];
    let from_system: Vec<Option<Tool>> = names.iter().map(|n| system(n)).collect();
    let (tools, source) = if from_system.iter().all(Option::is_some) {
        (from_system, "system")
    } else {
        (names.iter().map(|n| bundled(data, n)).collect(), "plugin")
    };
    let mut set = Toolset {
        mkvmerge: tools[0].clone(),
        mkvpropedit: tools[1].clone(),
        mkvextract: tools[2].clone(),
        version: None,
        source: None,
    };
    if let Some(merge) = &set.mkvmerge {
        set.version = version(merge).await;
        // a tool that cannot be run (missing libraries) counts as absent
        if set.version.is_none() {
            return Toolset::default();
        }
        set.source = Some(source);
    }
    set
}

/// `mkvmerge v103.0 ('…') 64-bit` → `103.0`.
async fn version(tool: &Tool) -> Option<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(15),
        tool.command().arg("--version").output(),
    )
    .await
    .ok()?
    .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let first = text.lines().next()?.to_owned();
    Some(
        first
            .split_whitespace()
            .find_map(|w| w.strip_prefix('v'))
            .map_or(first.clone(), str::to_owned),
    )
}

/// Verze z `latest-release.xml` (`<latest-source>…<version>103.0</version>`).
fn latest_version(xml: &str) -> Option<String> {
    let source = &xml[xml.find("<latest-source>")?..];
    let start = source.find("<version>")? + "<version>".len();
    let end = start + source[start..].find("</version>")?;
    let v = source[start..end].trim();
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| v.to_owned())
}

/// SHA-1 of the whole file from the `.zsync` header (`SHA-1: ...`).
fn zsync_sha1(head: &[u8]) -> Option<String> {
    String::from_utf8_lossy(head)
        .lines()
        .take_while(|l| !l.is_empty())
        .find_map(|l| l.strip_prefix("SHA-1:"))
        .map(|s| s.trim().to_lowercase())
        .filter(|s| s.len() == 40)
}

/// Downloads and installs the latest MKVToolNix into the data folder. Reports progress 0-1 via `progress`.
pub async fn install(
    data: &Path,
    progress: &(dyn Fn(f64, &str) + Send + Sync),
    cancel: &Cancel,
) -> Result<String, String> {
    if !can_install() {
        return Err(format!(
            "automatic installation is available on Linux x86_64 only; install MKVToolNix from {DOWNLOAD_PAGE}"
        ));
    }
    let http = reqwest::Client::builder()
        .user_agent(concat!("Kinovna-mediaedit/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .build()
        .map_err(|e| e.to_string())?;
    let get = |url: String| {
        let http = http.clone();
        async move {
            http.get(&url)
                .send()
                .await
                .and_then(reqwest::Response::error_for_status)
                .map_err(|e| format!("{url}: {e}"))
        }
    };

    progress(0.0, "release");
    let xml = get(RELEASES.into())
        .await?
        .text()
        .await
        .map_err(|e| e.to_string())?;
    let version = latest_version(&xml).ok_or("cannot read the latest MKVToolNix version")?;
    let file = format!("MKVToolNix_GUI-{version}-x86_64.AppImage");
    let url = format!("{APPIMAGE}/{file}");
    let zsync = get(format!("{url}.zsync"))
        .await?
        .bytes()
        .await
        .map_err(|e| e.to_string())?;
    let expected = zsync_sha1(&zsync).ok_or("the release has no SHA-1 checksum")?;

    let dir = tools_dir(data);
    let staging = dir.join("mkvtoolnix.new");
    let _ = tokio::fs::remove_dir_all(&staging).await;
    tokio::fs::create_dir_all(&staging)
        .await
        .map_err(|e| e.to_string())?;
    let image = staging.join(&file);

    // download with progress and a checksum
    let mut response = get(url).await?;
    let total = response.content_length().unwrap_or(0);
    let mut out = tokio::fs::File::create(&image)
        .await
        .map_err(|e| e.to_string())?;
    let mut hasher = Sha1::new();
    let mut done: u64 = 0;
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        if cancel.is_cancelled() {
            drop(out);
            let _ = tokio::fs::remove_dir_all(&staging).await;
            return Err("cancelled".into());
        }
        hasher.update(&chunk);
        tokio::io::AsyncWriteExt::write_all(&mut out, &chunk)
            .await
            .map_err(|e| e.to_string())?;
        done += chunk.len() as u64;
        if total > 0 {
            progress(0.9 * done as f64 / total as f64, "download");
        }
    }
    tokio::io::AsyncWriteExt::flush(&mut out)
        .await
        .map_err(|e| e.to_string())?;
    drop(out);
    let actual = hex::encode(hasher.finalize());
    if actual != expected {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(format!("checksum mismatch ({actual} ≠ {expected})"));
    }

    // extracting the AppImage (without FUSE)
    progress(0.92, "extract");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&image, std::fs::Permissions::from_mode(0o755))
            .await
            .map_err(|e| e.to_string())?;
    }
    let extracted = Command::new(&image)
        .arg("--appimage-extract")
        .current_dir(&staging)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("cannot run the AppImage: {e}"))?;
    let _ = tokio::fs::remove_file(&image).await;
    if !extracted.status.success() || !staging.join("squashfs-root").is_dir() {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(format!(
            "extracting the AppImage failed: {}",
            String::from_utf8_lossy(&extracted.stderr).trim()
        ));
    }

    // the new version replaces the old, then verifying that the tools can be run
    let target = dir.join("mkvtoolnix");
    let _ = tokio::fs::remove_dir_all(&target).await;
    tokio::fs::rename(&staging, &target)
        .await
        .map_err(|e| e.to_string())?;
    progress(0.98, "verify");
    if !detect(data).await.complete() {
        return Err(
            "MKVToolNix was installed but its tools cannot be started on this server".into(),
        );
    }
    Ok(version)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_release_version() {
        let xml = "<mkvtoolnix-releases><latest-source><source-code-url>x</source-code-url><version>103.0</version></latest-source><latest-windows-pre><version></version></latest-windows-pre></mkvtoolnix-releases>";
        assert_eq!(latest_version(xml).as_deref(), Some("103.0"));
        assert_eq!(latest_version("<x/>"), None);
    }

    #[test]
    fn reads_zsync_checksum() {
        let head = b"zsync: 0.6.2\nFilename: a\nSHA-1: 0123456789ABCDEF0123456789abcdef01234567\n\n\x00\x01binary";
        assert_eq!(
            zsync_sha1(head).as_deref(),
            Some("0123456789abcdef0123456789abcdef01234567")
        );
        assert_eq!(zsync_sha1(b"zsync: 1\n\nSHA-1: x"), None);
    }
}
