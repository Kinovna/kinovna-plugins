//! 1:1 copy of the library from Jellyfin: movies and episodes whose files lie on storage that
//! Kinovna knows (path mapping in settings) are taken over with the title, season and episode exactly
//! as in Jellyfin (`host.library.mirror`): numbering, names, descriptions, images and file tracks.
//! Nothing is matched via TMDB and files are not analyzed again. One direction only: what disappears
//! from Jellyfin stays in Kinovna (the core's library check watches for missing files).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::StreamExt;
use kinovna_extensions::ExtError;
use kinovna_extensions::ExtResult;
use kinovna_extensions::files::FilesHost;
use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::types::ItemKind;
use kinovna_plugin_sdk::{LibraryMirror, MirrorOutcome, MirrorRequest, MirrorStatus, StorageRoot};
use serde::Serialize;
use time::OffsetDateTime;

use crate::client::{Conn, Query};
use crate::mapping::{self, PathMap};
use crate::mirror;
use crate::model::Item;
use crate::state::{self, Failure, Known};
use crate::{IMPORT_LIMIT, Jellyfin, PARALLEL, PATH_MAP};

/// After how many imports to save what the plugin knows (an interrupted job does not lose finished work).
const SAVE_EVERY: usize = 200;
/// Default number of files per run.
pub const DEFAULT_LIMIT: u64 = 200_000;
/// Default number of concurrently analyzed files.
pub const DEFAULT_PARALLEL: u64 = 6;
/// After this many files of a library folder without a root found, automatic mapping gives up.
const MAX_DETECT_MISSES: usize = 3;
/// After this many errors in a row the import ends (e.g. TMDB or storage unavailable).
const MAX_FAILURES_IN_ROW: usize = 15;

#[derive(Debug, Default, Serialize)]
pub struct ImportCounts {
    /// Movie and episode files in Jellyfin.
    pub files: usize,
    pub added: usize,
    /// The file was in the library, items were updated per Jellyfin.
    pub existing: usize,
    /// Unchanged since the last synchronization (skipped).
    pub unchanged: usize,
    /// Seasons and episodes that Jellyfin does not have (a leftover of the TMDB structure), deleted.
    pub removed: usize,
    /// Path outside the mapping.
    pub unmapped: usize,
    /// The file is not in the root at the mapped location.
    pub missing: usize,
    /// Episode without a series or number in Jellyfin.
    pub incomplete: usize,
    pub failed: usize,
    /// Recently failed, will be retried later.
    pub retry_later: usize,
    /// Over the limit of this run, they will be processed next time.
    pub remaining: usize,
    /// Import error reasons and their counts.
    pub errors: std::collections::BTreeMap<String, usize>,
    /// Automatically detected mapping rules (folder in Jellyfin => root).
    pub auto_mapped: Vec<String>,
    /// Import aborted (too many errors in a row).
    pub aborted: Option<String>,
}

/// Soubor k importu.
struct Candidate {
    /// Item ID in Jellyfin.
    item_id: String,
    series_id: Option<String>,
    path: String,
    request: MirrorRequest,
    /// Fingerprint of the Jellyfin data (saved on success).
    fingerprint: String,
}

/// Result of importing one file.
enum Outcome {
    Imported(MirrorOutcome),
    /// The file is not in the root at the mapped location (wrong folder mapping).
    Missing,
    Failed(ExtError),
}

/// Verifies the file is in the root and takes it over.
async fn import_one(host: &kinovna_plugin_sdk::Host, c: &Candidate) -> Outcome {
    let file = &c.request.file;
    match FilesHost::stat(host, file.root_id, &file.rel_path).await {
        Ok(entry) if !entry.dir => {}
        Ok(_) | Err(ExtError::NotFound) | Err(ExtError::Invalid(_)) => return Outcome::Missing,
        Err(err) => return Outcome::Failed(err),
    }
    match LibraryMirror::mirror(host, crate::ID, c.request.clone()).await {
        Ok(outcome) => Outcome::Imported(outcome),
        Err(err) => Outcome::Failed(err),
    }
}

/// Episode that the import did not find in the series metadata.
const NOT_IN_METADATA: &str = "is not in the TMDB metadata";

/// Item fields for the 1:1 copy (texts, dates, IDs, change versions).
const META_FIELDS: &str =
    "ProviderIds,Overview,Genres,OriginalTitle,ProductionYear,CommunityRating,PremiereDate,Etag";

/// Errors after which the file is retried right away (not only after 24 h): caused by wrong folder mapping
/// or concurrent imports in an older plugin version.
const RETRY_NOW: [&str; 4] = [
    "does not exist",
    "Duplicate entry",
    "Deadlock",
    "internal error",
];

/// Import order: whole titles together (a series from the first episode). First finish titles
/// that are already partially in Kinovna, then movies (title = one file, the library grows fastest),
/// then other series; within a group in the order added to Jellyfin.
fn order(todo: &mut [Candidate], known: &Known) {
    let mut first_seen: HashMap<String, usize> = HashMap::new();
    for (i, c) in todo.iter().enumerate() {
        first_seen.entry(c.title_key().to_owned()).or_insert(i);
    }
    todo.sort_by_cached_key(|c| {
        let key = c.title_key();
        let tier = if known.items.contains_key(key) {
            0
        } else if c.request.title.kind == ItemKind::Movie {
            1
        } else {
            2
        };
        (
            tier,
            first_seen[key],
            c.request.season.as_ref().map_or(0, |s| s.number),
            c.request.episode.as_ref().map_or(0, |e| e.number),
        )
    });
}

impl Candidate {
    /// Title in Jellyfin: the series of an episode, otherwise the movie.
    fn title_key(&self) -> &str {
        self.series_id.as_deref().unwrap_or(&self.item_id)
    }
}

impl Jellyfin {
    /// Series in Jellyfin (ID → item with external IDs, texts and images).
    pub async fn series(&self, conn: &Conn<'_>) -> ExtResult<HashMap<String, Item>> {
        self.by_id(conn, "Series").await
    }

    /// Items of kind `types` by ID (metadata for the copy).
    async fn by_id(
        &self,
        conn: &Conn<'_>,
        types: &'static str,
    ) -> ExtResult<HashMap<String, Item>> {
        Ok(conn
            .items(&Query {
                types,
                fields: META_FIELDS,
                images: true,
                ..Default::default()
            })
            .await?
            .into_iter()
            .map(|s| (s.id.clone(), s))
            .collect())
    }

    /// Path mapping per settings; rule errors go to the log.
    async fn path_map(&self, roots: &[StorageRoot]) -> ExtResult<PathMap> {
        let text = self.host.setting_str(PATH_MAP).await?.unwrap_or_default();
        let (map, errors) = PathMap::parse(&text, roots);
        for error in errors {
            self.host
                .log("warn", &format!("path mapping: {error}"))
                .await;
        }
        Ok(map)
    }

    /// Finds the root under which the file exists (longest path tail) and learns the rule.
    /// If the path tail is in several roots, [`mapping::pick_root`] decides.
    async fn detect(
        &self,
        map: &mut PathMap,
        roots: &[StorageRoot],
        used: &mut Vec<uuid::Uuid>,
        path: &str,
    ) -> Option<String> {
        for (prefix, tail) in mapping::splits(path) {
            let mut found = Vec::new();
            for root in roots {
                if let Ok(entry) = FilesHost::stat(&self.host, root.id, &tail).await
                    && !entry.dir
                {
                    found.push(root);
                }
            }
            let Some(root) = mapping::pick_root(&prefix, &found, used) else {
                continue;
            };
            map.learn(&prefix, root.id);
            used.push(root.id);
            let shown = if prefix.is_empty() {
                "/"
            } else {
                prefix.as_str()
            };
            let rule = format!("{shown} => {}", root.name);
            self.host
                .log("info", &format!("automatic path mapping: {rule}"))
                .await;
            return Some(rule);
        }
        None
    }

    pub async fn import_library(
        &self,
        conn: &Conn<'_>,
        series: &HashMap<String, Item>,
        known: &mut Known,
        progress: &dyn ProgressReporter,
    ) -> ExtResult<ImportCounts> {
        let mut counts = ImportCounts::default();
        let roots = FilesHost::roots(&self.host).await?;
        if roots.is_empty() {
            counts.aborted = Some("Kinovna has no active storage root".into());
            return Ok(counts);
        }
        let mut map = self.path_map(&roots).await?;
        // Jellyfin library folders: where automatic mapping failed, it is not tried again
        let mut folders: Vec<String> = conn
            .library_folders()
            .await
            .unwrap_or_default()
            .into_iter()
            .map(|f| f.replace('\\', "/").trim_end_matches('/').to_owned())
            .collect();
        folders.sort_by_key(|f| std::cmp::Reverse(f.len()));
        let mut misses: HashMap<String, usize> = HashMap::new();
        let mut used_roots = Vec::new();
        // errors caused by earlier wrong mapping or concurrent imports are retried right away; episodes
        // that an older version did not find in the TMDB numbering, once after the update (now also by date)
        known.failed.retain(|_, f| {
            !RETRY_NOW.iter().any(|m| f.error.contains(m))
                && !(f.version != env!("CARGO_PKG_VERSION") && f.error.contains(NOT_IN_METADATA))
        });
        let limit = self
            .host
            .setting(IMPORT_LIMIT)
            .await?
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_LIMIT) as usize;
        let items = conn
            .items(&Query {
                types: "Movie,Episode",
                fields: "ProviderIds,Path,MediaSources,Overview,Genres,OriginalTitle,ProductionYear,CommunityRating,PremiereDate,Etag,DateCreated",
                images: true,
                ..Default::default()
            })
            .await?;
        let seasons = self.by_id(conn, "Season").await?;
        let base = conn.base().to_owned();

        let now = OffsetDateTime::now_utc();
        let mut todo: Vec<Candidate> = Vec::new();
        // a file with several episodes has an item for each in Jellyfin: imported once
        let mut seen = std::collections::HashSet::new();
        for item in &items {
            for path in item.file_paths() {
                counts.files += 1;
                if !seen.insert(path) {
                    continue;
                }
                let fingerprint = mirror::fingerprint(item, series, &seasons);
                if known.mirrored.get(path) == Some(&fingerprint) {
                    counts.unchanged += 1;
                    continue;
                }
                let target = match map.map(path) {
                    Some(t) => Some(t),
                    None => {
                        let normalized = path.replace('\\', "/");
                        let folder = folders
                            .iter()
                            .find(|f| normalized.starts_with(f.as_str()))
                            .cloned()
                            .unwrap_or_default();
                        if misses.get(&folder).copied().unwrap_or(0) >= MAX_DETECT_MISSES {
                            None
                        } else if let Some(rule) =
                            self.detect(&mut map, &roots, &mut used_roots, path).await
                        {
                            counts.auto_mapped.push(rule);
                            map.map(path)
                        } else {
                            *misses.entry(folder).or_default() += 1;
                            None
                        }
                    }
                };
                let Some(target) = target else {
                    counts.unmapped += 1;
                    continue;
                };
                match mirror::request(&base, item, path, series, &seasons, target) {
                    Ok(_) if known.recently_failed(path, now) => counts.retry_later += 1,
                    Ok(request) => todo.push(Candidate {
                        item_id: item.id.clone(),
                        series_id: item.series_id.clone(),
                        path: path.to_owned(),
                        request,
                        fingerprint,
                    }),
                    Err("unsupported") => {}
                    Err(_) => counts.incomplete += 1,
                }
            }
        }
        order(&mut todo, known);
        if todo.len() > limit {
            counts.remaining = todo.len() - limit;
            todo.truncate(limit);
        }

        let parallel = self
            .host
            .setting(PARALLEL)
            .await?
            .and_then(|v| v.as_u64())
            .unwrap_or(DEFAULT_PARALLEL)
            .clamp(1, 16) as usize;
        let total = todo.len().max(1);

        // different titles concurrently, episodes of one series one after another (otherwise database locks)
        let mut groups: Vec<Vec<Candidate>> = Vec::new();
        for c in todo {
            match groups.last_mut() {
                Some(g) if g[0].title_key() == c.title_key() => g.push(c),
                _ => groups.push(vec![c]),
            }
        }
        let host = &self.host;
        let stop = AtomicBool::new(false);
        let removed = std::sync::atomic::AtomicUsize::new(0);
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(Candidate, Outcome)>();
        let producer = {
            let stop = &stop;
            let removed = &removed;
            async move {
                futures_util::stream::iter(groups)
                    .map(|group| {
                        let tx = tx.clone();
                        async move {
                            let mut title = None;
                            for c in group {
                                if stop.load(Ordering::Relaxed) {
                                    return;
                                }
                                let outcome = import_one(host, &c).await;
                                if let (Outcome::Imported(o), ItemKind::Series) =
                                    (&outcome, c.request.title.kind)
                                {
                                    title = Some(o.title_id);
                                }
                                let _ = tx.send((c, outcome));
                            }
                            // the whole series went through: episodes and seasons Jellyfin does not have are removed
                            if let Some(title) = title {
                                match LibraryMirror::finish_title(host, crate::ID, title).await {
                                    Ok(n) => removed.fetch_add(n as usize, Ordering::Relaxed),
                                    Err(err) => {
                                        host.log(
                                            "warn",
                                            &format!("cleanup of {title} failed: {err}"),
                                        )
                                        .await;
                                        0
                                    }
                                };
                            }
                        }
                    })
                    .buffer_unordered(parallel)
                    .for_each(|()| async {})
                    .await;
                drop(tx);
            }
        };
        let consumer = async {
            let mut done = 0;
            let mut failures_in_row = 0;
            while let Some((c, outcome)) = rx.recv().await {
                done += 1;
                progress.report(done as f64 / total as f64);
                match outcome {
                    Outcome::Imported(outcome) => {
                        failures_in_row = 0;
                        match outcome.status {
                            MirrorStatus::Added => counts.added += 1,
                            MirrorStatus::Updated => counts.existing += 1,
                        }
                        known.failed.remove(&c.path);
                        known.mirrored.insert(c.path.clone(), c.fingerprint.clone());
                        known.items.insert(c.item_id, outcome.item_id);
                        if let Some(series_id) = c.series_id {
                            known.items.insert(series_id, outcome.title_id);
                        }
                    }
                    Outcome::Missing => {
                        counts.missing += 1;
                        if counts.missing <= 5 {
                            self.host
                                .log(
                                    "warn",
                                    &format!(
                                        "{} is not at {} in the storage root (check the folder mapping)",
                                        c.path, c.request.file.rel_path
                                    ),
                                )
                                .await;
                        }
                    }
                    Outcome::Failed(err) => {
                        counts.failed += 1;
                        let reason = err.to_string();
                        self.host
                            .log("warn", &format!("import of {} failed: {reason}", c.path))
                            .await;
                        *counts.errors.entry(reason.clone()).or_default() += 1;
                        known.failed.insert(
                            c.path,
                            Failure {
                                at: OffsetDateTime::now_utc(),
                                error: reason,
                                version: env!("CARGO_PKG_VERSION").into(),
                            },
                        );
                        // an error of one file (invalid, missing episode metadata) does not
                        // stop the import, a repeated service error does
                        if !matches!(err, ExtError::Invalid(_) | ExtError::NotFound) {
                            failures_in_row += 1;
                        }
                        if matches!(err, ExtError::Unauthorized(_))
                            || failures_in_row >= MAX_FAILURES_IN_ROW
                        {
                            counts.aborted =
                                Some(format!("stopped after repeated errors, last: {err}"));
                            stop.store(true, Ordering::Relaxed);
                        }
                    }
                }
                if done % SAVE_EVERY == 0
                    && let Err(err) = state::save_known(&self.host, known).await
                {
                    self.host
                        .log("warn", &format!("cannot save sync state: {err}"))
                        .await;
                }
            }
        };
        tokio::join!(producer, consumer);
        counts.removed = removed.load(Ordering::Relaxed);
        state::save_known(&self.host, known).await?;
        progress.report(1.0);
        Ok(counts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mapping::Target;
    use uuid::Uuid;

    fn item(json: &str) -> Item {
        serde_json::from_str(json).unwrap()
    }

    fn target() -> Target {
        Target {
            root_id: Uuid::nil(),
            rel_path: "a.mkv".into(),
        }
    }

    #[test]
    fn orders_whole_titles_started_first() {
        let mut series = HashMap::new();
        for id in ["A", "B"] {
            series.insert(
                id.to_owned(),
                item(&format!(r#"{{"Id":"{id}","Type":"Series","Name":"{id}"}}"#)),
            );
        }
        let seasons = HashMap::new();
        let c = |id: &str, show: Option<&str>, season: u16, episode: u16| {
            let json = match show {
                Some(s) => format!(
                    r#"{{"Id":"{id}","Type":"Episode","Name":"{id}","SeriesId":"{s}","ParentIndexNumber":{season},"IndexNumber":{episode}}}"#
                ),
                None => format!(r#"{{"Id":"{id}","Type":"Movie","Name":"{id}"}}"#),
            };
            let it = item(&json);
            Candidate {
                item_id: id.into(),
                series_id: show.map(Into::into),
                path: id.into(),
                request: mirror::request("http://jf", &it, id, &series, &seasons, target())
                    .unwrap(),
                fingerprint: String::new(),
            }
        };
        let mut todo = vec![
            c("a2", Some("A"), 1, 2),
            c("m", None, 0, 0),
            c("b1", Some("B"), 1, 1),
            c("a1", Some("A"), 1, 1),
            c("b0", Some("B"), 0, 1),
        ];
        let mut known = Known::default();
        known.items.insert("B".into(), Uuid::nil());
        order(&mut todo, &known);
        let ids: Vec<&str> = todo.iter().map(|c| c.item_id.as_str()).collect();
        assert_eq!(ids, vec!["b0", "b1", "m", "a1", "a2"]);
    }

    #[test]
    fn mirrors_items_as_jellyfin_has_them() {
        let mut series = HashMap::new();
        series.insert(
            "s1".to_owned(),
            item(
                r#"{"Id":"s1","Type":"Series","Name":"Specialisté","ProductionYear":2017,
                    "ProviderIds":{"Tmdb":"70503","Tvdb":"331"},"ImageTags":{"Primary":"t1"}}"#,
            ),
        );
        let mut seasons = HashMap::new();
        seasons.insert(
            "se3".to_owned(),
            item(r#"{"Id":"se3","Type":"Season","Name":"Série 3","IndexNumber":3}"#),
        );
        let ep = item(
            r#"{"Id":"e","Type":"Episode","Name":"Vražda v Bohnicích","SeriesId":"s1","SeasonId":"se3",
                "ParentIndexNumber":3,"IndexNumber":22,"PremiereDate":"2019-03-01T00:00:00.0000000Z",
                "ImageTags":{"Primary":"x"},
                "MediaSources":[{"Path":"/m/a.mkv","Protocol":"File","Container":"mkv","Size":10,
                  "RunTimeTicks":36000000000,"MediaStreams":[{"Type":"Video","Index":0,"Codec":"h264","Level":41}]}]}"#,
        );
        let r = mirror::request("http://jf", &ep, "/m/a.mkv", &series, &seasons, target()).unwrap();
        // Jellyfin numbering and texts (TMDB differs), no matching
        assert_eq!(r.title.meta.title, "Specialisté");
        assert_eq!(
            r.title.external_ids.get("tmdb").map(String::as_str),
            Some("70503")
        );
        assert_eq!(
            r.season.as_ref().map(|s| (s.number, s.meta.title.as_str())),
            Some((3, "Série 3"))
        );
        let e = r.episode.as_ref().unwrap();
        assert_eq!(
            (e.number, e.meta.title.as_str()),
            (22, "Vražda v Bohnicích")
        );
        assert_eq!(e.meta.air_date.as_deref(), Some("2019-03-01"));
        assert_eq!(e.meta.images[0].kind, "still");
        assert_eq!(
            e.meta.images[0].url,
            "http://jf/Items/e/Images/Primary?tag=x"
        );
        assert_eq!(r.file.duration_ms, Some(3_600_000));
        assert_eq!(r.file.streams[0].codec, "h264");

        // an episode without a series or number is not taken over
        let orphan = item(r#"{"Id":"o","Type":"Episode","SeriesId":"x","IndexNumber":1}"#);
        assert!(mirror::request("http://jf", &orphan, "p", &series, &seasons, target()).is_err());
        let unnumbered = item(r#"{"Id":"u","Type":"Episode","SeriesId":"s1"}"#);
        assert!(
            mirror::request("http://jf", &unnumbered, "p", &series, &seasons, target()).is_err()
        );
    }
}
