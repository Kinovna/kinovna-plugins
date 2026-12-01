//! Archives in Kinovna plugins (Files, Usenet): 7-Zip extracts ZIP, RAR and 7z.
//!
//! 7-Zip does not have to be installed on the server: it is looked up in the plugin's tools folder (`tools/7zz`), in `PATH`
//! and on Windows in Program Files. The plugin can download the official 7-Zip for Linux itself
//! (HTTPS from 7-zip.org, no admin rights), see [`install`].

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use kinovna_extensions::{ExtError, ExtResult};
use serde::Serialize;
use tokio::io::AsyncReadExt;

pub const DOWNLOAD_PAGE: &str = "https://www.7-zip.org/download.html";
const SITE: &str = "https://www.7-zip.org/";
/// The 7-Zip archive for Linux is a few MB.
const MAX_ARCHIVE: usize = 20 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(120);
/// 7-Zip programs by priority: `7zz` (current 7-Zip), `7z` (7-Zip or p7zip), `7za`.
const NAMES: [&str; 3] = ["7zz", "7z", "7za"];

/// Plugin tools folder.
pub fn tools_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("tools")
}

/// 7-Zip state for the UI.
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// Program found (`7zz`, `/usr/bin/7z`…); `None` = archives are not extracted.
    pub found: Option<String>,
    /// The plugin can install it itself (Linux x86_64 / arm64).
    pub can_install: bool,
    /// Manual installation.
    pub download_page: &'static str,
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

/// 7-Zip: plugin tools folder, `PATH`, on Windows Program Files.
pub fn find(data_dir: &Path) -> Option<PathBuf> {
    let mut dirs = vec![tools_dir(data_dir)];
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    for name in NAMES {
        if let Some(found) = dirs.iter().map(|d| d.join(exe(name))).find(|p| p.is_file()) {
            return Some(found);
        }
    }
    if cfg!(windows) {
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"] {
            if let Some(dir) = std::env::var_os(var) {
                let path = PathBuf::from(dir).join("7-Zip").join("7z.exe");
                if path.is_file() {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Linux build of 7-Zip for this CPU (`linux-x64`, `linux-arm64`).
fn platform() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    match std::env::consts::ARCH {
        "x86_64" => Some("linux-x64"),
        "aarch64" => Some("linux-arm64"),
        _ => None,
    }
}

/// Jde 7-Zip nainstalovat automaticky?
pub fn can_install() -> bool {
    platform().is_some()
}

pub fn status(data_dir: &Path) -> Status {
    Status {
        found: find(data_dir).map(|p| p.to_string_lossy().into_owned()),
        can_install: can_install(),
        download_page: DOWNLOAD_PAGE,
    }
}

/// Link to the current archive (`a/7z2301-linux-x64.tar.xz`) from the downloads page.
fn archive_link(page: &str, platform: &str) -> Option<String> {
    let suffix = format!("-{platform}.tar.xz");
    page.match_indices(&suffix).find_map(|(end, _)| {
        let start = page[..end].rfind("a/7z")?;
        let name = &page[start..end + suffix.len()];
        name[4..name.len() - suffix.len()]
            .chars()
            .all(|c| c.is_ascii_digit())
            .then(|| name.to_owned())
    })
}

/// `7zz` z archivu `.tar.xz`.
fn unpack_7zz(archive: &[u8]) -> ExtResult<Vec<u8>> {
    let mut tar = Vec::new();
    lzma_rs::xz_decompress(&mut std::io::Cursor::new(archive), &mut tar)
        .map_err(|e| ExtError::Other(format!("invalid 7-Zip archive: {e}")))?;
    let mut entries = tar::Archive::new(std::io::Cursor::new(tar));
    for entry in entries
        .entries()
        .map_err(|e| ExtError::Other(e.to_string()))?
    {
        let mut entry = entry.map_err(|e| ExtError::Other(e.to_string()))?;
        let is_7zz = entry
            .path()
            .ok()
            .and_then(|p| p.file_name().map(|n| n == "7zz"))
            .unwrap_or(false);
        if is_7zz {
            let mut data = Vec::new();
            entry
                .read_to_end(&mut data)
                .map_err(|e| ExtError::Other(e.to_string()))?;
            return Ok(data);
        }
    }
    Err(ExtError::Other(
        "7zz is missing in the 7-Zip archive".into(),
    ))
}

/// Downloads the official 7-Zip for Linux (HTTPS from 7-zip.org) into `tools/7zz` and verifies it runs.
/// Returns the name of the downloaded archive (`7z2501-linux-x64.tar.xz`).
pub async fn install(data_dir: &Path) -> ExtResult<String> {
    let platform = platform().ok_or_else(|| {
        ExtError::Unavailable(format!(
            "automatic installation is not available here, install 7-Zip from {DOWNLOAD_PAGE}"
        ))
    })?;
    let client = reqwest::Client::builder()
        .timeout(TIMEOUT)
        .https_only(true)
        .build()
        .map_err(|e| ExtError::Other(e.to_string()))?;
    let unavailable =
        |e: reqwest::Error| ExtError::Unavailable(format!("cannot download 7-Zip: {e}"));
    let page = client
        .get(DOWNLOAD_PAGE)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(unavailable)?
        .text()
        .await
        .map_err(unavailable)?;
    let link = archive_link(&page, platform)
        .ok_or_else(|| ExtError::Unavailable("the 7-Zip download page has changed".into()))?;
    let archive = client
        .get(format!("{SITE}{link}"))
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(unavailable)?
        .bytes()
        .await
        .map_err(unavailable)?;
    if archive.len() > MAX_ARCHIVE {
        return Err(ExtError::Other("the 7-Zip archive is too big".into()));
    }
    let binary = tokio::task::spawn_blocking(move || unpack_7zz(&archive))
        .await
        .map_err(|e| ExtError::Other(e.to_string()))??;

    let dir = tools_dir(data_dir);
    tokio::fs::create_dir_all(&dir)
        .await
        .map_err(|e| ExtError::Other(e.to_string()))?;
    let tmp = dir.join("7zz.download");
    let target = dir.join("7zz");
    tokio::fs::write(&tmp, &binary)
        .await
        .map_err(|e| ExtError::Other(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tokio::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755))
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?;
    }
    // verification: the program runs and identifies itself as 7-Zip
    let output = tokio::process::Command::new(&tmp)
        .output()
        .await
        .map_err(|e| ExtError::Other(format!("downloaded 7-Zip does not run: {e}")))?;
    if !String::from_utf8_lossy(&output.stdout).contains("7-Zip") {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ExtError::Other("downloaded 7-Zip does not run".into()));
    }
    tokio::fs::rename(&tmp, &target)
        .await
        .map_err(|e| ExtError::Other(e.to_string()))?;
    Ok(link.trim_start_matches("a/").to_owned())
}

/// Last percentage in 7-Zip's progress output (`-bsp1`: " 45% 3 - Film.mkv", overwritten with `\r`/`\b`).
fn last_percent(text: &str) -> Option<u8> {
    text.match_indices('%')
        .filter_map(|(i, _)| {
            let digits: String = text[..i]
                .chars()
                .rev()
                .take_while(char::is_ascii_digit)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            digits.parse::<u8>().ok().filter(|p| *p <= 100)
        })
        .next_back()
}

/// 7-Zip error for humans: lines with `ERROR`/`Wrong password`, otherwise the end of the output.
fn error_text(stderr: &str, code: Option<i32>) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect();
    if lines
        .iter()
        .any(|l| l.contains("Wrong password") || l.contains("Can not open encrypted"))
    {
        return "wrong password".into();
    }
    let errors: Vec<&str> = lines
        .iter()
        .copied()
        .filter(|l| l.contains("ERROR") || l.contains("Error"))
        .collect();
    let picked = if errors.is_empty() {
        lines
            .iter()
            .rev()
            .take(3)
            .rev()
            .copied()
            .collect::<Vec<_>>()
    } else {
        errors.into_iter().take(3).collect()
    };
    if picked.is_empty() {
        format!("7-Zip failed (exit code {})", code.unwrap_or(-1))
    } else {
        picked.join("; ")
    }
}

/// Extracts `archive` into the existing folder `dest` (multi-part archive from the first part).
/// Empty password = archive without a password (7-Zip does not prompt for one, a password-protected archive fails).
/// Reports progress 0-1 via `progress`.
pub async fn extract(
    program: &Path,
    archive: &Path,
    dest: &Path,
    password: Option<&str>,
    progress: &(dyn Fn(f64) + Send + Sync),
) -> Result<(), String> {
    let mut child = tokio::process::Command::new(program)
        .arg("x")
        .arg("-y")
        .arg("-bso0")
        .arg("-bsp1")
        .arg("-bse2")
        .arg(format!("-p{}", password.unwrap_or_default()))
        .arg(format!("-o{}", dest.display()))
        .arg("--")
        .arg(archive)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("cannot run 7-Zip: {e}"))?;
    let mut stdout = child.stdout.take().ok_or("7-Zip has no output")?;
    let mut stderr = child.stderr.take().ok_or("7-Zip has no output")?;
    let errors = tokio::spawn(async move {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text).await;
        text
    });
    let mut buf = [0u8; 4096];
    loop {
        match stdout.read(&mut buf).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if let Some(p) = last_percent(&String::from_utf8_lossy(&buf[..n])) {
                    progress(f64::from(p) / 100.0);
                }
            }
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = errors.await.unwrap_or_default();
    if status.success() {
        progress(1.0);
        Ok(())
    } else {
        Err(error_text(&stderr, status.code()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_archive_link() {
        let page = r#"<a href="a/7z2501-x64.exe">x</a> <a href="a/7z2501-linux-arm64.tar.xz">arm</a>
            <a href="a/7z2501-linux-x64.tar.xz">Download</a> <a href="a/7z2301-linux-x64.tar.xz">old</a>"#;
        assert_eq!(
            archive_link(page, "linux-x64").as_deref(),
            Some("a/7z2501-linux-x64.tar.xz")
        );
        assert_eq!(
            archive_link(page, "linux-arm64").as_deref(),
            Some("a/7z2501-linux-arm64.tar.xz")
        );
        assert_eq!(archive_link("nothing", "linux-x64"), None);
    }

    #[test]
    fn tools_dir_is_in_the_data() {
        assert_eq!(tools_dir(Path::new("/d")), PathBuf::from("/d/tools"));
    }

    #[test]
    fn reads_progress() {
        assert_eq!(last_percent("  5% 1 - a.mkv\r 45% 3 - b.mkv"), Some(45));
        assert_eq!(last_percent("\u{8}\u{8}100%"), Some(100));
        assert_eq!(last_percent("nothing"), None);
    }

    #[test]
    fn explains_errors() {
        assert_eq!(
            error_text("ERROR: Wrong password : film.mkv\n", Some(2)),
            "wrong password"
        );
        assert_eq!(
            error_text(
                "\nERROR: x.rar\nOpen ERROR: Can not open the file as [rar] archive\n",
                Some(2)
            ),
            "ERROR: x.rar; Open ERROR: Can not open the file as [rar] archive"
        );
        assert_eq!(error_text("", Some(7)), "7-Zip failed (exit code 7)");
    }

    /// Real 7-Zip (if present on the machine): ZIP with a single file.
    #[tokio::test]
    async fn extracts_with_real_7zip() {
        let base = std::env::temp_dir().join(format!("archive-kit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("src")).unwrap();
        let Some(program) = find(&base) else {
            return;
        };
        std::fs::write(base.join("src/a.txt"), b"hello").unwrap();
        let archive = base.join("a.zip");
        let made = std::process::Command::new(&program)
            .arg("a")
            .arg("-bso0")
            .arg(&archive)
            .arg(base.join("src/a.txt"))
            .status()
            .unwrap();
        assert!(made.success());
        std::fs::create_dir_all(base.join("out")).unwrap();
        let last = std::sync::Mutex::new(0.0);
        extract(&program, &archive, &base.join("out"), None, &|p| {
            *last.lock().unwrap() = p;
        })
        .await
        .unwrap();
        assert_eq!(std::fs::read(base.join("out/a.txt")).unwrap(), b"hello");
        assert!((*last.lock().unwrap() - 1.0_f64).abs() < 1e-9);
        let broken = base.join("broken.zip");
        std::fs::write(&broken, b"not a zip").unwrap();
        assert!(
            extract(&program, &broken, &base.join("out"), None, &|_| {})
                .await
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&base);
    }
}
