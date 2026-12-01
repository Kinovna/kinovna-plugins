//! Jellyfin API responses (only the fields the plugin needs).

use std::collections::HashMap;

use serde::Deserialize;
use time::OffsetDateTime;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct SystemInfo {
    #[serde(default)]
    pub server_name: String,
    #[serde(default)]
    pub version: String,
}

/// Knihovna (`/Library/VirtualFolders`).
#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct VirtualFolder {
    #[serde(default)]
    pub locations: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct User {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub policy: Option<UserPolicy>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserPolicy {
    #[serde(default)]
    pub is_disabled: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ItemsPage {
    #[serde(default)]
    pub items: Vec<Item>,
    #[serde(default)]
    pub total_record_count: usize,
}

/// Library item (`BaseItemDto`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Item {
    pub id: String,
    /// `Movie`, `Series`, `Episode`…
    #[serde(rename = "Type", default)]
    pub kind: String,
    #[serde(default)]
    pub path: Option<String>,
    /// `Tmdb`, `Imdb`, `Tvdb`... (letter case differs between servers, see [`Item::provider`]).
    #[serde(default)]
    pub provider_ids: HashMap<String, String>,
    #[serde(default)]
    pub series_id: Option<String>,
    /// Season number of the episode.
    #[serde(default)]
    pub parent_index_number: Option<u16>,
    /// Episode number.
    #[serde(default)]
    pub index_number: Option<u16>,
    /// Air date (`2018-09-05T00:00:00.0000000Z`): the episode is found by it even
    /// when Jellyfin numbers seasons differently than TMDB (per TVDB).
    #[serde(default)]
    pub premiere_date: Option<String>,
    /// When the item was added to Jellyfin (the "Recently added" ordering in Kinovna).
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub date_created: Option<time::OffsetDateTime>,
    #[serde(default)]
    pub media_sources: Vec<MediaSource>,
    #[serde(default)]
    pub user_data: Option<UserData>,
    // ---- metadata for the 1:1 copy ----
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub production_year: Option<u16>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub community_rating: Option<f32>,
    /// Duration in ticks (100 ns).
    #[serde(default)]
    pub run_time_ticks: Option<u64>,
    /// Last episode of a multi-episode file.
    #[serde(default)]
    pub index_number_end: Option<u16>,
    #[serde(default)]
    pub season_id: Option<String>,
    #[serde(default)]
    pub season_name: Option<String>,
    /// Image kind (`Primary`, `Logo`, `Thumb`...) → version tag.
    #[serde(default)]
    pub image_tags: HashMap<String, String>,
    #[serde(default)]
    pub backdrop_image_tags: Vec<String>,
    /// Changes whenever the item changes in Jellyfin (detects what changed since last time).
    #[serde(default)]
    pub etag: Option<String>,
}

impl Item {
    /// ID at a provider (`tmdb`, `imdb`, `tvdb`), regardless of key letter case.
    pub fn provider(&self, name: &str) -> Option<&str> {
        self.provider_ids
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.trim())
            .filter(|v| !v.is_empty())
    }

    /// Paths to the files of all versions (files only, not `.strm`/HTTP streams); without `MediaSources`
    /// the item path.
    pub fn file_paths(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .media_sources
            .iter()
            .filter(|s| {
                s.protocol
                    .as_deref()
                    .is_none_or(|p| p.eq_ignore_ascii_case("File"))
            })
            .filter_map(|s| s.path.as_deref())
            .collect();
        if out.is_empty()
            && let Some(path) = self.path.as_deref()
        {
            out.push(path);
        }
        out.sort_unstable();
        out.dedup();
        out
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaSource {
    #[serde(default)]
    pub path: Option<String>,
    /// `File`, `Http`…
    #[serde(default)]
    pub protocol: Option<String>,
    #[serde(default)]
    pub container: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
    #[serde(default)]
    pub bitrate: Option<i64>,
    #[serde(default)]
    pub run_time_ticks: Option<u64>,
    #[serde(default)]
    pub media_streams: Vec<Stream>,
}

/// File track (`MediaStream`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct Stream {
    /// `Video`, `Audio`, `Subtitle`, `EmbeddedImage`…
    #[serde(rename = "Type", default)]
    pub kind: String,
    #[serde(default)]
    pub index: i32,
    #[serde(default)]
    pub codec: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub level: Option<f64>,
    #[serde(default)]
    pub bit_rate: Option<i64>,
    #[serde(default)]
    pub language: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_forced: bool,
    #[serde(default)]
    pub is_hearing_impaired: bool,
    /// Subtitles in a separate file (Kinovna finds them next to the video itself).
    #[serde(default)]
    pub is_external: bool,
    #[serde(default)]
    pub width: Option<i32>,
    #[serde(default)]
    pub height: Option<i32>,
    #[serde(default)]
    pub real_frame_rate: Option<f64>,
    #[serde(default)]
    pub average_frame_rate: Option<f64>,
    #[serde(default)]
    pub bit_depth: Option<i16>,
    #[serde(default)]
    pub pixel_format: Option<String>,
    #[serde(default)]
    pub is_interlaced: bool,
    #[serde(default)]
    pub color_primaries: Option<String>,
    #[serde(default)]
    pub color_transfer: Option<String>,
    #[serde(default)]
    pub color_space: Option<String>,
    /// `SDR`, `HDR10`, `HDR10Plus`, `HLG`, `DOVI`, `DOVIWithHDR10`…
    #[serde(default)]
    pub video_range_type: Option<String>,
    #[serde(default)]
    pub dv_profile: Option<i16>,
    #[serde(default)]
    pub dv_level: Option<i16>,
    #[serde(default)]
    pub dv_bl_signal_compatibility_id: Option<i16>,
    #[serde(default)]
    pub channels: Option<i16>,
    #[serde(default)]
    pub channel_layout: Option<String>,
    #[serde(default)]
    pub sample_rate: Option<i32>,
}

/// User watch state.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    /// Position in ticks (100 ns).
    #[serde(default)]
    pub playback_position_ticks: u64,
    #[serde(default, with = "time::serde::rfc3339::option")]
    pub last_played_date: Option<OffsetDateTime>,
}

impl UserData {
    pub fn position_ms(&self) -> u64 {
        self.playback_position_ticks / 10_000
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_items_page() {
        let page: ItemsPage = serde_json::from_str(
            r#"{"Items":[{"Id":"a1","Name":"Dune","Type":"Movie","Path":"/media/movies/Dune.mkv",
                "ProviderIds":{"Tmdb":"438631","imdb":"tt1160419"},
                "MediaSources":[{"Path":"/media/movies/Dune.mkv","Protocol":"File"},
                                {"Path":"/media/movies/Dune - 4K.mkv","Protocol":"File"},
                                {"Path":"http://x/y","Protocol":"Http"}],
                "UserData":{"PlaybackPositionTicks":12345678900,
                            "LastPlayedDate":"2026-10-01T20:15:00.0000000Z"}}],
               "TotalRecordCount":1,"StartIndex":0}"#,
        )
        .unwrap();
        let item = &page.items[0];
        assert_eq!(item.provider("tmdb"), Some("438631"));
        assert_eq!(item.provider("IMDB"), Some("tt1160419"));
        assert_eq!(
            item.file_paths(),
            vec!["/media/movies/Dune - 4K.mkv", "/media/movies/Dune.mkv"]
        );
        let data = item.user_data.as_ref().unwrap();
        assert_eq!(data.position_ms(), 1_234_567);
        assert!(data.last_played_date.is_some());
    }
}
