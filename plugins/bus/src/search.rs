//! The `search` service: searching releases.
//!
//! | metoda | cesta | |
//! |---|---|---|
//! | `GET` | `/bus/v1/search` | what the provider can do ([`ProviderInfo`]) |
//! | `POST` | `/bus/v1/search` | search ([`Query`]) → [`Results`] |

use serde::{Deserialize, Serialize};

use crate::download::Source;

/// Service name in [`crate::ApiInfo::services`].
pub const SERVICE: &str = "search";

/// What the provider can do.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProviderInfo {
    /// Human-readable name ("Indexers", "Webshare").
    pub name: String,
    /// Source kinds in the results ([`crate::download::kind`]).
    pub kinds: Vec<String>,
}

/// What is searched for.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Media {
    #[default]
    Any,
    Movie,
    Tv,
}

/// Dotaz.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Query {
    /// Search text (title, for a series without the episode number).
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub media: Media,
    /// `tt0133093`
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    /// Maximum results from one source.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Only these source kinds (empty = all).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kinds: Vec<String>,
}

/// Found release.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Release {
    pub title: String,
    /// What to send to the `download` service.
    pub source: Source,
    /// Source of the result (indexer name, "Webshare").
    pub indexer: String,
    /// B
    #[serde(default)]
    pub size: Option<u64>,
    /// Unix sekundy.
    #[serde(default)]
    pub published: Option<u64>,
    #[serde(default)]
    pub seeders: Option<u64>,
    #[serde(default)]
    pub peers: Option<u64>,
    /// Number of times downloaded.
    #[serde(default)]
    pub grabs: Option<u64>,
    /// Release page at the source.
    #[serde(default)]
    pub info_url: Option<String>,
    /// newznab category (2000 movies, 5000 series...).
    #[serde(default)]
    pub categories: Vec<u32>,
    #[serde(default)]
    pub imdb_id: Option<String>,
}

/// A source that did not respond (the other results are valid).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourceError {
    pub source: String,
    pub error: String,
}

/// Search results.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Results {
    pub releases: Vec<Release>,
    #[serde(default)]
    pub errors: Vec<SourceError>,
}
