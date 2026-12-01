//! Watchlist, favorites and custom lists: Kinovna "Want to watch" ↔ watchlist on Histra,
//! "Favorites" ↔ the Favorites system list on Histra (`kind: favorites`) and Kinovna's custom lists
//! ↔ lists on Histra (linked via `external_id`).
//!
//! - **synchronization** (scheduled job) unifies the content on both sides (additions; removals
//!   are transferred continuously), lists from Histra are created in Kinovna and custom lists from Kinovna
//!   on Histra;
//! - **continuously**: additions and removals in Kinovna are sent to Histra right away, a new custom list
//!   is created on Histra. Deleting a list is not transferred to Histra (the data stays there).
//!
//! Lists on Histra may not be available to the token (returns 401); synchronization then skips them.

use std::collections::HashSet;

use kinovna_extensions::events::EventPayload;
use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::lists::{ListInfo, ListKind, ListSpec};
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult};
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ids::{ExternalIds, PROVIDER, ids, local, with_histra};
use crate::{Direction, FAVORITES, Histra, ID, LISTS, WATCHLIST};

const PAGE: usize = 100;
const MAX_PAGES: usize = 50;

/// System list on Histra: address, direction setting and response field keys.
fn system(kind: ListKind) -> Option<(&'static str, &'static str, &'static [&'static str])> {
    match kind {
        ListKind::Watchlist => Some(("/api/v1/watchlist", WATCHLIST, &["entries", "items"])),
        ListKind::Favorites => Some(("/api/v1/favorites", FAVORITES, &["items", "entries"])),
        _ => None,
    }
}

/// Result of synchronizing one user's lists.
#[derive(Debug, Default)]
pub struct ListCounts {
    pub imported: usize,
    pub exported: usize,
    /// Lists on Histra are not available to the token.
    pub lists_unavailable: bool,
}

/// Field from the response (`[..]` or `{ "<key>": [..] }`).
fn array(v: &Value, keys: &[&str]) -> Vec<Value> {
    if let Some(a) = v.as_array() {
        return a.clone();
    }
    keys.iter()
        .find_map(|k| v.get(*k).and_then(|x| x.as_array()).cloned())
        .unwrap_or_default()
}

fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

/// Media type for Histra (`movie` / `show`).
fn media_type(kind: ItemKind) -> Option<&'static str> {
    match kind {
        ItemKind::Movie => Some("movie"),
        ItemKind::Series => Some("show"),
        _ => None,
    }
}

/// Body for adding a title to the watchlist or a list (ID + media type).
fn add_body(item: &ItemRef) -> Option<Value> {
    let mut body = ids(item)?;
    if let (Value::Object(map), Some(t)) = (&mut body, media_type(item.kind)) {
        map.insert("media_type".into(), json!(t));
    }
    Some(body)
}

/// Body for removal (Histra wants the type and its own title ID).
fn remove_body(item: &ItemRef) -> Option<Value> {
    let histra = item.external_ids.iter().find(|e| e.provider == PROVIDER)?;
    let id = histra.id.parse::<i64>().ok()?;
    Some(json!({ "media_type": media_type(item.kind)?, "media_id": id }))
}

/// Items from a Histra response as library titles (movies and series).
async fn local_items(library: &dyn LibraryHost, entries: &[Value]) -> ExtResult<Vec<Uuid>> {
    let mut out = Vec::new();
    for e in entries {
        let kind = match e.get("media_type").and_then(|t| t.as_str()) {
            Some("movie") => ItemKind::Movie,
            Some("show") => ItemKind::Series,
            _ => continue,
        };
        let ext: ExternalIds = e
            .get("external_ids")
            .cloned()
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let ext = with_histra(&ext, e.get("media_id").and_then(|v| v.as_i64()));
        if let Some(id) = local(library, kind, &ext).await?
            && !out.contains(&id)
        {
            out.push(id);
        }
    }
    Ok(out)
}

impl Histra {
    fn is_access_error(err: &ExtError) -> bool {
        matches!(err, ExtError::Unauthorized(_) | ExtError::NotFound)
    }

    /// Paginated list of records from Histra.
    async fn paged(&self, token: &str, path: &str, keys: &[&str]) -> ExtResult<Vec<Value>> {
        let mut out = Vec::new();
        let sep = if path.contains('?') { '&' } else { '?' };
        for page in 0..MAX_PAGES {
            let url = format!(
                "{path}{sep}limit={PAGE}&offset={}&extended=full",
                page * PAGE
            );
            let v: Value = self.client.get(token, &url).await?;
            let entries = array(&v, keys);
            let count = entries.len();
            out.extend(entries);
            if count < PAGE {
                break;
            }
        }
        Ok(out)
    }

    async fn post_item(&self, token: &str, path: &str, item: &ItemRef) -> ExtResult<bool> {
        let Some(body) = add_body(item) else {
            return Ok(false);
        };
        self.client
            .send(token, Method::POST, path, Some(&body))
            .await?;
        Ok(true)
    }

    /// Unifies the local list with the content on Histra: adds the missing ones on the sides per direction.
    async fn merge(
        &self,
        token: &str,
        list: &ListInfo,
        remote: &[Value],
        push_path: &str,
        direction: Direction,
        counts: &mut ListCounts,
    ) -> ExtResult<()> {
        let library = self.library()?;
        let lists = self.lists();
        let remote_items = local_items(library.as_ref(), remote).await?;
        let local_list: HashSet<Uuid> = lists.list_items(list.id).await?.into_iter().collect();
        for id in &remote_items {
            if direction.import() && !local_list.contains(id) {
                lists.add_to_list(ID, list.id, *id).await?;
                counts.imported += 1;
            }
        }
        if !direction.export() {
            return Ok(());
        }
        let remote_set: HashSet<Uuid> = remote_items.into_iter().collect();
        for id in local_list.difference(&remote_set) {
            if let Some(info) = library.item(*id).await?
                && self.post_item(token, push_path, &info.item).await?
            {
                counts.exported += 1;
            }
        }
        Ok(())
    }

    /// Synchronization of the user's watchlist and lists (per their settings).
    pub async fn sync_lists(&self, token: &str, user_id: Uuid) -> ExtResult<ListCounts> {
        let mut counts = ListCounts::default();
        let lists = self.lists();
        for kind in [ListKind::Watchlist, ListKind::Favorites] {
            let (path, setting, keys) = system(kind).expect("system list");
            let direction = self.direction(user_id, setting, Direction::Both).await?;
            if direction == Direction::Off {
                continue;
            }
            let remote = match self.paged(token, path, keys).await {
                Ok(remote) => remote,
                // older Histra without favorites
                Err(err) if kind == ListKind::Favorites && Self::is_access_error(&err) => continue,
                Err(err) => return Err(err),
            };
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
            self.merge(token, &list, &remote, path, direction, &mut counts)
                .await?;
        }
        let direction = self.direction(user_id, LISTS, Direction::Both).await?;
        if direction == Direction::Off {
            return Ok(counts);
        }
        let remote_lists: Value = match self.client.get(token, "/api/v1/lists").await {
            Ok(v) => v,
            Err(err) if Self::is_access_error(&err) => {
                tracing::info!(%user_id, "histra lists are not available for this token");
                counts.lists_unavailable = true;
                return Ok(counts);
            }
            Err(err) => return Err(err),
        };
        // lists from Histra → Kinovna (without import only those that are already linked)
        let mut linked = HashSet::new();
        let local_lists = lists.lists(user_id).await?;
        for remote in array(&remote_lists, &["lists", "entries", "items"]) {
            let external = text(&remote, "id");
            // the system Favorites are synchronized above (into Favorites, not as a custom list)
            if external.is_empty() || text(&remote, "kind") == "favorites" {
                continue;
            }
            let known = local_lists.iter().any(|l| {
                l.source.as_deref() == Some(ID) && l.external_id.as_deref() == Some(&external)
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
                        name: text(&remote, "name"),
                        description: text(&remote, "description"),
                        external_id: Some(external.clone()),
                    },
                )
                .await?;
            linked.insert(list.id);
            let detail = self
                .paged(
                    token,
                    &format!("/api/v1/lists/{external}"),
                    &["items", "entries"],
                )
                .await?;
            self.merge(
                token,
                &list,
                &detail,
                &format!("/api/v1/lists/{external}/items"),
                direction,
                &mut counts,
            )
            .await?;
        }
        if !direction.export() {
            return Ok(counts);
        }
        // custom lists from Kinovna that are not on Histra yet
        for list in local_lists {
            if list.kind != ListKind::Custom || linked.contains(&list.id) || list.source.is_some() {
                continue;
            }
            let external = self.create_remote(token, &list).await?;
            let detail = Vec::new();
            self.merge(
                token,
                &list,
                &detail,
                &format!("/api/v1/lists/{external}/items"),
                direction,
                &mut counts,
            )
            .await?;
        }
        Ok(counts)
    }

    /// Creates a list on Histra and links it to the local one. Returns the ID on Histra.
    async fn create_remote(&self, token: &str, list: &ListInfo) -> ExtResult<String> {
        let body =
            json!({ "name": list.name, "description": list.description, "visibility": "private" });
        let created = self
            .client
            .send(token, Method::POST, "/api/v1/lists", Some(&body))
            .await?;
        let external = [created.get("list").unwrap_or(&created), &created]
            .iter()
            .map(|v| text(v, "id"))
            .find(|id| !id.is_empty())
            .ok_or_else(|| ExtError::Unavailable("Histra did not return the new list id".into()))?;
        self.lists().link_list(ID, list.id, Some(&external)).await?;
        Ok(external)
    }

    /// List change in Kinovna → Histra (addition, removal, new custom list).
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
        let setting = system(kind).map_or(LISTS, |(_, setting, _)| setting);
        let direction = self.direction(user_id, setting, Direction::Both).await?;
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
        let system_path = system(kind).map(|(path, _, _)| path);
        let base = match (system_path, &list.external_id) {
            (Some(path), _) => path.to_owned(),
            (_, Some(external)) if list.source.as_deref() == Some(ID) => {
                format!("/api/v1/lists/{external}")
            }
            (_, None) if matches!(payload, EventPayload::ListCreated { .. }) => {
                return match self.create_remote(token, &list).await {
                    Err(err) if Self::is_access_error(&err) => Ok(()),
                    other => other.map(|_| ()),
                };
            }
            // the list is not linked to Histra (it is created during synchronization)
            _ => return Ok(()),
        };
        let items_path = if system_path.is_some() {
            base.clone()
        } else {
            format!("{base}/items")
        };
        let item = match payload {
            EventPayload::ListItemAdded { item_id, .. }
            | EventPayload::ListItemRemoved { item_id, .. } => {
                match self.library()?.item(*item_id).await? {
                    Some(info) => info.item,
                    None => return Ok(()),
                }
            }
            _ => return Ok(()),
        };
        match payload {
            EventPayload::ListItemAdded { .. } => {
                self.post_item(token, &items_path, &item).await?;
            }
            EventPayload::ListItemRemoved { .. } => {
                let body = if system_path.is_some() {
                    add_body(&item)
                } else {
                    remove_body(&item)
                };
                if let Some(body) = body
                    && let Err(err) = self
                        .client
                        .send(token, Method::DELETE, &items_path, Some(&body))
                        .await
                {
                    // Histra does not publicly document removal from the watchlist
                    tracing::debug!(error = %err, "histra: removal not supported");
                }
            }
            _ => {}
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrays_from_various_shapes() {
        assert_eq!(array(&json!([1, 2]), &["lists"]).len(), 2);
        assert_eq!(array(&json!({ "lists": [1] }), &["lists"]).len(), 1);
        assert_eq!(
            array(&json!({ "entries": [1, 2, 3] }), &["lists", "entries"]).len(),
            3
        );
        assert!(array(&json!({ "x": 1 }), &["lists"]).is_empty());
        assert_eq!(text(&json!({ "id": 7 }), "id"), "7");
    }

    #[test]
    fn bodies_carry_media_type() {
        use kinovna_extensions::types::ExternalId;
        let item = ItemRef {
            id: Uuid::nil(),
            kind: ItemKind::Series,
            title: "x".into(),
            year: None,
            season_number: None,
            episode_number: None,
            external_ids: vec![
                ExternalId {
                    provider: "tmdb".into(),
                    kind: ItemKind::Series,
                    id: "1396".into(),
                },
                ExternalId {
                    provider: "histra".into(),
                    kind: ItemKind::Series,
                    id: "30".into(),
                },
            ],
        };
        assert_eq!(
            add_body(&item).unwrap(),
            json!({ "tmdb": "1396", "histra": 30, "media_type": "show" })
        );
        assert_eq!(
            remove_body(&item).unwrap(),
            json!({ "media_type": "show", "media_id": 30 })
        );
    }
}
