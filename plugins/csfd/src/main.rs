//! ČSFD as a Kinovna plugin.
//!
//! - **ČSFD IDs on titles** (link to csfd.cz): from Wikidata by IMDb and TMDB ID, in batches, as a
//!   scheduled job and right away for newly added titles. A title Wikidata does not know is retried with the
//!   same IDs only after a month.
//! - **Metadata source `csfd`** for titles that neither TMDB nor IMDb have (Czech movies and series):
//!   search and the title straight from csfd.cz (name, plot, poster, genres, ratings, creators, seasons
//!   and episodes), people from biographies. The website is read only on demand, considerately (see `site`).

mod parse;
mod site;
mod source;
mod wikidata;

use std::sync::Arc;
use std::time::Duration;

use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload};
use kinovna_extensions::host::{KvStore, LibraryHost};
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::{ExternalId, ItemKind, ItemRef, Lang};
use kinovna_plugin_sdk::kit::spec;
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, ExternalIdSpec, Host, ImageKind, ImageRef, ItemMetadata,
    MetadataCandidate, MetadataSpec, PersonMetadata, Plugin, PluginInfo, SearchQuery, SettingKind,
    TaskRun, TaskSpec, async_trait,
};
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::site::Site;
use crate::wikidata::{DEFAULT_ENDPOINT, Wikidata, keys};

pub const ID: &str = "csfd";
/// External ID provider (link `https://www.csfd.cz/film/{id}/`).
pub const PROVIDER: &str = "csfd";
pub const ENDPOINT: &str = "plugin.csfd.wikidata_url";
pub const BASE_URL: &str = "plugin.csfd.base_url";
pub const MATCH_TASK: &str = "match";
const DESCRIPTION: &str = "ČSFD for movies and series: every title links to its page on csfd.cz (IDs from Wikidata), and ČSFD is a metadata source for titles that TMDB and IMDb do not know: search, found files and adding a title, with Czech plots, posters, ratings, cast and episodes.";

fn kind_supported(kind: ItemKind) -> bool {
    matches!(kind, ItemKind::Movie | ItemKind::Series)
}

/// Titles from the library per page and per Wikidata query.
const PAGE: u32 = 200;
const BATCH: usize = 100;
/// Between queries (Wikidata rules: be considerate, no concurrent queries).
const PAUSE: Duration = Duration::from_secs(1);
/// A title not found is retried only after a month (Wikidata grows slowly).
const RETRY_AFTER: i64 = 30 * 24 * 3600;

fn miss_key(item: Uuid) -> String {
    format!("miss.{item}")
}

/// What the title was searched by: an ID change (IMDb added) means try again right away.
fn signature(item: &ItemRef) -> String {
    keys(item)
        .iter()
        .map(|k| format!("{k:?}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn has_csfd(item: &ItemRef) -> bool {
    item.external_ids.iter().any(|e| e.provider == PROVIDER)
}

#[derive(Default)]
struct Csfd {
    wikidata: Wikidata,
    site: Site,
}

impl Csfd {
    async fn endpoint(&self, host: &Host) -> String {
        host.setting_str(ENDPOINT)
            .await
            .ok()
            .flatten()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| DEFAULT_ENDPOINT.to_owned())
    }

    async fn base(&self, host: &Host) -> String {
        host.setting_str(BASE_URL)
            .await
            .ok()
            .flatten()
            .filter(|u| !u.trim().is_empty())
            .unwrap_or_else(|| site::DEFAULT_BASE.to_owned())
    }

    /// Should the title be searched? (a movie or series with IMDb/TMDB, without ČSFD and without a fresh miss)
    async fn wanted(&self, host: &Host, item: &ItemRef, now: i64) -> ExtResult<bool> {
        if !matches!(item.kind, ItemKind::Movie | ItemKind::Series)
            || has_csfd(item)
            || keys(item).is_empty()
        {
            return Ok(false);
        }
        Ok(match KvStore::get(host, &miss_key(item.id)).await? {
            Some(miss) => {
                miss["ids"].as_str() != Some(signature(item).as_str())
                    || miss["at"].as_i64().is_none_or(|at| now - at >= RETRY_AFTER)
            }
            None => true,
        })
    }

    /// One query per batch: stores the IDs found, remembers the ones not found. Returns the number found.
    async fn match_batch(&self, host: &Host, items: &[ItemRef], now: i64) -> ExtResult<usize> {
        let endpoint = self.endpoint(host).await;
        let found = self.wikidata.csfd_ids(&endpoint, items).await?;
        for item in items {
            match found.get(&item.id) {
                Some(csfd) => {
                    LibraryHost::set_external_id(host, ID, item.id, PROVIDER, Some(csfd)).await?;
                    let _ = KvStore::delete(host, &miss_key(item.id)).await;
                }
                None => {
                    KvStore::set(
                        host,
                        &miss_key(item.id),
                        json!({ "ids": signature(item), "at": now }),
                    )
                    .await?;
                }
            }
        }
        Ok(found.len())
    }

    /// Job: movies and series without a ČSFD ID page by page, queries in batches.
    async fn match_library(
        &self,
        host: &Host,
        progress: &dyn ProgressReporter,
    ) -> ExtResult<TaskOutcome> {
        let now = OffsetDateTime::now_utc().unix_timestamp();
        let (mut found, mut asked, mut pages) = (0usize, 0usize, 0usize);
        let mut after = None;
        loop {
            let page = LibraryHost::without_external_id(host, PROVIDER, after, PAGE).await?;
            let mut wanted = Vec::new();
            for item in &page {
                if self.wanted(host, item, now).await? {
                    wanted.push(item.clone());
                }
            }
            for batch in wanted.chunks(BATCH) {
                found += self.match_batch(host, batch, now).await?;
                asked += batch.len();
                tokio::time::sleep(PAUSE).await;
            }
            pages += 1;
            // we do not know the title count in advance: progress approaches 1 with each page
            progress.report(1.0 - 1.0 / (pages as f64 + 1.0));
            match page.last() {
                Some(last) if page.len() as u32 == PAGE => after = Some(last.id),
                _ => break,
            }
        }
        progress.report(1.0);
        Ok(TaskOutcome {
            message: format!(
                "{found} titles got a ČSFD ID, {} not found on Wikidata",
                asked - found
            ),
            result: json!({ "matched": found, "not_found": asked - found }),
        })
    }

    /// Search on ČSFD (movies or series).
    async fn search(&self, host: &Host, query: &SearchQuery) -> ExtResult<Vec<MetadataCandidate>> {
        if query.query.trim().is_empty() || !kind_supported(query.kind) {
            return Ok(Vec::new());
        }
        let base = self.base(host).await;
        let html = self.site.search(&base, &query.query).await?;
        let found = parse::search(&html, query.kind == ItemKind::Series);
        Ok(source::candidates(
            found,
            &query.query,
            query.year,
            query.kind,
        ))
    }

    /// Title overview by ČSFD ID (the page must match the kind: a series has seasons/episodes).
    async fn title(&self, host: &Host, id: &ExternalId) -> ExtResult<parse::Title> {
        if id.provider != PROVIDER || !kind_supported(id.kind) {
            return Err(ExtError::NotFound);
        }
        let base = self.base(host).await;
        let html = self.site.overview(&base, &id.id).await?;
        parse::title(&html)
            .filter(|t| source::kind_matches(id.kind, t))
            .ok_or(ExtError::NotFound)
    }

    /// Title metadata, for a series including all seasons and episodes.
    async fn metadata(&self, host: &Host, id: &ExternalId) -> ExtResult<ItemMetadata> {
        let title = self.title(host, id).await?;
        let episodes = if id.kind == ItemKind::Series {
            let base = self.base(host).await;
            Some(self.site.episodes(&base, &id.id).await?)
        } else {
            None
        };
        Ok(source::metadata(&id.id, id.kind, title, episodes))
    }

    async fn person(&self, host: &Host, id: &str) -> ExtResult<PersonMetadata> {
        let base = self.base(host).await;
        let html = self.site.creator(&base, id).await?;
        parse::creator(&html)
            .map(|c| source::person(id, c))
            .ok_or(ExtError::NotFound)
    }

    /// Newly added title: right away (without IMDb/TMDB the job fills it in later).
    async fn match_new(&self, host: &Host, item_id: Uuid) -> ExtResult<()> {
        let Some(info) = LibraryHost::item(host, item_id).await? else {
            return Ok(());
        };
        let now = OffsetDateTime::now_utc().unix_timestamp();
        if self.wanted(host, &info.item, now).await? {
            self.match_batch(host, std::slice::from_ref(&info.item), now)
                .await?;
        }
        Ok(())
    }
}

#[derive(Default)]
struct CsfdPlugin {
    csfd: Arc<Csfd>,
}

#[async_trait]
impl Plugin for CsfdPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "ČSFD".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: DESCRIPTION.into(),
            author: "Kinovna".into(),
            homepage: "https://www.csfd.cz".into(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![
                permissions::LIBRARY_READ.into(),
                permissions::LIBRARY_WRITE.into(),
                permissions::NETWORK.into(),
            ],
            capabilities: Capabilities {
                events: vec![EventKind::ItemAdded],
                tasks: vec![TaskSpec {
                    id: MATCH_TASK.into(),
                    name: "Match library with ČSFD".into(),
                    description: "Adds ČSFD IDs to movies and series that have an IMDb or TMDB ID (from Wikidata). Titles not found are retried after a month.".into(),
                    default_schedule: "0 20 4 * * *".into(),
                }],
                metadata: Some(
                    MetadataSpec::new(PROVIDER, "ČSFD", vec![ItemKind::Movie, ItemKind::Series])
                        .with_people(),
                ),
                external_ids: vec![
                    ExternalIdSpec::new(PROVIDER, "ČSFD")
                        .movie_url("https://www.csfd.cz/film/{id}/")
                        .series_url("https://www.csfd.cz/film/{id}/"),
                ],
                ..Default::default()
            },
            settings: vec![
                spec(
                    ENDPOINT,
                    "Wikidata query service",
                    "Address of the Wikidata SPARQL endpoint (change only for testing).",
                    SettingKind::Url { allow_empty: false },
                    json!(DEFAULT_ENDPOINT),
                    false,
                ),
                spec(
                    BASE_URL,
                    "ČSFD website",
                    "Address of csfd.cz (change only for testing).",
                    SettingKind::Url { allow_empty: false },
                    json!(site::DEFAULT_BASE),
                    false,
                ),
            ],
            ..Default::default()
        }
    }

    async fn on_event(&self, host: &Host, event: DomainEvent) -> ExtResult<()> {
        if let EventPayload::ItemAdded { item_id } = event.payload {
            // unavailable Wikidata does not matter for a new title, the job fills it in
            if let Err(err) = self.csfd.match_new(host, item_id).await {
                tracing::warn!(%item_id, error = %err, "csfd match failed");
            }
        }
        Ok(())
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        let progress = host.task_progress(task.run_id);
        match task.task_id.rsplit('.').next() {
            Some(MATCH_TASK) => self.csfd.match_library(host, &progress).await,
            _ => Err(ExtError::NotFound),
        }
    }

    async fn metadata_search(
        &self,
        host: &Host,
        query: SearchQuery,
    ) -> ExtResult<Vec<MetadataCandidate>> {
        self.csfd.search(host, &query).await
    }

    async fn metadata_fetch(
        &self,
        host: &Host,
        id: ExternalId,
        _lang: Lang,
    ) -> ExtResult<ItemMetadata> {
        // texts are Czech only (MetadataSpec without `languages`)
        self.csfd.metadata(host, &id).await
    }

    /// Poster from ČSFD (the same page as the metadata, from cache).
    async fn metadata_images(&self, host: &Host, id: ExternalId) -> ExtResult<Vec<ImageRef>> {
        let title = self.csfd.title(host, &id).await?;
        Ok(title
            .poster_url
            .into_iter()
            .map(|url| ImageRef {
                kind: ImageKind::Poster,
                url,
                width: Some(1080),
                height: None,
                lang: None,
            })
            .collect())
    }

    async fn metadata_person(
        &self,
        host: &Host,
        id: String,
        _lang: Lang,
    ) -> ExtResult<PersonMetadata> {
        self.csfd.person(host, &id).await
    }
}

fn main() {
    kinovna_plugin_sdk::run(CsfdPlugin::default());
}

#[cfg(test)]
mod live {
    use super::*;

    /// Real csfd.cz (manually: `cargo test -p kinovna-plugin-csfd live -- --ignored --nocapture`).
    #[tokio::test]
    #[ignore = "live csfd.cz"]
    async fn live_search_and_fetch() {
        let site = Site::default();
        let base = site::DEFAULT_BASE;
        for (q, kind) in [("Pelíšky", ItemKind::Movie), ("Most!", ItemKind::Series)] {
            let html = site.search(base, q).await.unwrap();
            let found = parse::search(&html, kind == ItemKind::Series);
            let c = source::candidates(found, q, None, kind);
            for x in c.iter().take(3) {
                println!("{q}: {} {:?} {:?}", x.title, x.year, x.external_id.id);
            }
            let id = &c[0].external_id.id;
            let title = parse::title(&site.overview(base, id).await.unwrap()).unwrap();
            let episodes = if kind == ItemKind::Series {
                Some(site.episodes(base, id).await.unwrap())
            } else {
                None
            };
            let m = source::metadata(id, kind, title, episodes);
            println!(
                "  {} / {:?} {:?} {:?} min, {:?} ({:?}), {:?}, seasons {}, credits {}",
                m.title,
                m.original_title,
                m.year,
                m.runtime_minutes,
                m.rating,
                m.rating_votes,
                m.genres,
                m.seasons.len(),
                m.credits.len()
            );
            assert!(m.overview.is_some());
        }
        let p = parse::creator(&site.creator(base, "3195").await.unwrap()).unwrap();
        println!(
            "{} {:?} {:?}",
            p.name,
            p.birthday,
            p.biography.map(|b| b.len())
        );
    }
}
