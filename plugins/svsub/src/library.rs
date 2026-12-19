//! Index of local library files (title → video files in storage). The core gives files only page by page
//! for the whole library, so the plugin keeps them in memory and refreshes them when they are older than the TTL or a title
//! is missing.

use std::time::{Duration, Instant};

use kinovna_extensions::host::{LibraryFile, LibraryHost};
use kinovna_extensions::types::{ItemKind, ItemRef};
use kinovna_plugin_sdk::{ExtResult, Host};
use tokio::sync::Mutex;
use uuid::Uuid;

const PAGE: u32 = 500;
const TTL: Duration = Duration::from_secs(15 * 60);
/// A missing title is looked up again at most this often (a fresh title waits for the analysis).
const MISS_REFRESH: Duration = Duration::from_secs(30);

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
    files: Vec<VideoFile>,
}

#[derive(Default)]
pub struct Index {
    state: Mutex<State>,
}

impl Index {
    /// Video files of a title (movie, episode, all episodes of a season or series), sorted by episode.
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
        let fresh = state.built.is_some_and(|b| b.elapsed() < TTL);
        if !fresh {
            Self::rebuild(host, &mut state).await?;
        }
        let mut found: Vec<VideoFile> = state
            .files
            .iter()
            .filter(|f| f.belongs(item, series))
            .cloned()
            .collect();
        if found.is_empty() && state.built.is_some_and(|b| b.elapsed() > MISS_REFRESH) {
            Self::rebuild(host, &mut state).await?;
            found = state
                .files
                .iter()
                .filter(|f| f.belongs(item, series))
                .cloned()
                .collect();
        }
        found.sort_by(|a, b| {
            (a.season, a.episode, &a.rel_path).cmp(&(b.season, b.episode, &b.rel_path))
        });
        Ok(found)
    }

    async fn rebuild(host: &Host, state: &mut State) -> ExtResult<()> {
        let mut files = Vec::new();
        let mut after = None;
        loop {
            let page = host.library_files(None, after, PAGE).await?;
            // the core may skip a file of a vanished title, so a short page is not the end: until an empty one
            let Some(last) = page.last().map(|f| f.file_id) else {
                break;
            };
            files.extend(page.into_iter().map(VideoFile::from));
            after = Some(last);
        }
        state.files = files;
        state.built = Some(Instant::now());
        Ok(())
    }
}
