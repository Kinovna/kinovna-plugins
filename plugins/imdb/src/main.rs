//! IMDb as a Kinovna plugin: a metadata source for movies and series from the official IMDb datasets.
//!
//! Search and matching of titles that TMDB does not know or cannot distinguish (core fallback and manual matching).
//! The imdb.com website is not read: the data comes from the datasets for non-commercial use
//! (<https://datasets.imdbws.com/>), which the job downloads once a week and converts into a compact
//! index in the plugin's data directory. The datasets have no plot or images; those (and the age rating)
//! are added by the OMDb API, if the administrator enters its key.

mod build;
mod genres;
mod index;
mod names;
mod omdb;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use kinovna_extensions::jobs::ProgressReporter;
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::{ExternalId, ItemKind, Lang};
use kinovna_plugin_sdk::kit::{flag, spec};
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, Credit, CreditKind, CreditPerson, EpisodeMetadata, ExtError, ExtResult, Host,
    ImageKind, ImageRef, ItemMetadata, MetadataCandidate, MetadataSpec, Plugin, PluginInfo,
    SearchQuery, SeasonMetadata, SettingKind, TaskRun, TaskSpec, async_trait,
};
use serde_json::json;
use tokio::io::AsyncWriteExt;
use tokio::sync::{Mutex, RwLock};

use crate::build::{
    CAST_DATASETS, DATASETS, JOBS, Sources, Stats, format_nconst, format_tconst, parse_tconst,
};
use crate::genres::Language;
use crate::index::{CreditRow, EpisodeRow, Index, Title};
use crate::omdb::{Omdb, OmdbTitle};

pub const ID: &str = "imdb";
/// External ID provider (`tt0109830`).
pub const PROVIDER: &str = "imdb";
pub const UPDATE_TASK: &str = "update";

pub const OMDB_KEY: &str = "plugin.imdb.omdb_api_key";
pub const DATASETS_URL: &str = "plugin.imdb.datasets_url";
pub const OMDB_URL: &str = "plugin.imdb.omdb_url";
pub const CAST: &str = "plugin.imdb.cast";
pub const DEFAULT_DATASETS_URL: &str = "https://datasets.imdbws.com";

/// At most this many search results.
const SEARCH_LIMIT: usize = 20;
/// Share of the download in the job progress (the rest is the index build).
const DOWNLOAD_SHARE: f64 = 0.4;
const NOT_READY: &str =
    "IMDb data are not downloaded yet, run the task Update IMDb data (it may take a few minutes)";
const UPDATING: &str = "IMDb data are being downloaded and indexed, try again in a few minutes";
/// How many actors a title stores and how many creators per job (as with TMDB, per [`JOBS`]).
const MAX_CAST: usize = 25;
const CREW_LIMITS: [usize; 9] = [0, 3, 3, 3, 2, 2, 2, 2, 3];
/// After a failed automatic data download the next attempt starts no sooner than this.
const AUTO_RETRY: Duration = Duration::from_secs(3600);
const DESCRIPTION: &str = "IMDb as a metadata source for movies and series: search and match titles that TMDB does not know, with Czech, Slovak and English titles, ratings, seasons and episodes from the official IMDb datasets (non-commercial use). With a free OMDb API key it also adds plots, posters and age ratings.";
const USER_AGENT: &str = concat!(
    "Kinovna-IMDb/",
    env!("CARGO_PKG_VERSION"),
    " (home media server; https://github.com/Kinovna/kinovna)"
);

/// Progress reporting (0-1).
type Report = Arc<dyn Fn(f64) + Send + Sync>;

/// Plugin settings.
#[derive(Debug, Clone)]
struct Config {
    datasets_url: String,
    omdb_url: String,
    omdb_key: Option<String>,
    /// Also download the cast (`title.principals`, `name.basics`).
    cast: bool,
}

impl Config {
    async fn read(host: &Host) -> Self {
        let get = async |key: &str| {
            host.setting_str(key)
                .await
                .ok()
                .flatten()
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
        };
        Self {
            datasets_url: get(DATASETS_URL)
                .await
                .unwrap_or_else(|| DEFAULT_DATASETS_URL.into()),
            omdb_url: get(OMDB_URL)
                .await
                .unwrap_or_else(|| omdb::DEFAULT_URL.into()),
            omdb_key: get(OMDB_KEY).await,
            cast: host
                .setting(CAST)
                .await
                .ok()
                .flatten()
                .and_then(|v| v.as_bool())
                .unwrap_or(false),
        }
    }
}

/// Sets the flag and returns it when dropped.
struct Flag<'a>(&'a AtomicBool);

impl Drop for Flag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

fn io_err(context: &str) -> impl Fn(std::io::Error) -> ExtError + '_ {
    move |e| ExtError::Other(format!("{context}: {e}"))
}

/// Episode title; for unnamed ones IMDb gives "Episode #1.2" (then a generic title in the language).
fn episode_title(title: &str, number: u16, lang: Language) -> String {
    let t = title.trim();
    let generic = t
        .strip_prefix("Episode #")
        .is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit() || c == '.'));
    if t.is_empty() || generic {
        match lang {
            Language::En => format!("Episode {number}"),
            Language::Cs => format!("Epizoda {number}"),
            Language::Sk => format!("Epizóda {number}"),
        }
    } else {
        t.to_owned()
    }
}

/// Season title in a language (as with TMDB: "Řada 1", "Speciály").
fn season_title(number: u16, lang: Language) -> String {
    match (number, lang) {
        (0, Language::En) => "Specials".into(),
        (0, Language::Cs) => "Speciály".into(),
        (0, Language::Sk) => "Špeciály".into(),
        (n, Language::En) => format!("Season {n}"),
        (n, Language::Cs) => format!("Řada {n}"),
        (n, Language::Sk) => format!("Séria {n}"),
    }
}

/// Episodes (sorted) → seasons; duplicate episode numbers in a season are skipped.
fn seasons(rows: Vec<EpisodeRow>, lang: Language) -> Vec<SeasonMetadata> {
    let mut out: Vec<SeasonMetadata> = Vec::new();
    for row in rows {
        if out.last().is_none_or(|s| s.season_number != row.season) {
            out.push(SeasonMetadata {
                season_number: row.season,
                title: season_title(row.season, lang),
                overview: None,
                poster_url: None,
                episodes: Vec::new(),
            });
        }
        let season = out.last_mut().expect("season pushed above");
        if season
            .episodes
            .last()
            .is_some_and(|e| e.episode_number == row.episode)
        {
            continue;
        }
        season.episodes.push(EpisodeMetadata {
            season_number: row.season,
            episode_number: row.episode,
            title: episode_title(&row.title, row.episode, lang),
            overview: None,
            runtime_minutes: row.runtime,
            // the datasets have only a year, the date is not made up
            air_date: None,
            still_url: None,
        });
    }
    out
}

/// Cast from the index: actors (with a role) and creators by job, most important first.
fn credits(rows: Vec<CreditRow>) -> Vec<Credit> {
    let mut counts = [0usize; JOBS.len()];
    let mut out = Vec::new();
    for row in rows {
        let job = row.job as usize;
        let limit = if job == 0 {
            MAX_CAST
        } else {
            CREW_LIMITS.get(job).copied().unwrap_or(0)
        };
        if job >= JOBS.len() || counts[job] >= limit {
            continue;
        }
        let order = counts[job] as u16;
        counts[job] += 1;
        out.push(Credit {
            person: CreditPerson {
                id: format_nconst(row.person),
                name: row.name,
                profile_url: None,
            },
            kind: if job == 0 {
                CreditKind::Cast
            } else {
                CreditKind::Crew
            },
            character: (job == 0 && !row.role.is_empty()).then_some(row.role),
            job: (job > 0).then(|| JOBS[job].to_owned()),
            order,
        });
    }
    out
}

fn kind_of(title: &Title) -> ItemKind {
    if title.series {
        ItemKind::Series
    } else {
        ItemKind::Movie
    }
}

fn external_id(title: &Title) -> ExternalId {
    ExternalId {
        provider: PROVIDER.into(),
        kind: kind_of(title),
        id: format_tconst(title.id),
    }
}

/// Plugin core: index, data download and OMDb (without a dependency on the server connection).
struct Imdb {
    /// Plugin data directory.
    data: PathBuf,
    http: reqwest::Client,
    omdb: Omdb,
    index: RwLock<Option<Arc<Index>>>,
    load: Mutex<()>,
    updating: AtomicBool,
    /// Automatic data download: running, or the earliest time it may run again (after a failure).
    auto: Mutex<AutoState>,
}

#[derive(Default)]
enum AutoState {
    #[default]
    Idle,
    Running,
    RetryAfter(Instant),
}

impl Imdb {
    fn new(data: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(30))
            .read_timeout(Duration::from_secs(120))
            .build()
            .expect("reqwest client");
        Self {
            data,
            omdb: Omdb::new(http.clone()),
            http,
            index: RwLock::new(None),
            load: Mutex::new(()),
            updating: AtomicBool::new(false),
            auto: Mutex::new(AutoState::Idle),
        }
    }

    /// Loaded index (loaded from disk the first time); `None` = the data is not downloaded yet, or the
    /// index on disk is corrupted (then it is downloaded again, the plugin does not wait for the weekly job).
    async fn index(&self) -> ExtResult<Option<Arc<Index>>> {
        if let Some(index) = self.index.read().await.clone() {
            return Ok(Some(index));
        }
        let _guard = self.load.lock().await;
        if let Some(index) = self.index.read().await.clone() {
            return Ok(Some(index));
        }
        let Some(dir) = index::current_dir(&self.data) else {
            return Ok(None);
        };
        match Self::load_dir(dir.clone()).await {
            Ok(index) => {
                let index = Arc::new(index);
                *self.index.write().await = Some(Arc::clone(&index));
                Ok(Some(index))
            }
            Err(err) => {
                tracing::warn!(dir = %dir.display(), error = %err, "IMDb index is damaged, it will be downloaded again");
                Ok(None)
            }
        }
    }

    async fn load_dir(dir: PathBuf) -> ExtResult<Index> {
        tokio::task::spawn_blocking(move || Index::load(&dir))
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .map_err(io_err("cannot read the IMDb index"))
    }

    /// Downloads one dataset to `dest` (via a temporary file).
    async fn download(
        &self,
        url: &str,
        dest: &Path,
        report: &(dyn Fn(f64) + Send + Sync),
    ) -> ExtResult<()> {
        let res = self
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("IMDb datasets: {e}")))?;
        if !res.status().is_success() {
            return Err(ExtError::Unavailable(format!(
                "IMDb datasets: HTTP {} for {url}",
                res.status()
            )));
        }
        let total = res.content_length().unwrap_or(0);
        let part = dest.with_extension("part");
        let mut file = tokio::fs::File::create(&part)
            .await
            .map_err(io_err("cannot write IMDb data"))?;
        let mut res = res;
        let mut done = 0u64;
        while let Some(chunk) = res
            .chunk()
            .await
            .map_err(|e| ExtError::Unavailable(format!("IMDb datasets: {e}")))?
        {
            file.write_all(&chunk)
                .await
                .map_err(io_err("cannot write IMDb data"))?;
            done += chunk.len() as u64;
            if total > 0 {
                report((done as f64 / total as f64).min(1.0));
            }
        }
        file.flush()
            .await
            .map_err(io_err("cannot write IMDb data"))?;
        drop(file);
        tokio::fs::rename(&part, dest)
            .await
            .map_err(io_err("cannot write IMDb data"))
    }

    /// Downloads the datasets, builds a new index, switches to it and deletes old versions.
    async fn update(&self, datasets_url: &str, cast: bool, report: Report) -> ExtResult<Stats> {
        if self.updating.swap(true, Ordering::SeqCst) {
            return Err(ExtError::Unavailable(
                "IMDb data update is already running".into(),
            ));
        }
        let _flag = Flag(&self.updating);
        let downloads = self.data.join("download");
        tokio::fs::create_dir_all(&downloads)
            .await
            .map_err(io_err("cannot create the IMDb data directory"))?;
        let result = self
            .download_and_build(datasets_url, cast, &downloads, report)
            .await;
        let _ = tokio::fs::remove_dir_all(&downloads).await;
        let (dir, stats) = result?;
        let index = Self::load_dir(dir.clone()).await?;
        index::publish(&self.data, &dir).map_err(io_err("cannot switch the IMDb index"))?;
        *self.index.write().await = Some(Arc::new(index));
        index::cleanup(&self.data, &dir);
        Ok(stats)
    }

    async fn download_and_build(
        &self,
        datasets_url: &str,
        cast: bool,
        downloads: &Path,
        report: Report,
    ) -> ExtResult<(PathBuf, Stats)> {
        let base = datasets_url.trim_end_matches('/');
        let mut names: Vec<&str> = DATASETS.to_vec();
        if cast {
            names.extend(CAST_DATASETS);
        }
        let count = names.len() as f64;
        for (i, name) in names.iter().enumerate() {
            let r = Arc::clone(&report);
            let part = move |p: f64| r(DOWNLOAD_SHARE * (i as f64 + p) / count);
            self.download(&format!("{base}/{name}"), &downloads.join(name), &part)
                .await?;
        }
        let out = index::new_dir(&self.data).map_err(io_err("cannot create the IMDb index"))?;
        let sources = Sources::in_dir(downloads);
        let (dir, r) = (out.clone(), Arc::clone(&report));
        let built = tokio::task::spawn_blocking(move || {
            build::build(&sources, &dir, &move |p| {
                r(DOWNLOAD_SHARE + (1.0 - DOWNLOAD_SHARE) * p)
            })
        })
        .await
        .map_err(|e| ExtError::Other(e.to_string()))?;
        match built {
            Ok(stats) => {
                tracing::info!(
                    movies = stats.movies,
                    series = stats.series,
                    episodes = stats.episodes,
                    credits = stats.credits,
                    "IMDb index built"
                );
                Ok((out, stats))
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&out);
                Err(ExtError::Other(format!(
                    "cannot build the IMDb index (damaged download?): {e}"
                )))
            }
        }
    }

    fn search(&self, index: &Index, query: &SearchQuery) -> Vec<MetadataCandidate> {
        // the query language only for the displayed title: all names of the title are searched
        let series = match query.kind {
            ItemKind::Movie => false,
            ItemKind::Series => true,
            _ => return Vec::new(),
        };
        index
            .search(&query.query, series, query.year, SEARCH_LIMIT)
            .into_iter()
            .map(|t| {
                let title = t.title(query.lang.as_str()).to_owned();
                MetadataCandidate {
                    external_id: external_id(t),
                    original_title: t.original_for(&title),
                    title,
                    year: t.start,
                    overview: None,
                    poster_url: None,
                }
            })
            .collect()
    }

    async fn omdb(&self, config: &Config, imdb_id: &str) -> Option<OmdbTitle> {
        let key = config.omdb_key.as_deref()?;
        self.omdb.title(&config.omdb_url, key, imdb_id).await
    }

    async fn fetch(
        &self,
        index: Arc<Index>,
        config: &Config,
        id: &ExternalId,
        lang: &Lang,
    ) -> ExtResult<ItemMetadata> {
        let tconst = parse_tconst(&id.id).ok_or(ExtError::NotFound)?;
        let title = index.get(tconst).ok_or(ExtError::NotFound)?.clone();
        // a movie under a series ID (and vice versa) is not the title the core wants
        if kind_of(&title) != id.kind {
            return Err(ExtError::NotFound);
        }
        let language = Language::of(lang.as_str());
        let (episode_rows, credit_rows) = {
            let (index, t) = (Arc::clone(&index), title.clone());
            tokio::task::spawn_blocking(move || {
                let episodes = if t.series {
                    index.episodes(&t)?
                } else {
                    Vec::new()
                };
                Ok::<_, std::io::Error>((episodes, index.credits(&t)?))
            })
            .await
            .map_err(|e| ExtError::Other(e.to_string()))?
            .map_err(io_err("cannot read the IMDb index"))?
        };
        let seasons = seasons(episode_rows, language);
        let omdb = self
            .omdb(config, &format_tconst(tconst))
            .await
            .unwrap_or_default();
        let shown = title.title(lang.as_str()).to_owned();
        Ok(ItemMetadata {
            external_id: external_id(&title),
            kind: kind_of(&title),
            original_title: title.original_for(&shown),
            title: shown,
            year: title.start,
            overview: omdb.plot(),
            runtime_minutes: title.runtime.or_else(|| omdb.runtime_minutes()),
            genres: genres::localized(&title.genre_list(), title.series, language),
            other_ids: Vec::new(),
            seasons,
            age_rating: omdb.age(),
            adult: false,
            rating: title.rating,
            rating_votes: (title.votes > 0).then_some(title.votes),
            credits: credits(credit_rows),
        })
    }

    async fn images(&self, config: &Config, id: &ExternalId) -> Vec<ImageRef> {
        let Some(tconst) = parse_tconst(&id.id) else {
            return Vec::new();
        };
        self.omdb(config, &format_tconst(tconst))
            .await
            .and_then(|t| t.poster())
            .map(|url| ImageRef {
                kind: ImageKind::Poster,
                url,
                // OMDb gives the poster `_SX300`
                width: Some(300),
                height: None,
                lang: None,
            })
            .into_iter()
            .collect()
    }
}

struct ImdbPlugin {
    imdb: Arc<Imdb>,
}

impl ImdbPlugin {
    /// Index ready for use; if it is not there yet, starts a background data download.
    async fn ready(&self, host: &Host) -> ExtResult<Arc<Index>> {
        if let Some(index) = self.imdb.index().await? {
            return Ok(index);
        }
        Err(ExtError::Unavailable(
            self.start_download(host).await.into(),
        ))
    }

    /// Starts the data download in the background if it is not already running (job and automatic) and an hour has
    /// passed since the failed attempt. Returns a message for the user.
    async fn start_download(&self, host: &Host) -> &'static str {
        if self.imdb.updating.load(Ordering::SeqCst) {
            return UPDATING;
        }
        {
            let mut auto = self.imdb.auto.lock().await;
            match *auto {
                AutoState::Running => return UPDATING,
                AutoState::RetryAfter(at) if Instant::now() < at => return NOT_READY,
                _ => *auto = AutoState::Running,
            }
        }
        let (imdb, host) = (Arc::clone(&self.imdb), host.clone());
        tokio::spawn(async move {
            let config = Config::read(&host).await;
            host.log("info", "IMDb data are missing, downloading them now")
                .await;
            let result = imdb
                .update(&config.datasets_url, config.cast, Arc::new(|_| {}))
                .await;
            let mut auto = imdb.auto.lock().await;
            *auto = match result {
                Ok(_) => AutoState::Idle,
                Err(err) => {
                    tracing::warn!(error = %err, "IMDb data download failed, next try in an hour");
                    AutoState::RetryAfter(Instant::now() + AUTO_RETRY)
                }
            };
        });
        UPDATING
    }
}

fn check_provider(id: &ExternalId) -> ExtResult<()> {
    if id.provider == PROVIDER {
        Ok(())
    } else {
        Err(ExtError::Invalid(format!(
            "IMDb plugin does not know {} IDs",
            id.provider
        )))
    }
}

#[async_trait]
impl Plugin for ImdbPlugin {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "IMDb".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: DESCRIPTION.into(),
            author: "Kinovna".into(),
            homepage: "https://www.imdb.com".into(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![permissions::NETWORK.into()],
            capabilities: Capabilities {
                tasks: vec![TaskSpec {
                    id: UPDATE_TASK.into(),
                    name: "Update IMDb data".into(),
                    description: "Downloads the official IMDb datasets (about 1 GB, with cast and crew about 2 GB) and rebuilds the local title index used for searching and matching.".into(),
                    default_schedule: "0 0 5 * * 1".into(),
                }],
                // titles, genres and season names in Czech, Slovak and English: the core downloads
                // translations for all UI languages
                metadata: Some(
                    MetadataSpec::new(PROVIDER, "IMDb", vec![ItemKind::Movie, ItemKind::Series])
                        .with_languages(),
                ),
                ..Default::default()
            },
            settings: vec![
                spec(
                    OMDB_KEY,
                    "OMDb API key",
                    "Free key from omdbapi.com. Adds plots, posters and age ratings to titles from IMDb.",
                    SettingKind::String { max_len: Some(64) },
                    json!(""),
                    true,
                ),
                flag(
                    CAST,
                    "Cast and crew",
                    "Also download the IMDb cast and crew datasets (about 1 GB more, used at the next data update): main actors with their roles, directors, writers, composers and producers of titles from IMDb.",
                    false,
                ),
                spec(
                    DATASETS_URL,
                    "IMDb datasets",
                    "Address of the IMDb datasets (change only for testing).",
                    SettingKind::Url { allow_empty: false },
                    json!(DEFAULT_DATASETS_URL),
                    false,
                ),
                spec(
                    OMDB_URL,
                    "OMDb API",
                    "Address of the OMDb API (change only for testing).",
                    SettingKind::Url { allow_empty: false },
                    json!(omdb::DEFAULT_URL),
                    false,
                ),
            ],
            ..Default::default()
        }
    }

    /// After startup loads the index into memory (the first search in a scan then does not wait), and when data is missing
    /// or corrupted, starts downloading it right away.
    async fn started(&self, host: &Host) -> ExtResult<()> {
        let (imdb, host) = (Arc::clone(&self.imdb), host.clone());
        let plugin = ImdbPlugin {
            imdb: Arc::clone(&imdb),
        };
        tokio::spawn(async move {
            match imdb.index().await {
                Ok(Some(_)) => {}
                Ok(None) => {
                    plugin.start_download(&host).await;
                }
                Err(err) => tracing::warn!(error = %err, "IMDb index could not be loaded"),
            }
        });
        Ok(())
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        if task.task_id.rsplit('.').next() != Some(UPDATE_TASK) {
            return Err(ExtError::NotFound);
        }
        let config = Config::read(host).await;
        let progress = Arc::new(host.task_progress(task.run_id));
        let report: Report = Arc::new(move |p| progress.report(p));
        let stats = self
            .imdb
            .update(&config.datasets_url, config.cast, report)
            .await?;
        Ok(TaskOutcome {
            message: format!(
                "IMDb index has {} movies and {} series with {} episodes and {} cast and crew entries",
                stats.movies, stats.series, stats.episodes, stats.credits
            ),
            result: json!({
                "movies": stats.movies,
                "series": stats.series,
                "episodes": stats.episodes,
                "credits": stats.credits,
            }),
        })
    }

    async fn metadata_search(
        &self,
        host: &Host,
        query: SearchQuery,
    ) -> ExtResult<Vec<MetadataCandidate>> {
        let index = self.ready(host).await?;
        let imdb = Arc::clone(&self.imdb);
        // a pass over ~1.3 million titles: off the runtime threads
        tokio::task::spawn_blocking(move || imdb.search(&index, &query))
            .await
            .map_err(|e| ExtError::Other(e.to_string()))
    }

    async fn metadata_fetch(
        &self,
        host: &Host,
        id: ExternalId,
        lang: Lang,
    ) -> ExtResult<ItemMetadata> {
        check_provider(&id)?;
        let index = self.ready(host).await?;
        let config = Config::read(host).await;
        self.imdb.fetch(index, &config, &id, &lang).await
    }

    async fn metadata_images(&self, host: &Host, id: ExternalId) -> ExtResult<Vec<ImageRef>> {
        check_provider(&id)?;
        let config = Config::read(host).await;
        Ok(self.imdb.images(&config, &id).await)
    }
}

fn main() {
    // the server starts the plugin in its data directory
    let data = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    kinovna_plugin_sdk::run(ImdbPlugin {
        imdb: Arc::new(Imdb::new(data)),
    });
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path, query_param};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::build::tests::{
        AKAS_TSV, BASICS_TSV, EPISODE_TSV, NAMES_TSV, PRINCIPALS_TSV, RATINGS_TSV, gzip,
    };

    #[test]
    fn episode_titles_and_seasons() {
        assert_eq!(episode_title("Episode #1.2", 2, Language::En), "Episode 2");
        assert_eq!(episode_title("", 5, Language::Cs), "Epizoda 5");
        assert_eq!(episode_title("", 5, Language::Sk), "Epizóda 5");
        assert_eq!(
            episode_title("Episode #1.2: The Return", 2, Language::Cs),
            "Episode #1.2: The Return"
        );
        assert_eq!(episode_title("Pilot", 1, Language::Cs), "Pilot");
        let row = |season, episode| EpisodeRow {
            season,
            episode,
            id: 1,
            year: None,
            title: String::new(),
            runtime: Some(45),
        };
        let rows = || vec![row(0, 1), row(1, 1), row(1, 1), row(1, 2), row(3, 1)];
        let s = seasons(rows(), Language::En);
        assert_eq!(
            s.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
            vec!["Specials", "Season 1", "Season 3"]
        );
        assert_eq!(s[1].episodes.len(), 2);
        assert_eq!(s[1].episodes[0].runtime_minutes, Some(45));
        let s = seasons(rows(), Language::Cs);
        assert_eq!(
            s.iter().map(|s| s.title.as_str()).collect::<Vec<_>>(),
            vec!["Speciály", "Řada 1", "Řada 3"]
        );
        assert_eq!(seasons(rows(), Language::Sk)[1].title, "Séria 1");
    }

    async fn datasets_server() -> MockServer {
        let server = MockServer::start().await;
        for (name, text) in [
            (build::BASICS, BASICS_TSV),
            (build::AKAS, AKAS_TSV),
            (build::EPISODE, EPISODE_TSV),
            (build::RATINGS, RATINGS_TSV),
            (build::PRINCIPALS, PRINCIPALS_TSV),
            (build::NAMES, NAMES_TSV),
        ] {
            Mock::given(method("GET"))
                .and(path(format!("/datasets/{name}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(gzip(text)))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .and(path("/omdb/"))
            .and(query_param("i", "tt0118799"))
            .and(query_param("apikey", "secret"))
            .and(query_param("plot", "full"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "Response": "True",
                "Plot": "A Jewish waiter uses humour to shield his son.",
                "Poster": "https://img.example/life.jpg",
                "Rated": "PG-13",
                "Runtime": "116 min"
            })))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/omdb/"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(json!({ "Response": "False", "Error": "Incorrect IMDb ID." })),
            )
            .mount(&server)
            .await;
        server
    }

    fn config(server: &MockServer, key: Option<&str>) -> Config {
        Config {
            datasets_url: format!("{}/datasets/", server.uri()),
            omdb_url: format!("{}/omdb", server.uri()),
            omdb_key: key.map(str::to_owned),
            cast: true,
        }
    }

    #[tokio::test]
    async fn update_search_fetch_end_to_end() {
        let server = datasets_server().await;
        let data = tempfile::tempdir().unwrap();
        let imdb = Imdb::new(data.path().to_owned());
        assert!(imdb.index().await.unwrap().is_none());

        let cfg = config(&server, Some("secret"));
        let last = Arc::new(std::sync::Mutex::new(0.0f64));
        let seen = Arc::clone(&last);
        imdb.update(
            &cfg.datasets_url,
            false,
            Arc::new(move |p| *seen.lock().unwrap() = p),
        )
        .await
        .unwrap();
        assert_eq!(*last.lock().unwrap(), 1.0);
        // downloaded datasets are deleted, only the new index is valid
        assert!(!data.path().join("download").exists());
        // next build: the new version is valid, only one previous one stays
        assert!(
            imdb.index()
                .await
                .unwrap()
                .unwrap()
                .get(109830)
                .unwrap()
                .credits
                .is_none(),
            "no cast without the cast datasets"
        );
        for _ in 0..2 {
            imdb.update(&cfg.datasets_url, cfg.cast, Arc::new(|_| {}))
                .await
                .unwrap();
        }
        let versions = std::fs::read_dir(data.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("index-"))
            .count();
        assert_eq!(versions, 2);

        let index = imdb.index().await.unwrap().unwrap();
        let q = |text: &str, kind, year, lang: &str| SearchQuery {
            query: text.into(),
            kind,
            year,
            lang: Lang(lang.into()),
        };
        let found = imdb.search(
            &index,
            &q("Život je krásný", ItemKind::Movie, Some(1997), "cs-CZ"),
        );
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].external_id.id, "tt0118799");
        assert_eq!(found[0].external_id.provider, "imdb");
        assert_eq!(found[0].title, "Život je krásný");
        assert_eq!(found[0].original_title.as_deref(), Some("La vita è bella"));
        assert_eq!(found[0].year, Some(1997));
        let found = imdb.search(&index, &q("breaking bad", ItemKind::Series, None, "en"));
        assert_eq!(found[0].external_id.kind, ItemKind::Series);
        assert_eq!(found[0].title, "Breaking Bad");
        assert!(
            imdb.search(&index, &q("x", ItemKind::Episode, None, "en"))
                .is_empty()
        );

        // film s OMDb
        let life = ExternalId {
            provider: "imdb".into(),
            kind: ItemKind::Movie,
            id: "tt0118799".into(),
        };
        let meta = imdb
            .fetch(Arc::clone(&index), &cfg, &life, &Lang("cs-CZ".into()))
            .await
            .unwrap();
        assert_eq!(meta.title, "Život je krásný");
        assert_eq!(meta.original_title.as_deref(), Some("La vita è bella"));
        assert_eq!(meta.year, Some(1997));
        assert_eq!(meta.runtime_minutes, Some(116));
        assert_eq!(meta.genres, vec!["Komedie", "Drama"], "TMDB names in Czech");
        assert_eq!(meta.rating, Some(8.6));
        assert_eq!(meta.rating_votes, Some(760_000));
        assert_eq!(meta.age_rating, Some(13));
        assert_eq!(
            meta.overview.as_deref(),
            Some("A Jewish waiter uses humour to shield his son.")
        );
        let images = imdb.images(&cfg, &life).await;
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].url, "https://img.example/life.jpg");
        assert_eq!(images[0].kind, ImageKind::Poster);

        // series: seasons from episodes, OMDb does not know it
        let bb = ExternalId {
            provider: "imdb".into(),
            kind: ItemKind::Series,
            id: "tt0903747".into(),
        };
        let meta = imdb
            .fetch(Arc::clone(&index), &cfg, &bb, &Lang("cs".into()))
            .await
            .unwrap();
        assert_eq!(meta.kind, ItemKind::Series);
        assert_eq!(meta.title, "Perníkový táta");
        assert_eq!(meta.original_title.as_deref(), Some("Breaking Bad"));
        assert_eq!(meta.overview, None);
        assert_eq!(meta.age_rating, None);
        let numbers: Vec<(u16, Vec<u16>)> = meta
            .seasons
            .iter()
            .map(|s| {
                (
                    s.season_number,
                    s.episodes.iter().map(|e| e.episode_number).collect(),
                )
            })
            .collect();
        assert_eq!(numbers, vec![(0, vec![1]), (1, vec![1, 2]), (2, vec![1])]);
        assert_eq!(meta.seasons[0].title, "Speciály");
        assert_eq!(meta.seasons[0].episodes[0].title, "Epizoda 1");
        assert_eq!(meta.seasons[1].title, "Řada 1");
        assert_eq!(meta.seasons[1].episodes[0].runtime_minutes, Some(58));
        assert_eq!(meta.genres, vec!["Krimi", "Drama", "Thriller"]);
        assert_eq!(meta.seasons[1].episodes[0].title, "Pilot");
        assert_eq!(meta.seasons[1].episodes[0].air_date, None);
        assert!(imdb.images(&cfg, &bb).await.is_empty());

        // OMDb is not called without a key
        let no_key = config(&server, None);
        let meta = imdb
            .fetch(Arc::clone(&index), &no_key, &life, &Lang("en".into()))
            .await
            .unwrap();
        assert_eq!(meta.title, "Life Is Beautiful");
        assert_eq!(meta.genres, vec!["Comedy", "Drama"]);
        assert_eq!(meta.overview, None);
        assert!(imdb.images(&no_key, &life).await.is_empty());

        // unknown ID
        let unknown = ExternalId {
            id: "tt0000001".into(),
            ..life.clone()
        };
        assert!(matches!(
            imdb.fetch(Arc::clone(&index), &cfg, &unknown, &Lang("en".into()))
                .await,
            Err(ExtError::NotFound)
        ));
        // a movie under a series ID is not the title
        let wrong_kind = ExternalId {
            kind: ItemKind::Series,
            ..life.clone()
        };
        assert!(matches!(
            imdb.fetch(Arc::clone(&index), &cfg, &wrong_kind, &Lang("en".into()))
                .await,
            Err(ExtError::NotFound)
        ));
        assert!(matches!(
            check_provider(&ExternalId {
                provider: "tmdb".into(),
                ..life.clone()
            }),
            Err(ExtError::Invalid(_))
        ));

        // cast: actors with roles, creators by TMDB job
        let gump = ExternalId {
            id: "tt0109830".into(),
            ..life.clone()
        };
        let meta = imdb
            .fetch(Arc::clone(&index), &no_key, &gump, &Lang("en".into()))
            .await
            .unwrap();
        let people: Vec<(String, Option<String>, Option<String>, u16)> = meta
            .credits
            .iter()
            .map(|c| {
                (
                    c.person.name.clone(),
                    c.job.clone(),
                    c.character.clone(),
                    c.order,
                )
            })
            .collect();
        assert_eq!(
            people,
            vec![
                (
                    "Tom Hanks".into(),
                    None,
                    Some("Forrest Gump / Narrator".into()),
                    0
                ),
                ("Robin Wright".into(), None, Some("Jenny Curran".into()), 1),
                ("Robert Zemeckis".into(), Some("Director".into()), None, 0),
                ("Eric Roth".into(), Some("Screenplay".into()), None, 0),
                ("Winston Groom".into(), Some("Novel".into()), None, 0),
            ]
        );
        assert_eq!(meta.credits[0].person.id, "nm0000158");
        assert_eq!(meta.credits[0].kind, CreditKind::Cast);

        // a new process loads the valid index from disk
        let again = Imdb::new(data.path().to_owned());
        assert_eq!(again.index().await.unwrap().unwrap().len(), 7);

        // corrupted index: like a missing one (downloaded again), not a permanent error
        let current = index::current_dir(data.path()).unwrap();
        std::fs::remove_file(current.join(build::TITLES_FILE)).unwrap();
        std::fs::create_dir(current.join(build::TITLES_FILE)).unwrap();
        let broken = Imdb::new(data.path().to_owned());
        assert!(broken.index().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn failed_download_keeps_old_state() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let data = tempfile::tempdir().unwrap();
        let imdb = Imdb::new(data.path().to_owned());
        let err = imdb
            .update(
                &format!("{}/datasets", server.uri()),
                false,
                Arc::new(|_| {}),
            )
            .await
            .unwrap_err();
        assert!(matches!(err, ExtError::Unavailable(_)), "{err}");
        assert!(imdb.index().await.unwrap().is_none());
        // the running flag is released
        assert!(!imdb.updating.load(Ordering::SeqCst));
    }
}
