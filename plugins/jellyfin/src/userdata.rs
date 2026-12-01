//! Watch state from Jellyfin to Kinovna (one direction) for matched users:
//! - **watched**: each run compares everything played in Jellyfin with what is watched in Kinovna
//!   and marks the missing (also titles that were not yet in Kinovna during an earlier run); an unmark
//!   in Kinovna after playing in Jellyfin is not overwritten. Time = last play
//!   in Jellyfin (orders "Next episode");
//! - **positions**: partially watched in Jellyfin, if newer than in Kinovna and the title is not
//!   watched here; time = last play in Jellyfin (orders "Continue watching");
//! - **favorites**: movies and series favorited in Jellyfin are added to Favorites; removal
//!   in Jellyfin removes only those added by the plugin.
//!
//! Items are matched by the import (Jellyfin ID → Kinovna item), otherwise by TMDB, IMDb
//! and TVDB ID (for episodes series + season and number).

use std::collections::{HashMap, HashSet};

use kinovna_extensions::ExtResult;
use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::lists::{ListKind, ListSpec, ListsHost};
use kinovna_extensions::types::ItemKind;
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::client::{Conn, Query};
use crate::model::{Item, User};
use crate::state::{self, Known};
use crate::{FAVORITES, ID, Jellyfin, PROGRESS, WATCHED};

/// Providers for matching by external IDs (in order of reliability).
const PROVIDERS: [&str; 3] = ["tmdb", "imdb", "tvdb"];

#[derive(Debug, Default, Serialize)]
pub struct UserCounts {
    pub users: usize,
    pub watched: usize,
    pub positions: usize,
    pub favorites_added: usize,
    pub favorites_removed: usize,
    /// Jellyfin items that are not in Kinovna.
    pub not_found: usize,
    pub failed: usize,
}

/// Matching Jellyfin items with the Kinovna library.
struct Resolver<'a> {
    library: &'a dyn LibraryHost,
    known: &'a Known,
    series: &'a HashMap<String, Item>,
}

impl Resolver<'_> {
    async fn by_ids(&self, kind: ItemKind, item: &Item) -> ExtResult<Option<Uuid>> {
        for provider in PROVIDERS {
            if let Some(id) = item.provider(provider)
                && let Some(found) = self.library.find(kind, provider, id).await?
            {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }

    async fn resolve(&self, item: &Item) -> ExtResult<Option<Uuid>> {
        if let Some(id) = self.known.items.get(&item.id) {
            return Ok(Some(*id));
        }
        match item.kind.as_str() {
            "Movie" => self.by_ids(ItemKind::Movie, item).await,
            "Series" => self.by_ids(ItemKind::Series, item).await,
            "Episode" => {
                let (Some(series_id), Some(season), Some(number)) =
                    (&item.series_id, item.parent_index_number, item.index_number)
                else {
                    return Ok(None);
                };
                let show = match self.known.items.get(series_id) {
                    Some(id) => Some(*id),
                    None => match self.series.get(series_id) {
                        Some(s) => self.by_ids(ItemKind::Series, s).await?,
                        None => None,
                    },
                };
                match show {
                    Some(show) => self.library.episode(show, season, number).await,
                    None => Ok(None),
                }
            }
            _ => Ok(None),
        }
    }
}

/// Enabled areas (server setting).
pub struct Areas {
    pub watched: bool,
    pub progress: bool,
    pub favorites: bool,
}

impl Areas {
    pub async fn load(j: &Jellyfin) -> ExtResult<Self> {
        let flag = |key: &'static str| async move {
            Ok::<_, kinovna_extensions::ExtError>(
                j.host
                    .setting(key)
                    .await?
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
            )
        };
        Ok(Self {
            watched: flag(WATCHED).await?,
            progress: flag(PROGRESS).await?,
            favorites: flag(FAVORITES).await?,
        })
    }

    pub fn any(&self) -> bool {
        self.watched || self.progress || self.favorites
    }
}

impl Jellyfin {
    #[allow(clippy::too_many_arguments)]
    pub async fn sync_user(
        &self,
        conn: &Conn<'_>,
        areas: &Areas,
        known: &Known,
        series: &HashMap<String, Item>,
        user_id: Uuid,
        jf: &User,
        counts: &mut UserCounts,
    ) -> ExtResult<()> {
        let library = self.library();
        let resolver = Resolver {
            library: library.as_ref(),
            known,
            series,
        };
        let query = |types: &'static str, filters: &'static str| Query {
            user_id: Some(jf.id.clone()),
            types,
            fields: "ProviderIds",
            filters: Some(filters),
            ..Default::default()
        };

        if areas.watched {
            // the whole comparison (not from the cursor): a title that was not yet in Kinovna
            // during the last run is filled in now
            let watched: HashSet<Uuid> = library
                .watched(user_id, None)
                .await?
                .into_iter()
                .map(|w| w.info.item.id)
                .collect();
            let unwatched: HashMap<Uuid, OffsetDateTime> = library
                .unwatched(user_id, None)
                .await?
                .into_iter()
                .map(|w| (w.info.item.id, w.watched_at))
                .collect();
            for item in conn.items(&query("Movie,Episode", "IsPlayed")).await? {
                let played_at = item.user_data.as_ref().and_then(|d| d.last_played_date);
                let Some(id) = resolver.resolve(&item).await? else {
                    counts.not_found += 1;
                    continue;
                };
                // already watched; an unmark in Kinovna after playing in Jellyfin stays unmarked
                if watched.contains(&id)
                    || unwatched
                        .get(&id)
                        .is_some_and(|at| played_at.is_none_or(|p| *at >= p))
                {
                    continue;
                }
                library
                    .set_watched_at(ID, user_id, id, true, played_at)
                    .await?;
                counts.watched += 1;
            }
        }

        if areas.progress {
            for item in conn.items(&query("Movie,Episode", "IsResumable")).await? {
                let Some(data) = item.user_data.as_ref().filter(|d| d.position_ms() > 0) else {
                    continue;
                };
                let Some(id) = resolver.resolve(&item).await? else {
                    counts.not_found += 1;
                    continue;
                };
                let local = library.progress(user_id, id).await?;
                let newer = match (&local, data.last_played_date) {
                    (None, _) => true,
                    (Some(l), _) if l.watched => false,
                    (Some(l), Some(at)) => l.updated_at < at,
                    (Some(_), None) => false,
                };
                if newer
                    && local
                        .as_ref()
                        .is_none_or(|l| l.position_ms != data.position_ms())
                {
                    library
                        .set_position_at(ID, user_id, id, data.position_ms(), data.last_played_date)
                        .await?;
                    counts.positions += 1;
                }
            }
        }

        if areas.favorites {
            self.sync_favorites(
                conn,
                &resolver,
                user_id,
                &query("Movie,Series", "IsFavorite"),
                counts,
            )
            .await?;
        }
        Ok(())
    }

    async fn sync_favorites(
        &self,
        conn: &Conn<'_>,
        resolver: &Resolver<'_>,
        user_id: Uuid,
        query: &Query,
        counts: &mut UserCounts,
    ) -> ExtResult<()> {
        let mut wanted = HashSet::new();
        for item in conn.items(query).await? {
            match resolver.resolve(&item).await? {
                Some(id) => {
                    wanted.insert(id);
                }
                None => counts.not_found += 1,
            }
        }
        let lists: &dyn ListsHost = &self.host;
        let list = lists
            .ensure_list(
                ID,
                user_id,
                ListSpec {
                    kind: ListKind::Favorites,
                    name: String::new(),
                    description: String::new(),
                    external_id: None,
                },
            )
            .await?;
        let present: HashSet<Uuid> = lists.list_items(list.id).await?.into_iter().collect();
        let mut ours = state::favorites(&self.host, user_id).await?;
        for id in wanted.iter().filter(|id| !present.contains(id)) {
            lists.add_to_list(ID, list.id, *id).await?;
            ours.insert(*id);
            counts.favorites_added += 1;
        }
        let gone: Vec<Uuid> = ours
            .iter()
            .filter(|id| !wanted.contains(id))
            .copied()
            .collect();
        for id in gone {
            if present.contains(&id) {
                lists.remove_from_list(ID, list.id, id).await?;
                counts.favorites_removed += 1;
            }
            ours.remove(&id);
        }
        state::set_favorites(&self.host, user_id, &ours).await
    }
}
