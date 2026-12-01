//! Histra ID on movies and series of the whole library (not only on titles from users' history): batch
//! translation TMDB/IMDb/TVDB → Histra ID (`POST /api/v1/lookup`). Runs as a scheduled job
//! and right away for newly added titles. A title Histra does not know even via TMDb is retried with the same IDs
//! only after a month.

use std::time::Duration;

use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult};
use serde::Deserialize;
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::ids::{PROVIDER, ids};
use crate::{Histra, ID, TOKEN};

const PAGE: u32 = 200;
/// Titles in one query: Histra imports unknown ones from TMDb, so the batch must stay small.
const BATCH: usize = 50;
const PAUSE: Duration = Duration::from_millis(500);
const RETRY_AFTER: i64 = 30 * 24 * 3600;

#[derive(Deserialize)]
struct LookupResponse {
    #[serde(default)]
    movies: Vec<Option<i64>>,
    #[serde(default)]
    shows: Vec<Option<i64>>,
}

fn miss_key(item: Uuid) -> String {
    format!("miss.{item}")
}

fn has_histra(item: &ItemRef) -> bool {
    item.external_ids.iter().any(|e| e.provider == PROVIDER)
}

/// External IDs to search by (without Histra ID); empty = nothing to search for.
fn lookup_ids(item: &ItemRef) -> Option<Value> {
    if !matches!(item.kind, ItemKind::Movie | ItemKind::Series) || has_histra(item) {
        return None;
    }
    ids(item)
}

impl Histra {
    /// Token for the catalog: any connected account (ID translation does not depend on the user).
    async fn any_token(&self) -> ExtResult<Option<String>> {
        for user in self.users().users_with(TOKEN).await? {
            if let Some(token) = self.token(user).await?.filter(|t| !t.is_empty()) {
                return Ok(Some(token));
            }
        }
        Ok(None)
    }

    async fn wanted(&self, item: &ItemRef, now: i64) -> ExtResult<Option<Value>> {
        let Some(lookup) = lookup_ids(item) else {
            return Ok(None);
        };
        if let Some(miss) = self.kv().get(&miss_key(item.id)).await?
            && miss["ids"] == lookup
            && miss["at"].as_i64().is_some_and(|at| now - at < RETRY_AFTER)
        {
            return Ok(None);
        }
        Ok(Some(lookup))
    }

    /// One batch: stores the Histra IDs, remembers the ones not found. Returns the number found.
    async fn match_batch(
        &self,
        token: &str,
        batch: &[(ItemRef, Value)],
        now: i64,
    ) -> ExtResult<usize> {
        let (movies, shows): (Vec<_>, Vec<_>) = batch
            .iter()
            .partition(|(item, _)| item.kind == ItemKind::Movie);
        let body = json!({
            "movies": movies.iter().map(|(_, ids)| ids).collect::<Vec<_>>(),
            "shows": shows.iter().map(|(_, ids)| ids).collect::<Vec<_>>(),
        });
        let res: LookupResponse = match self.client.post_slow(token, "/api/v1/lookup", &body).await
        {
            Ok(v) => serde_json::from_value(v)
                .map_err(|e| ExtError::Unavailable(format!("Histra: unexpected response: {e}")))?,
            Err(ExtError::NotFound) => {
                return Err(ExtError::Unsupported(
                    "this Histra version cannot look up titles in bulk (POST /api/v1/lookup), update it"
                        .into(),
                ));
            }
            Err(e) => return Err(e),
        };
        let library = self.library()?;
        let mut found = 0;
        let pairs = movies
            .iter()
            .zip(res.movies.iter().chain(std::iter::repeat(&None)))
            .chain(
                shows
                    .iter()
                    .zip(res.shows.iter().chain(std::iter::repeat(&None))),
            );
        for ((item, lookup), histra) in pairs {
            match histra {
                Some(id) => {
                    library
                        .set_external_id(ID, item.id, PROVIDER, Some(&id.to_string()))
                        .await?;
                    let _ = self.kv().delete(&miss_key(item.id)).await;
                    found += 1;
                }
                None => {
                    self.kv()
                        .set(&miss_key(item.id), json!({ "ids": lookup, "at": now }))
                        .await?;
                }
            }
        }
        Ok(found)
    }

    /// Job: movies and series without a Histra ID page by page, queries in batches.
    pub async fn match_library(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        let Some(token) = self.any_token().await? else {
            return Ok(TaskOutcome {
                message: "no user has a connected Histra account, nothing to do".into(),
                result: json!({ "matched": 0, "not_found": 0 }),
            });
        };
        let library = self.library()?;
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let (mut found, mut asked, mut pages) = (0usize, 0usize, 0usize);
        let mut after = None;
        loop {
            let page = library.without_external_id(PROVIDER, after, PAGE).await?;
            let mut wanted = Vec::new();
            for item in &page {
                if let Some(lookup) = self.wanted(item, now).await? {
                    wanted.push((item.clone(), lookup));
                }
            }
            for batch in wanted.chunks(BATCH) {
                found += self.match_batch(&token, batch, now).await?;
                asked += batch.len();
                tokio::time::sleep(PAUSE).await;
            }
            pages += 1;
            progress.report(1.0 - 1.0 / (pages as f64 + 1.0));
            match page.last() {
                Some(last) if page.len() as u32 == PAGE => after = Some(last.id),
                _ => break,
            }
        }
        progress.report(1.0);
        Ok(TaskOutcome {
            message: format!(
                "{found} titles got a Histra ID, {} not found on Histra",
                asked - found
            ),
            result: json!({ "matched": found, "not_found": asked - found }),
        })
    }

    /// Newly added title: right away (without a connected account or ID the job fills it in).
    pub async fn match_new(&self, item_id: Uuid) -> ExtResult<()> {
        let Some(info) = self.library()?.item(item_id).await? else {
            return Ok(());
        };
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let Some(lookup) = self.wanted(&info.item, now).await? else {
            return Ok(());
        };
        let Some(token) = self.any_token().await? else {
            return Ok(());
        };
        self.match_batch(&token, &[(info.item, lookup)], now)
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use kinovna_extensions::types::ExternalId;

    use super::*;

    fn item(kind: ItemKind, ids: &[(&str, &str)]) -> ItemRef {
        ItemRef {
            id: Uuid::nil(),
            kind,
            title: "x".into(),
            year: None,
            season_number: None,
            episode_number: None,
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
    fn looks_up_only_movies_and_series_without_histra_id() {
        let movie = item(ItemKind::Movie, &[("tmdb", "550"), ("imdb", "tt0137523")]);
        assert_eq!(
            lookup_ids(&movie),
            Some(json!({ "tmdb": "550", "imdb": "tt0137523" }))
        );
        let known = item(ItemKind::Movie, &[("tmdb", "550"), ("histra", "12")]);
        assert_eq!(lookup_ids(&known), None);
        assert_eq!(lookup_ids(&item(ItemKind::Episode, &[("tmdb", "1")])), None);
        assert_eq!(lookup_ids(&item(ItemKind::Series, &[])), None);
    }
}
