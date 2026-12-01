//! Shared parts of Kinovna download plugins (Torrent, Usenet).
//!
//! - [`target`] (`server`): target folder in writable storage and paths within it.
//! - [`http`] (`http`): queue of file downloads over HTTP with resuming (hosting services).
//! - [`local_api`] (`server`), [`client`] (`client`): local API and calling it from the bus
//!   [`kinovna_plugin_bus`] (the `download` service is shared by all download plugins).

pub mod media;

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use kinovna_extensions::{ExtError, ExtResult};

pub use kinovna_plugin_bus::{API_FILE, ApiInfo, api_file};

/// Unix sekundy.
pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// Folder in the storage without `..`, `.`, backslashes and drives (empty = root).
pub fn safe_dir(path: &str) -> ExtResult<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    if parts
        .iter()
        .any(|p| *p == "." || *p == ".." || p.contains(['\\', ':']))
    {
        return Err(ExtError::Invalid(format!("invalid path: {path}")));
    }
    Ok(parts)
}

/// Folder or file name without separators and `..` (`Film: Díl 1` → `Film_ Díl 1`).
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if matches!(c, '/' | '\\' | ':' | '\0') {
                '_'
            } else {
                c
            }
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "download".into()
    } else {
        cleaned.into()
    }
}

/// Path `abs` relative to the storage root (`/` as the separator).
pub fn rel_in_root(root: &Path, abs: &Path) -> Option<String> {
    abs.strip_prefix(root)
        .ok()
        .map(|r| r.to_string_lossy().replace('\\', "/"))
}

/// Completion notification text in the user's language: `(title, text)`.
pub struct Finished<'a> {
    pub cs: (&'a str, &'a str),
    pub sk: (&'a str, &'a str),
    pub en: (&'a str, &'a str),
}

impl Finished<'_> {
    /// `{name}` in the text is replaced with the download name.
    pub fn text(&self, lang: Option<&str>, name: &str) -> (String, String) {
        let lang = lang.map(str::to_ascii_lowercase).unwrap_or_default();
        let (title, body) = if lang.starts_with("cs") || lang.starts_with("cz") {
            self.cs
        } else if lang.starts_with("sk") {
            self.sk
        } else {
            self.en
        };
        (title.to_owned(), body.replace("{name}", name))
    }
}

#[cfg(feature = "server")]
pub use kinovna_plugin_bus::local_api;
#[cfg(feature = "server")]
pub mod accounts;
#[cfg(feature = "server")]
pub mod target;

#[cfg(feature = "client")]
pub use kinovna_plugin_bus::client;

#[cfg(feature = "http")]
pub mod http;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unsafe_dirs() {
        assert!(safe_dir("a/../b").is_err());
        assert!(safe_dir("C:/x").is_err());
        assert_eq!(
            safe_dir("/Downloads//Filmy/").unwrap(),
            vec!["Downloads", "Filmy"]
        );
        assert!(safe_dir("").unwrap().is_empty());
    }

    #[test]
    fn cleans_names() {
        assert_eq!(safe_name("../x"), "_x");
        assert_eq!(safe_name("Film: Díl 1"), "Film_ Díl 1");
        assert_eq!(safe_name(" .. "), "download");
    }

    #[test]
    fn finished_text_follows_language() {
        let f = Finished {
            cs: ("Staženo", "{name} je stažený."),
            sk: ("Stiahnuté", "{name}"),
            en: ("Done", "{name}"),
        };
        assert_eq!(
            f.text(Some("cs"), "X"),
            ("Staženo".into(), "X je stažený.".into())
        );
        assert_eq!(f.text(Some("sk-SK"), "X").0, "Stiahnuté");
        assert_eq!(f.text(None, "X").0, "Done");
    }
}
