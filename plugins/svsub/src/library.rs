//! Index of local library files (title → video files in storage). The core gives files only page by page
//! for the whole library (ordered by the time-ordered file ID), so the plugin loads them once in the background,
//! then only fetches files newer than the last one it knows, and rebuilds the whole index once a day in the
//! background (moved and removed files).

use std::time::{Duration, Instant};

use kinovna_extensions::host::{LibraryFile, LibraryHost};
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_plugin_sdk::{ExtResult, Host};
use tokio::sync::Mutex;
use uuid::Uuid;

const PAGE: u32 = 500;
/// Full rebuild (moves and removals are not visible incrementally).
const FULL_TTL: Duration = Duration::from_secs(24 * 60 * 60);
/// New files are fetched at most this often.
const NEW_TTL: Duration = Duration::from_secs(20);

#[derive(Debug, Clone)]
pub struct VideoFile {
    pub file_id: Uuid,
    pub root_id: Uuid,
    pub rel_path: String,
    /// Movie or episode.
    pub item_id: Uuid,
    pub series_id: Option<Uuid>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    /// `Show S01E02`, `Movie (2020)`.
    pub label: String,
    /// Version label (`4K HDR`, `1080p`).
    pub version: Option<String>,
}

impl VideoFile {
    fn from(file: LibraryFile) -> Self {
        let item = &file.info.item;
        let label = match (&file.info.series, item.season_number, item.episode_number) {
            (Some(series), Some(s), Some(e)) => format!("{} S{s:02}E{e:02}", series.title),
            (Some(series), _, _) => format!("{} – {}", series.title, item.title),
            (None, _, _) => match item.year {
                Some(y) => format!("{} ({y})", item.title),
                None => item.title.clone(),
            },
        };
        Self {
            file_id: file.file_id,
            root_id: file.root_id,
            item_id: item.id,
            series_id: file.info.series.as_ref().map(|s| s.id),
            season: item.season_number,
            episode: item.episode_number,
            label,
            version: file.label,
            rel_path: file.rel_path,
        }
    }

    fn belongs(&self, item: &ItemRef, series: Option<Uuid>) -> bool {
        match item.kind {
            ItemKind::Movie | ItemKind::Episode => self.item_id == item.id,
            ItemKind::Series => self.series_id == Some(item.id),
            ItemKind::Season => {
                self.series_id.is_some()
                    && self.series_id == series
                    && self.season == item.season_number
            }
        }
    }
}

#[derive(Default)]
struct State {
    built: Option<Instant>,
    checked: Option<Instant>,
    files: Vec<VideoFile>,
}

#[derive(Default)]
pub struct Index {
    state: Mutex<State>,
}

impl Index {
    /// Video files of a title (movie, episode, all episodes of a season or series), sorted by episode.
    /// The first call after a start waits for the whole library to load.
    pub async fn files(&self, host: &Host, item: &ItemRef) -> ExtResult<Vec<VideoFile>> {
        // a season knows its series only through the host
        let series = if item.kind == ItemKind::Season {
            host.item(item.id)
                .await?
                .and_then(|i| i.series)
                .map(|s| s.id)
        } else {
            None
        };
        let mut state = self.state.lock().await;
        Self::refresh(host, &mut state).await?;
        let mut found: Vec<VideoFile> = state
            .files
            .iter()
            .filter(|f| f.belongs(item, series))
            .cloned()
            .collect();
        found.sort_by(|a, b| {
            (a.season, a.episode, &a.rel_path).cmp(&(b.season, b.episode, &b.rel_path))
        });
        Ok(found)
    }

    /// Files of a movie or episode only from memory, without waiting (`None` = the index is still loading):
    /// for the action form, which has a short time limit.
    pub fn cached(&self, item: &ItemRef) -> Option<Vec<VideoFile>> {
        if !matches!(item.kind, ItemKind::Movie | ItemKind::Episode) {
            return None;
        }
        let state = self.state.try_lock().ok()?;
        state.built?;
        Some(
            state
                .files
                .iter()
                .filter(|f| f.item_id == item.id)
                .cloned()
                .collect(),
        )
    }

    /// Loads the index (after a start, or the full rebuild once a day) or only the new files.
    pub async fn warm(&self, host: &Host) -> ExtResult<usize> {
        let mut state = self.state.lock().await;
        Self::refresh(host, &mut state).await?;
        Ok(state.files.len())
    }

    /// Daily full rebuild (moved and removed files) without blocking lookups: loaded aside, then swapped.
    pub async fn rebuild_if_stale(&self, host: &Host) -> ExtResult<()> {
        let stale = {
            let state = self.state.lock().await;
            state.built.is_some_and(|b| b.elapsed() >= FULL_TTL)
        };
        if !stale {
            return Ok(());
        }
        let started = Instant::now();
        let mut files = Self::fetch(host, None).await?;
        let mut state = self.state.lock().await;
        let after = files.iter().map(|f| f.file_id).max();
        files.extend(Self::fetch(host, after).await?);
        state.files = files;
        state.built = Some(Instant::now());
        state.checked = state.built;
        eprintln!(
            "svsub: library index rebuilt: {} files in {:.1} s",
            state.files.len(),
            started.elapsed().as_secs_f64()
        );
        Ok(())
    }

    async fn refresh(host: &Host, state: &mut State) -> ExtResult<()> {
        if state.built.is_none() {
            let started = Instant::now();
            state.files = Self::fetch(host, None).await?;
            state.built = Some(Instant::now());
            state.checked = state.built;
            eprintln!(
                "svsub: library index loaded: {} files in {:.1} s",
                state.files.len(),
                started.elapsed().as_secs_f64()
            );
        } else if !state.checked.is_some_and(|c| c.elapsed() < NEW_TTL) {
            let after = state.files.iter().map(|f| f.file_id).max();
            let new = Self::fetch(host, after).await?;
            state.files.extend(new);
            state.checked = Some(Instant::now());
        }
        Ok(())
    }

    async fn fetch(host: &Host, mut after: Option<Uuid>) -> ExtResult<Vec<VideoFile>> {
        let mut files = Vec::new();
        loop {
            let page = host.library_files(None, after, PAGE).await?;
            // the core may skip a file of a vanished title, so a short page is not the end: until an empty one
            let Some(last) = page.last().map(|f| f.file_id) else {
                break;
            };
            files.extend(page.into_iter().map(VideoFile::from));
            after = Some(last);
        }
        Ok(files)
    }
}
