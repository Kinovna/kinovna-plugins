//! Shared plugin state: Kinovna client, sessions, the short-lived cache of whole lists
//! (Jellyfin pages by `StartIndex` and wants the total count, Kinovna pages by a cursor) and the
//! image addresses of items already sent to a client.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use kinovna_plugin_sdk::Host;

use crate::error::ApiResult;
use crate::ids;
use crate::kinovna::Kinovna;
use crate::prefs::Prefs;
use crate::sessions::{Session, Sessions};
use crate::throttle::SignInThrottle;

/// How long a whole list stays cached (paging through it, returning from the detail).
const LIST_TTL: Duration = Duration::from_secs(90);
/// Kinovna page size (its maximum).
const PAGE: u32 = 200;
/// Upper bound of a whole list.
const MAX_ITEMS: usize = 50_000;
const MAX_CACHED_LISTS: usize = 64;

/// Images of an item (`ImagesDto`) with its kind.
#[derive(Clone)]
pub struct KnownImages {
    pub kind: String,
    pub images: Value,
}

/// Whole list with the time it was loaded.
type CachedList = (Instant, Arc<Vec<Value>>);

pub struct App {
    host: Host,
    pub kinovna: Arc<Kinovna>,
    pub sessions: Sessions,
    pub server_id: String,
    pub server_name: String,
    pub sign_in_throttle: SignInThrottle,
    pub prefs: Prefs,
    lists: Mutex<HashMap<String, CachedList>>,
    images: RwLock<HashMap<Uuid, KnownImages>>,
    /// Version (file) → its title: Jellyfin apps load a media source as an item.
    files: RwLock<HashMap<Uuid, Uuid>>,
}

/// Movies or series query.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ListQuery {
    pub kind: Option<&'static str>,
    pub q: Option<String>,
    pub genre: Option<String>,
    pub year: Option<i64>,
    pub sort: &'static str,
    pub order: Option<&'static str>,
}

impl App {
    pub fn new(
        host: Host,
        kinovna: Arc<Kinovna>,
        sessions: Sessions,
        server_id: String,
        server_name: String,
    ) -> Self {
        let prefs_host = host.clone();
        Self {
            host,
            kinovna,
            sessions,
            server_id,
            server_name,
            sign_in_throttle: SignInThrottle::default(),
            prefs: Prefs::new(prefs_host),
            lists: Mutex::new(HashMap::new()),
            images: RwLock::new(HashMap::new()),
            files: RwLock::new(HashMap::new()),
        }
    }

    pub async fn log(&self, level: &str, message: &str) {
        self.host.log(level, message).await;
    }

    /// Remembers image addresses of items sent to a client (for `/Items/{id}/Images/…`).
    pub async fn remember(&self, items: &[&Value]) {
        let mut map = self.images.write().await;
        for v in items {
            let (Some(id), Some(images)) = (
                v.get("id").and_then(Value::as_str).and_then(ids::parse),
                v.get("images"),
            ) else {
                continue;
            };
            map.insert(
                id,
                KnownImages {
                    kind: v
                        .get("kind")
                        .and_then(Value::as_str)
                        .unwrap_or("movie")
                        .to_owned(),
                    images: images.clone(),
                },
            );
        }
    }

    pub async fn known_images(&self, id: Uuid) -> Option<KnownImages> {
        self.images.read().await.get(&id).cloned()
    }

    /// Item detail (`ItemDto`); an ID of a version (media source) gives its title.
    pub async fn detail(&self, session: &Session, id: Uuid) -> ApiResult<Value> {
        let id = self.title_of(id).await;
        let v = self
            .kinovna
            .get(&session.access, &format!("/items/{id}"), &[])
            .await?;
        self.remember(&[&v]).await;
        let versions: Vec<Uuid> = v
            .get("versions")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|ver| ver.get("id").and_then(Value::as_str).and_then(ids::parse))
            .collect();
        if !versions.is_empty() {
            let mut files = self.files.write().await;
            for file in versions {
                files.insert(file, id);
            }
        }
        Ok(v)
    }

    /// Title of a version ID (otherwise the ID itself).
    pub async fn title_of(&self, id: Uuid) -> Uuid {
        self.files.read().await.get(&id).copied().unwrap_or(id)
    }

    /// Children (seasons of a series, episodes of a season).
    pub async fn children(&self, session: &Session, id: Uuid) -> ApiResult<Vec<Value>> {
        let v = self
            .kinovna
            .get(&session.access, &format!("/items/{id}/children"), &[])
            .await?;
        let list: Vec<Value> = v.as_array().cloned().unwrap_or_default();
        self.remember(&list.iter().collect::<Vec<_>>()).await;
        Ok(list)
    }

    /// Whole list of movies or series of the query (cached for a short time).
    pub async fn list(&self, session: &Session, query: &ListQuery) -> ApiResult<Arc<Vec<Value>>> {
        let key = format!("{}|{query:?}", session.user_id);
        {
            let mut lists = self.lists.lock().await;
            lists.retain(|_, (at, _)| at.elapsed() < LIST_TTL);
            if let Some((_, list)) = lists.get(&key) {
                return Ok(Arc::clone(list));
            }
        }
        let mut params: Vec<(&str, String)> =
            vec![("limit", PAGE.to_string()), ("sort", query.sort.into())];
        if let Some(k) = query.kind {
            params.push(("kind", k.into()));
        }
        if let Some(q) = &query.q {
            params.push(("q", q.clone()));
        }
        if let Some(g) = &query.genre {
            params.push(("genre", g.clone()));
        }
        if let Some(y) = query.year {
            params.push(("year", y.to_string()));
        }
        if let Some(o) = query.order {
            params.push(("order", o.into()));
        }
        let mut items: Vec<Value> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let mut page_params = params.clone();
            if let Some(c) = &cursor {
                page_params.push(("cursor", c.clone()));
            }
            let page = self
                .kinovna
                .get(&session.access, "/items", &page_params)
                .await?;
            items.extend(
                page.get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|v| !v.get("locked").and_then(Value::as_bool).unwrap_or(false)),
            );
            cursor = page
                .get("next_cursor")
                .and_then(Value::as_str)
                .map(str::to_owned);
            if cursor.is_none() || items.len() >= MAX_ITEMS {
                break;
            }
        }
        self.remember(&items.iter().collect::<Vec<_>>()).await;
        let list = Arc::new(items);
        let mut lists = self.lists.lock().await;
        if lists.len() >= MAX_CACHED_LISTS {
            lists.clear();
        }
        lists.insert(key, (Instant::now(), Arc::clone(&list)));
        Ok(list)
    }

    /// Drops the cached lists of the user (after a watch state change).
    pub async fn forget_lists(&self, user_id: Uuid) {
        let prefix = format!("{user_id}|");
        self.lists
            .lock()
            .await
            .retain(|k, _| !k.starts_with(&prefix));
    }

    /// Items of the user's favorites list (movies, series and episodes in list order).
    pub async fn favorites(&self, session: &Session) -> ApiResult<Vec<Value>> {
        let lists = self.kinovna.get(&session.access, "/me/lists", &[]).await?;
        let Some(id) = lists
            .as_array()
            .into_iter()
            .flatten()
            .find(|l| {
                l.get("kind").and_then(Value::as_str) == Some("favorites")
                    && l.get("own").and_then(Value::as_bool).unwrap_or(false)
            })
            .and_then(|l| l.get("id").and_then(Value::as_str))
            .and_then(ids::parse)
        else {
            return Ok(Vec::new());
        };
        let detail = self
            .kinovna
            .get(&session.access, &format!("/lists/{id}"), &[])
            .await?;
        let items: Vec<Value> = detail
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
            .into_iter()
            .filter(|v| !v.get("locked").and_then(Value::as_bool).unwrap_or(false))
            .collect();
        self.remember(&items.iter().collect::<Vec<_>>()).await;
        Ok(items)
    }

    /// Items of a home row (`core.continue`, `core.next_up`, `core.latest_movies`…).
    pub async fn home_row(&self, session: &Session, block_id: &str) -> ApiResult<Vec<Value>> {
        let home = self.kinovna.get(&session.access, "/home", &[]).await?;
        let summaries = home.get("items").cloned().unwrap_or(Value::Null);
        let rows = home
            .get("blocks")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let list: Vec<Value> = rows
            .iter()
            .filter(|b| b.get("id").and_then(Value::as_str) == Some(block_id))
            .flat_map(|b| {
                b.get("items")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default()
            })
            .filter_map(|bi| {
                let id = bi.get("item_id").and_then(Value::as_str)?;
                summaries.get(id).cloned()
            })
            .filter(|v| !v.get("locked").and_then(Value::as_bool).unwrap_or(false))
            .collect();
        self.remember(&list.iter().collect::<Vec<_>>()).await;
        Ok(list)
    }
}
