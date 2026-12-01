//! Identifiers for the Histra API: Histra's own ID (stored on a title after matching) and external IDs
//! (`tmdb`, `imdb`, `tvdb`); Histra tries them in the order histra → tmdb → imdb → tvdb.

use kinovna_extensions::ExtResult;
use kinovna_extensions::host::{ItemInfo, LibraryHost};
use kinovna_extensions::types::{ItemKind, ItemRef};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

/// Provider with Histra's own ID on a title.
pub const PROVIDER: &str = "histra";

/// External IDs of an item (`{ "histra": 59, "tmdb": "550", "imdb": "tt0137523" }`), `None` = Histra
/// ji nenajde.
pub fn ids(item: &ItemRef) -> Option<Value> {
    let mut out = Map::new();
    for ext in &item.external_ids {
        match ext.provider.as_str() {
            PROVIDER => {
                let id = ext
                    .id
                    .parse::<i64>()
                    .map_or_else(|_| json!(ext.id), |n| json!(n));
                out.insert(PROVIDER.into(), id);
            }
            "tmdb" | "imdb" | "tvdb" => {
                out.insert(ext.provider.clone(), Value::String(ext.id.clone()));
            }
            _ => {}
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Body for scrobble and watched: a movie, episode, season or a whole series.
pub fn target(info: &ItemInfo) -> Option<Value> {
    let item = &info.item;
    match item.kind {
        ItemKind::Movie => Some(json!({ "movie": ids(item)? })),
        ItemKind::Series => Some(json!({ "show": ids(item)? })),
        ItemKind::Season => Some(json!({
            "show": ids(info.series.as_ref()?)?,
            "season": item.season_number?,
        })),
        ItemKind::Episode => Some(json!({
            "show": ids(info.series.as_ref()?)?,
            "episode": { "season": item.season_number?, "number": item.episode_number? },
        })),
    }
}

/// External IDs from Histra responses (numbers and strings).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ExternalIds {
    /// Histra's own ID (from `media_id`/`show_id` responses).
    #[serde(default, deserialize_with = "string_or_number")]
    pub histra: Option<String>,
    #[serde(default, deserialize_with = "string_or_number")]
    pub tmdb: Option<String>,
    #[serde(default, deserialize_with = "string_or_number")]
    pub imdb: Option<String>,
}

fn string_or_number<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    })
}

/// Movie or series from the library by external IDs (TMDB, then IMDb).
pub async fn local(
    library: &dyn LibraryHost,
    kind: ItemKind,
    ids: &ExternalIds,
) -> ExtResult<Option<Uuid>> {
    if let Some(histra) = &ids.histra
        && let Some(id) = library.find(kind, PROVIDER, histra).await?
    {
        return Ok(Some(id));
    }
    let mut found = None;
    if let Some(tmdb) = &ids.tmdb {
        found = library.find(kind, "tmdb", tmdb).await?;
    }
    if found.is_none()
        && let Some(imdb) = &ids.imdb
    {
        found = library.find(kind, "imdb", imdb).await?;
    }
    // matched via TMDB/IMDb: Histra's ID is stored on the title and used first next time
    if let (Some(item), Some(histra)) = (found, &ids.histra)
        && let Err(err) = library
            .set_external_id(PROVIDER, item, PROVIDER, Some(histra))
            .await
    {
        tracing::warn!(%item, error = %err, "cannot store histra id");
    }
    Ok(found)
}

/// External IDs from a response supplemented with Histra's own ID.
pub fn with_histra(ids: &ExternalIds, histra: Option<i64>) -> ExternalIds {
    ExternalIds {
        histra: ids.histra.clone().or(histra.map(|h| h.to_string())),
        ..ids.clone()
    }
}

#[cfg(test)]
mod tests {
    use kinovna_extensions::types::ExternalId;

    use super::*;

    fn item(
        kind: ItemKind,
        ids: &[(&str, &str)],
        season: Option<u16>,
        episode: Option<u16>,
    ) -> ItemRef {
        ItemRef {
            id: Uuid::nil(),
            kind,
            title: "x".into(),
            year: None,
            season_number: season,
            episode_number: episode,
            external_ids: ids
                .iter()
                .map(|(p, i)| ExternalId {
                    provider: (*p).into(),
                    kind,
                    id: (*i).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn targets_for_all_kinds() {
        let movie = ItemInfo {
            item: item(
                ItemKind::Movie,
                &[("tmdb", "550"), ("imdb", "tt0137523")],
                None,
                None,
            ),
            series: None,
            duration_ms: None,
        };
        assert_eq!(
            target(&movie).unwrap(),
            json!({ "movie": { "tmdb": "550", "imdb": "tt0137523" } })
        );
        let show = item(ItemKind::Series, &[("tmdb", "1396")], None, None);
        let episode = ItemInfo {
            item: item(ItemKind::Episode, &[], Some(1), Some(2)),
            series: Some(show.clone()),
            duration_ms: None,
        };
        assert_eq!(
            target(&episode).unwrap(),
            json!({ "show": { "tmdb": "1396" }, "episode": { "season": 1, "number": 2 } })
        );
        let season = ItemInfo {
            item: item(ItemKind::Season, &[], Some(3), None),
            series: Some(show),
            duration_ms: None,
        };
        assert_eq!(
            target(&season).unwrap(),
            json!({ "show": { "tmdb": "1396" }, "season": 3 })
        );
        // without external IDs Histra will not find it
        let manual = ItemInfo {
            item: item(ItemKind::Movie, &[], None, None),
            series: None,
            duration_ms: None,
        };
        assert!(target(&manual).is_none());
    }

    #[test]
    fn external_ids_accept_numbers() {
        let ids: ExternalIds =
            serde_json::from_value(json!({ "tmdb": 550, "imdb": "tt1" })).unwrap();
        assert_eq!(ids.tmdb.as_deref(), Some("550"));
        assert_eq!(ids.imdb.as_deref(), Some("tt1"));
    }
}
