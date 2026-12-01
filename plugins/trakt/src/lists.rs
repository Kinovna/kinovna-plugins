//! Lists with Trakt: "Want to watch" ↔ watchlist, Favorites ↔ favorites and custom lists
//! ↔ the user's lists on Trakt (movies and series). Synchronization unifies the content per direction
//! (adds, does not delete), live changes from Kinovna are sent right away - additions and removals.

use std::collections::HashSet;

use kinovna_extensions::events::EventPayload;
use kinovna_extensions::host::ItemInfo;
use kinovna_extensions::lists::{ListInfo, ListKind, ListSpec};
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtError, ExtResult};
use kinovna_plugin_sdk::kit::Direction;
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ids::{Batch, Media, local};
use crate::{FAVORITES, ID, LISTS, Trakt, WATCHLIST};

/// A list record on Trakt (`{ "type": "movie", "movie": { "ids" } }`).
#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    movie: Option<Media>,
    #[serde(default)]
    show: Option<Media>,
}

#[derive(Deserialize)]
struct RemoteList {
    name: String,
    #[serde(default)]
    description: Option<String>,
    ids: crate::ids::TraktIds,
}

#[derive(Debug, Default)]
pub struct ListCounts {
    pub imported: usize,
    pub exported: usize,
}

/// Where the list is on Trakt: path for reading (without kind) and for adding and removing.
struct Remote {
    read: String,
    add: String,
    remove: String,
}

impl Remote {
    fn system(kind: ListKind) -> Option<Self> {
        let base = match kind {
            ListKind::Watchlist => "/sync/watchlist",
            ListKind::Favorites => "/sync/favorites",
            ListKind::Custom => return None,
        };
        Some(Self {
            read: base.into(),
            add: base.into(),
            remove: format!("{base}/remove"),
        })
    }

    fn custom(trakt_id: &str) -> Self {
        let base = format!("/users/me/lists/{trakt_id}/items");
        Self {
            read: base.clone(),
            add: base.clone(),
            remove: format!("{base}/remove"),
        }
    }
}

fn setting(kind: ListKind) -> &'static str {
    match kind {
        ListKind::Watchlist => WATCHLIST,
        ListKind::Favorites => FAVORITES,
        ListKind::Custom => LISTS,
    }
}

impl Trakt {
    /// Movies and series of a Trakt list → library items.
    async fn remote_items(&self, token: &str, remote: &Remote) -> ExtResult<Vec<Uuid>> {
        let library = self.library();
        let mut out = Vec::new();
        for (kind, path) in [(ItemKind::Movie, "movies"), (ItemKind::Series, "shows")] {
            let entries: Vec<Entry> = self
                .client
                .get(Some(token), &format!("{}/{path}", remote.read))
                .await?;
            for entry in entries {
                let media = if kind == ItemKind::Movie {
                    entry.movie
                } else {
                    entry.show
                };
                if let Some(media) = media
                    && let Some(id) = local(library.as_ref(), kind, &media.ids).await?
                {
                    out.push(id);
                }
            }
        }
        Ok(out)
    }

    /// Sends items to Trakt (addition or removal). Returns the number sent.
    async fn push(&self, token: &str, path: &str, items: &[ItemInfo]) -> ExtResult<usize> {
        let mut batch = Batch::default();
        for info in items {
            batch.add(info, None);
        }
        if batch.is_empty() {
            return Ok(0);
        }
        let count = batch.len();
        for body in batch.bodies(100) {
            self.client.post(token, path, &body).await?;
        }
        Ok(count)
    }

    /// Unifies the local list with Trakt per direction (adds missing ones, deletes nothing).
    async fn merge(
        &self,
        token: &str,
        list: &ListInfo,
        remote: &Remote,
        direction: Direction,
        counts: &mut ListCounts,
    ) -> ExtResult<()> {
        let library = self.library();
        let lists = self.lists();
        let remote_items: HashSet<Uuid> = self
            .remote_items(token, remote)
            .await?
            .into_iter()
            .collect();
        let local_items: HashSet<Uuid> = lists.list_items(list.id).await?.into_iter().collect();
        if direction.import() {
            for id in remote_items.difference(&local_items) {
                lists.add_to_list(ID, list.id, *id).await?;
                counts.imported += 1;
            }
        }
        if direction.export() {
            let mut missing = Vec::new();
            for id in local_items.difference(&remote_items) {
                if let Some(info) = library.item(*id).await?
                    && matches!(info.item.kind, ItemKind::Movie | ItemKind::Series)
                {
                    missing.push(info);
                }
            }
            counts.exported += self.push(token, &remote.add, &missing).await?;
        }
        Ok(())
    }

    /// Synchronization of the user's watchlist, favorites and lists (per their settings).
    pub async fn sync_lists(&self, token: &str, user_id: Uuid) -> ExtResult<ListCounts> {
        let mut counts = ListCounts::default();
        let lists = self.lists();
        for kind in [ListKind::Watchlist, ListKind::Favorites] {
            let direction = self
                .host
                .user_direction(user_id, setting(kind), Direction::Both)
                .await?;
            if direction == Direction::Off {
                continue;
            }
            let list = lists
                .ensure_list(
                    ID,
                    user_id,
                    ListSpec {
                        kind,
                        name: String::new(),
                        description: String::new(),
                        external_id: None,
                    },
                )
                .await?;
            let remote = Remote::system(kind).expect("system list");
            self.merge(token, &list, &remote, direction, &mut counts)
                .await?;
        }

        let direction = self
            .host
            .user_direction(user_id, LISTS, Direction::Both)
            .await?;
        if direction == Direction::Off {
            return Ok(counts);
        }
        let remote_lists: Vec<RemoteList> = self.client.get(Some(token), "/users/me/lists").await?;
        let local_lists = lists.lists(user_id).await?;
        let mut linked = HashSet::new();
        for remote in remote_lists {
            let Some(trakt_id) = remote.ids.trakt.map(|t| t.to_string()) else {
                continue;
            };
            let known = local_lists.iter().any(|l| {
                l.source.as_deref() == Some(ID) && l.external_id.as_deref() == Some(&trakt_id)
            });
            if !direction.import() && !known {
                continue;
            }
            let list = lists
                .ensure_list(
                    ID,
                    user_id,
                    ListSpec {
                        kind: ListKind::Custom,
                        name: remote.name,
                        description: remote.description.unwrap_or_default(),
                        external_id: Some(trakt_id.clone()),
                    },
                )
                .await?;
            linked.insert(list.id);
            self.merge(
                token,
                &list,
                &Remote::custom(&trakt_id),
                direction,
                &mut counts,
            )
            .await?;
        }
        if !direction.export() {
            return Ok(counts);
        }
        // custom lists from Kinovna that are not on Trakt yet
        for list in local_lists {
            if list.kind != ListKind::Custom || linked.contains(&list.id) || list.source.is_some() {
                continue;
            }
            let trakt_id = self.create_remote(token, &list).await?;
            self.merge(
                token,
                &list,
                &Remote::custom(&trakt_id),
                direction,
                &mut counts,
            )
            .await?;
        }
        Ok(counts)
    }

    /// Creates a list on Trakt and links it to the local one. Returns the ID on Trakt.
    async fn create_remote(&self, token: &str, list: &ListInfo) -> ExtResult<String> {
        let body =
            json!({ "name": list.name, "description": list.description, "privacy": "private" });
        let created: Value = self.client.post(token, "/users/me/lists", &body).await?;
        let trakt_id = created
            .pointer("/ids/trakt")
            .and_then(Value::as_u64)
            .map(|t| t.to_string())
            .ok_or_else(|| ExtError::Unavailable("Trakt did not return the new list id".into()))?;
        self.lists().link_list(ID, list.id, Some(&trakt_id)).await?;
        Ok(trakt_id)
    }

    /// List change in Kinovna → Trakt (addition, removal, new custom list).
    pub async fn on_list_event(
        &self,
        token: &str,
        user_id: Uuid,
        payload: &EventPayload,
    ) -> ExtResult<()> {
        let (list_id, kind) = match payload {
            EventPayload::ListItemAdded {
                list_id, list_kind, ..
            }
            | EventPayload::ListItemRemoved {
                list_id, list_kind, ..
            }
            | EventPayload::ListCreated { list_id, list_kind } => (*list_id, *list_kind),
            _ => return Ok(()),
        };
        let direction = self
            .host
            .user_direction(user_id, setting(kind), Direction::Both)
            .await?;
        if !self.live(user_id, direction).await? {
            return Ok(());
        }
        let Some(list) = self
            .lists()
            .lists(user_id)
            .await?
            .into_iter()
            .find(|l| l.id == list_id)
        else {
            return Ok(());
        };
        let remote = match (kind, &list.external_id) {
            (ListKind::Custom, Some(trakt_id)) if list.source.as_deref() == Some(ID) => {
                Remote::custom(trakt_id)
            }
            (ListKind::Custom, None) if matches!(payload, EventPayload::ListCreated { .. }) => {
                self.create_remote(token, &list).await?;
                return Ok(());
            }
            // the list is not linked to Trakt (it is created during synchronization)
            (ListKind::Custom, _) => return Ok(()),
            (system, _) => Remote::system(system).expect("system list"),
        };
        let (item_id, path) = match payload {
            EventPayload::ListItemAdded { item_id, .. } => (*item_id, remote.add),
            EventPayload::ListItemRemoved { item_id, .. } => (*item_id, remote.remove),
            _ => return Ok(()),
        };
        if let Some(info) = self.library().item(item_id).await? {
            self.push(token, &path, &[info]).await?;
        }
        Ok(())
    }
}
