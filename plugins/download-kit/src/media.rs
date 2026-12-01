//! Kinds of downloaded files and library folders (shared by Torrent and Usenet).

const VIDEO: &[&str] = &[
    "mkv", "mp4", "m4v", "avi", "ts", "m2ts", "mov", "wmv", "webm", "mpg", "mpeg",
];
const SUBTITLE: &[&str] = &["srt", "ass", "ssa", "sub", "idx", "vtt", "sup"];
const IMAGE: &[&str] = &["jpg", "jpeg", "png", "webp"];

/// File extension in lowercase (without the dot, empty = none).
fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}

/// Sample (`sample.mkv`, `Sample/...`, `...-sample.mkv`).
pub fn is_sample(path: &str) -> bool {
    path.to_ascii_lowercase().contains("sample")
}

/// Main video (without samples).
pub fn is_video(path: &str) -> bool {
    VIDEO.contains(&extension(path).as_str()) && !is_sample(path)
}

/// File that belongs in the library next to the video: subtitles and images (thumbnail, poster).
pub fn is_companion(path: &str) -> bool {
    let ext = extension(path);
    (SUBTITLE.contains(&ext.as_str()) || IMAGE.contains(&ext.as_str())) && !is_sample(path)
}

/// Season folder in a series library (`Season 01`, `Specials`, `Série 2`, `Řada 3`, `S01`).
pub fn is_season_folder(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    if lower == "specials" || lower == "speciály" {
        return true;
    }
    let number = [
        "season", "série", "serie", "řada", "rada", "sezóna", "sezona", "s",
    ]
    .iter()
    .find_map(|prefix| lower.strip_prefix(prefix))
    .map(str::trim_start);
    number.is_some_and(|n| !n.is_empty() && n.len() <= 3 && n.chars().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        assert!(is_video("Show.S01E03.1080p.mkv"));
        assert!(!is_video("Sample/show.mkv"));
        assert!(!is_video("show-sample.mkv"));
        assert!(!is_video("show.nfo"));
        assert!(is_companion("Show.S01E03-thumb.jpg"));
        assert!(is_companion("Show.S01E03.cs.srt"));
        assert!(!is_companion("Show.S01E03.nfo"));
    }

    #[test]
    fn season_folders() {
        for name in [
            "Season 01",
            "season 1",
            "Specials",
            "Série 2",
            "Řada 3",
            "S01",
            "Sezóna 4",
        ] {
            assert!(is_season_folder(name), "{name}");
        }
        for name in [
            "Downloads",
            "Shows",
            "12 12 12 (2026)",
            "Season",
            "Seasons 1-3",
            "Sample",
        ] {
            assert!(!is_season_folder(name), "{name}");
        }
    }
}
