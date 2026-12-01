//! The `tracks` service: editing the tracks of media files (e.g. Media editor with MKVToolNix).
//!
//! | metoda | cesta | |
//! |---|---|---|
//! | `POST` | `/bus/v1/tracks/strip` | remove subtitles (and audio) in other languages ([`StripRequest`]) → [`StripOutcome`] |
//!
//! Removing tracks creates a new file in the background (a provider job); the response arrives immediately
//! after the file is analyzed, with what will be removed.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Service name in [`crate::ApiInfo::services`].
pub const SERVICE: &str = "tracks";

/// Removal of embedded subtitles that are not in `keep_subtitles`, and with `keep_audio` also audio
/// tracks in other languages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StripRequest {
    pub root_id: Uuid,
    /// Path of the file in the storage.
    pub path: String,
    /// Subtitle languages to keep: ISO 639-1 (`cs`) or 639-2 (`cze`, `ces`).
    /// Subtitles without a language (`und`) always stay.
    pub keep_subtitles: Vec<String>,
    /// Audio languages to keep (same codes); `None` = audio is left unchanged. Audio without a language
    /// always stays, and if no audio track would remain, all audio is kept.
    #[serde(default)]
    pub keep_audio: Option<Vec<String>>,
    /// Who is asking (plugin ID), for the provider's log.
    #[serde(default)]
    pub origin: Option<String>,
}

/// Track to be removed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StrippedTrack {
    pub id: u32,
    /// Druh stopy (`subtitles`, `audio`).
    #[serde(default)]
    pub kind: String,
    /// Jazyk stopy (ISO 639-2, `ger`).
    pub language: String,
    #[serde(default)]
    pub name: String,
}

/// Result: what will be removed and the job creating the new file (`None` = nothing to remove).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StripOutcome {
    pub removed: Vec<StrippedTrack>,
    #[serde(default)]
    pub job: Option<u64>,
}
