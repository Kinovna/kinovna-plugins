//! Adding Trakt IDs to library movies and series (by TMDB, IMDb or TVDB). Runs as a
//! scheduled job over the whole library and right away for new and changed titles. Also fills in missing
//! IMDb and TVDB IDs. A title Trakt does not know is not retried with the same IDs for a week.

use std::time::Duration;

use kinovna_extensions::host::KvStore;
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_extensions::{ExtError, ExtResult};
use serde::Deserialize;
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::ids::{Media, PROVIDER};
use crate::{ID, Trakt};

const PAGE: u32 = 100;
/// Between queries (Trakt allows ~1000 reads per 5 minutes).
const PAUSE: Duration = Duration::from_millis(300);
/// A title not found is retried only after a week.
const RETRY_AFTER: i64 = 7 * 24 * 3600;

#[derive(Deserialize)]
struct SearchResult {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    movie: Option<Media>,
    #[serde(default)]
    show: Option<Media>,
}

fn miss_key(item: Uuid) -> String {
    format!("miss.{item}")
}

fn external(item: &ItemRef, provider: &str) -> Option<String> {
    item.external_ids
        .iter()
        .find(|e| e.provider == provider)
        .map(|e| e.id.clone())
}

/// Result of matching one title.
pub enum Matched {
    Found,
    NotFound,
    Skipped,
}

impl Trakt {
    /// Finds the title on Trakt and stores its ID (and missing IMDb/TVDB).
    pub async fn match_item(&self, item: &ItemRef) -> ExtResult<Matched> {
        let kind = match item.kind {
            ItemKind::Movie => "movie",
            ItemKind::Series => "show",
            _ => return Ok(Matched::Skipped),
        };
        if external(item, PROVIDER).is_some() {
            return Ok(Matched::Skipped);
        }
        // IDs to search by (without them there is nothing to search for)
        let lookup: Vec<(&str, String)> = ["tmdb", "imdb", "tvdb"]
            .into_iter()
            .filter_map(|p| external(item, p).map(|id| (p, id)))
            .collect();
        if lookup.is_empty() {
            return Ok(Matched::Skipped);
        }
        let signature: String = lookup
            .iter()
            .map(|(p, id)| format!("{p}:{id}"))
            .collect::<Vec<_>>()
            .join(",");
        let now = OffsetDateTime::now_utc().unix_timestamp();
        if let Some(miss) = KvStore::get(&self.host, &miss_key(item.id)).await?
            && miss["ids"].as_str() == Some(signature.as_str())
            && miss["at"].as_i64().is_some_and(|at| now - at < RETRY_AFTER)
        {
            return Ok(Matched::Skipped);
        }
        let mut found = None;
        for (provider, id) in &lookup {
            let results: Vec<SearchResult> = match self
                .client
                .get(None, &format!("/search/{provider}/{id}?type={kind}"))
                .await
            {
                Ok(r) => r,
                Err(ExtError::NotFound) => Vec::new(),
                Err(err) => return Err(err),
            };
            tokio::time::sleep(PAUSE).await;
            found = results
                .into_iter()
                .filter(|r| r.kind == kind)
                .find_map(|r| r.movie.or(r.show));
            if found.is_some() {
                break;
            }
        }
        let Some(media) = found.filter(|m| m.ids.trakt.is_some()) else {
            KvStore::set(
                &self.host,
                &miss_key(item.id),
                json!({ "ids": signature, "at": now }),
            )
            .await?;
            return Ok(Matched::NotFound);
        };
        let library = self.library();
        let ids = media.ids;
        let trakt = ids.trakt.map(|t| t.to_string());
        library
            .set_external_id(ID, item.id, PROVIDER, trakt.as_deref())
            .await?;
        if external(item, "imdb").is_none()
            && let Some(imdb) = &ids.imdb
        {
            library
                .set_external_id(ID, item.id, "imdb", Some(imdb))
                .await?;
        }
        if external(item, "tvdb").is_none()
            && let Some(tvdb) = ids.tvdb
        {
            library
                .set_external_id(ID, item.id, "tvdb", Some(&tvdb.to_string()))
                .await?;
        }
        Ok(Matched::Found)
    }

    /// New or changed title: fills in the ID right away (without a configured application silently nothing).
    pub async fn match_new(&self, item_id: Uuid) -> ExtResult<()> {
        if self.client.client_id().await.is_err() {
            return Ok(());
        }
        if let Some(info) = self.library().item(item_id).await? {
            self.match_item(&info.item).await?;
        }
        Ok(())
    }

    /// Job: goes through movies and series without a Trakt ID.
    pub async fn match_library(&self, progress: &dyn ProgressReporter) -> ExtResult<TaskOutcome> {
        self.client.client_id().await?;
        let library = self.library();
        let (mut found, mut missing, mut pages) = (0usize, 0usize, 0usize);
        let mut after = None;
        loop {
            let page = library.without_external_id(PROVIDER, after, PAGE).await?;
            for item in &page {
                match self.match_item(item).await? {
                    Matched::Found => found += 1,
                    Matched::NotFound => missing += 1,
                    Matched::Skipped => {}
                }
            }
            pages += 1;
            // we do not know the progress in advance: it approaches 1 with each page
            progress.report(1.0 - 1.0 / (pages as f64 + 1.0));
            match page.last() {
                Some(last) if page.len() as u32 == PAGE => after = Some(last.id),
                _ => break,
            }
        }
        progress.report(1.0);
        Ok(TaskOutcome {
            message: format!("{found} titles got a Trakt ID, {missing} not found on Trakt"),
            result: json!({ "matched": found, "not_found": missing }),
        })
    }
}
