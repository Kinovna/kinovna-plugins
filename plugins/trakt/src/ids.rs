//! Identifiers for the Trakt API: Trakt's numeric ID (stored on a title as the external ID `trakt`)
//! and external IDs (`tmdb`, `imdb`, `tvdb`), batches for write endpoints and keys for comparing
//! state in Kinovna and on Trakt.

use std::collections::BTreeMap;

use kinovna_extensions::ExtResult;
use kinovna_extensions::host::{ItemInfo, LibraryHost};
use kinovna_extensions::types::{ItemKind, ItemRef};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use uuid::Uuid;

use crate::ID;

/// Poskytovatel s ID Traktu u titulu.
pub const PROVIDER: &str = "trakt";

/// IDs from Trakt responses (`movie.ids`, `show.ids`, `episode.ids`).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct TraktIds {
    #[serde(default)]
    pub trakt: Option<u64>,
    #[serde(default)]
    pub imdb: Option<String>,
    #[serde(default)]
    pub tmdb: Option<u64>,
    #[serde(default)]
    pub tvdb: Option<u64>,
}

/// Movie or series in a response (`{ "title", "year", "ids" }`).
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Media {
    #[serde(default)]
    pub ids: TraktIds,
}

/// Episode in a response.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct Episode {
    pub season: Option<u16>,
    pub number: Option<u16>,
}

/// `{ "trakt": 1, "tmdb": 550, "imdb": "tt...", "tvdb": 1 }`, `None` = the title has no IDs.
pub fn ids(item: &ItemRef) -> Option<Value> {
    let mut out = Map::new();
    for ext in &item.external_ids {
        match ext.provider.as_str() {
            p @ (PROVIDER | "tmdb" | "tvdb") => {
                if let Ok(n) = ext.id.parse::<u64>() {
                    out.insert(p.into(), json!(n));
                }
            }
            "imdb" => {
                out.insert("imdb".into(), json!(ext.id));
            }
            _ => {}
        }
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// Scrobble body: a movie or an episode (series + season and number).
pub fn scrobble_target(info: &ItemInfo) -> Option<Map<String, Value>> {
    let item = &info.item;
    let mut out = Map::new();
    match item.kind {
        ItemKind::Movie => {
            out.insert("movie".into(), json!({ "ids": ids(item)? }));
        }
        ItemKind::Episode => {
            out.insert("show".into(), json!({ "ids": ids(info.series.as_ref()?)? }));
            out.insert(
                "episode".into(),
                json!({ "season": item.season_number?, "number": item.episode_number? }),
            );
        }
        _ => return None,
    }
    Some(out)
}

/// Batch for write endpoints (`sync/history`, `sync/watchlist`, list items...):
/// `{ "movies": [...], "shows": [{ "ids", "seasons": [{ "number", "episodes": [...] }] }] }`.
#[derive(Default)]
pub struct Batch {
    movies: Vec<Value>,
    /// series (by ID in the JSON) → (ID, season → episodes); empty seasons = the whole series
    shows: BTreeMap<String, (Value, BTreeMap<u16, Vec<Value>>)>,
    len: usize,
}

impl Batch {
    /// Adds a title (movie, series or episode). Returns `false` when Trakt does not recognize it.
    pub fn add(&mut self, info: &ItemInfo, watched_at: Option<OffsetDateTime>) -> bool {
        let item = &info.item;
        let at = watched_at.and_then(|t| t.format(&Rfc3339).ok());
        let added = match item.kind {
            ItemKind::Movie => ids(item).map(|ids| {
                let mut m = json!({ "ids": ids });
                if let Some(at) = &at {
                    m["watched_at"] = json!(at);
                }
                self.movies.push(m);
            }),
            ItemKind::Series => ids(item).map(|ids| {
                self.shows
                    .entry(ids.to_string())
                    .or_insert_with(|| (ids, BTreeMap::new()));
            }),
            ItemKind::Episode => (|| {
                let show = ids(info.series.as_ref()?)?;
                let (season, number) = (item.season_number?, item.episode_number?);
                let mut e = json!({ "number": number });
                if let Some(at) = &at {
                    e["watched_at"] = json!(at);
                }
                self.shows
                    .entry(show.to_string())
                    .or_insert_with(|| (show, BTreeMap::new()))
                    .1
                    .entry(season)
                    .or_default()
                    .push(e);
                Some(())
            })(),
            ItemKind::Season => None,
        };
        if added.is_some() {
            self.len += 1;
        }
        added.is_some()
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Request bodies with at most `size` movies and `size` series.
    pub fn bodies(self, size: usize) -> Vec<Value> {
        let shows: Vec<Value> = self
            .shows
            .into_values()
            .map(|(ids, seasons)| {
                let mut show = json!({ "ids": ids });
                if !seasons.is_empty() {
                    show["seasons"] = seasons
                        .into_iter()
                        .map(|(number, episodes)| json!({ "number": number, "episodes": episodes }))
                        .collect();
                }
                show
            })
            .collect();
        let count = self
            .movies
            .len()
            .div_ceil(size)
            .max(shows.len().div_ceil(size));
        (0..count)
            .map(|i| {
                let page = |v: &[Value]| -> Vec<Value> {
                    v.iter().skip(i * size).take(size).cloned().collect()
                };
                json!({ "movies": page(&self.movies), "shows": page(&shows) })
            })
            .collect()
    }
}

fn id_keys(prefix: &str, ids: &TraktIds) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(t) = ids.trakt {
        out.push(format!("{prefix}:trakt:{t}"));
    }
    if let Some(t) = ids.tmdb {
        out.push(format!("{prefix}:tmdb:{t}"));
    }
    if let Some(i) = &ids.imdb {
        out.push(format!("{prefix}:imdb:{i}"));
    }
    if let Some(t) = ids.tvdb {
        out.push(format!("{prefix}:tvdb:{t}"));
    }
    out
}

/// Title keys on Trakt (movie or an episode of a series) for comparison with the state in Kinovna.
pub fn remote_keys(ids: &TraktIds, episode: Option<(u16, u16)>) -> Vec<String> {
    match episode {
        None => id_keys("movie", ids),
        Some((s, e)) => id_keys("show", ids)
            .into_iter()
            .map(|k| format!("{k}:{s}:{e}"))
            .collect(),
    }
}

fn local_ids(item: &ItemRef) -> TraktIds {
    let mut out = TraktIds::default();
    for ext in &item.external_ids {
        match ext.provider.as_str() {
            PROVIDER => out.trakt = ext.id.parse().ok(),
            "tmdb" => out.tmdb = ext.id.parse().ok(),
            "tvdb" => out.tvdb = ext.id.parse().ok(),
            "imdb" => out.imdb = Some(ext.id.clone()),
            _ => {}
        }
    }
    out
}

/// Title keys from Kinovna (movie or episode) - same as `remote_keys`.
pub fn local_keys(info: &ItemInfo) -> Vec<String> {
    let item = &info.item;
    match item.kind {
        ItemKind::Movie => remote_keys(&local_ids(item), None),
        ItemKind::Episode => match (&info.series, item.season_number, item.episode_number) {
            (Some(series), Some(s), Some(e)) => remote_keys(&local_ids(series), Some((s, e))),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// Movie or series from the library by Trakt ID, TMDB, IMDb or TVDB. One matched via another ID
/// gets the Trakt ID, which is used first next time.
pub async fn local(
    library: &dyn LibraryHost,
    kind: ItemKind,
    ids: &TraktIds,
) -> ExtResult<Option<Uuid>> {
    let trakt = ids.trakt.map(|t| t.to_string());
    if let Some(trakt) = &trakt
        && let Some(id) = library.find(kind, PROVIDER, trakt).await?
    {
        return Ok(Some(id));
    }
    let mut found = None;
    let candidates = [
        ("tmdb", ids.tmdb.map(|t| t.to_string())),
        ("imdb", ids.imdb.clone()),
        ("tvdb", ids.tvdb.map(|t| t.to_string())),
    ];
    for (provider, id) in candidates {
        if found.is_none()
            && let Some(id) = id
        {
            found = library.find(kind, provider, &id).await?;
        }
    }
    if let (Some(item), Some(trakt)) = (found, &trakt)
        && let Err(err) = library
            .set_external_id(ID, item, PROVIDER, Some(trakt))
            .await
    {
        tracing::warn!(%item, error = %err, "cannot store trakt id");
    }
    Ok(found)
}

/// Episode from the library by the series on Trakt and the season and episode number.
pub async fn local_episode(
    library: &dyn LibraryHost,
    show: &TraktIds,
    season: u16,
    number: u16,
) -> ExtResult<Option<Uuid>> {
    match local(library, ItemKind::Series, show).await? {
        Some(series) => library.episode(series, season, number).await,
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use kinovna_extensions::types::ExternalId;

    use super::*;

    fn item(kind: ItemKind, ids: &[(&str, &str)], se: Option<(u16, u16)>) -> ItemRef {
        ItemRef {
            id: Uuid::nil(),
            kind,
            title: "x".into(),
            year: None,
            season_number: se.map(|s| s.0),
            episode_number: se.map(|s| s.1),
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

    fn info(item: ItemRef, series: Option<ItemRef>) -> ItemInfo {
        ItemInfo {
            item,
            series,
            duration_ms: None,
        }
    }

    #[test]
    fn ids_are_numbers_except_imdb() {
        let movie = item(
            ItemKind::Movie,
            &[
                ("tmdb", "550"),
                ("imdb", "tt0137523"),
                ("trakt", "432"),
                ("csfd", "1"),
            ],
            None,
        );
        assert_eq!(
            ids(&movie).unwrap(),
            json!({ "tmdb": 550, "imdb": "tt0137523", "trakt": 432 })
        );
        assert!(ids(&item(ItemKind::Movie, &[("csfd", "1")], None)).is_none());
    }

    #[test]
    fn scrobble_episode_uses_show_and_numbers() {
        let show = item(ItemKind::Series, &[("tvdb", "121361")], None);
        let ep = item(ItemKind::Episode, &[], Some((1, 2)));
        let body = scrobble_target(&info(ep, Some(show))).unwrap();
        assert_eq!(body["show"], json!({ "ids": { "tvdb": 121361 } }));
        assert_eq!(body["episode"], json!({ "season": 1, "number": 2 }));
    }

    #[test]
    fn batch_groups_episodes_by_show_and_season() {
        let show = item(ItemKind::Series, &[("tmdb", "1399")], None);
        let mut batch = Batch::default();
        for (s, e) in [(1, 1), (1, 2), (2, 1)] {
            let ep = item(ItemKind::Episode, &[], Some((s, e)));
            assert!(batch.add(&info(ep, Some(show.clone())), None));
        }
        assert!(batch.add(
            &info(item(ItemKind::Movie, &[("tmdb", "550")], None), None),
            None
        ));
        assert!(!batch.add(&info(item(ItemKind::Movie, &[], None), None), None));
        assert_eq!(batch.len(), 4);
        let bodies = batch.bodies(100);
        assert_eq!(bodies.len(), 1);
        assert_eq!(bodies[0]["movies"], json!([{ "ids": { "tmdb": 550 } }]));
        assert_eq!(
            bodies[0]["shows"],
            json!([{ "ids": { "tmdb": 1399 }, "seasons": [
                { "number": 1, "episodes": [{ "number": 1 }, { "number": 2 }] },
                { "number": 2, "episodes": [{ "number": 1 }] }
            ] }])
        );
    }

    #[test]
    fn local_and_remote_keys_match() {
        let show = item(ItemKind::Series, &[("tmdb", "1399")], None);
        let ep = info(item(ItemKind::Episode, &[], Some((1, 2))), Some(show));
        let remote = TraktIds {
            tmdb: Some(1399),
            trakt: Some(1390),
            ..Default::default()
        };
        let keys = remote_keys(&remote, Some((1, 2)));
        assert!(local_keys(&ep).iter().any(|k| keys.contains(k)));
    }
}
