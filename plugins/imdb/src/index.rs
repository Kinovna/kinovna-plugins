//! Loaded title index: search, title by ID and series episodes.
//!
//! Each build goes into its own directory `index-<time>` and the `current` file in the plugin's data
//! directory says which one is valid. A loaded index remembers its directory, so
//! a concurrent build of a new one never mixes titles with episodes from another version.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::build::{CREDITS_FILE, EPISODES_FILE, TITLES_FILE};
use crate::names::{self, Match};

/// File with the name of the valid index directory.
const CURRENT: &str = "current";
const PREFIX: &str = "index-";

/// Title in memory.
#[derive(Debug, Clone)]
pub struct Title {
    pub id: u32,
    pub series: bool,
    pub start: Option<u16>,
    pub runtime: Option<u16>,
    pub rating: Option<f32>,
    pub votes: u32,
    /// Episode range in `episodes.tsv` (offset, length in bytes).
    pub episodes: Option<(u64, u32)>,
    /// IMDb genres (English) separated by commas.
    pub genres: Box<str>,
    pub primary: Box<str>,
    pub original: Option<Box<str>>,
    pub cz: Option<Box<str>>,
    pub sk: Option<Box<str>>,
    /// Normalized titles for search separated by [`names::SEP`].
    pub names: Box<str>,
    /// English title (USA, United Kingdom, international), if it differs from the main one.
    pub en: Option<Box<str>>,
    /// Cast range in `credits.tsv` (offset, length in bytes).
    pub credits: Option<(u64, u32)>,
}

fn opt_str(s: &str) -> Option<Box<str>> {
    (!s.is_empty()).then(|| s.into())
}

fn opt_num<T: std::str::FromStr>(s: &str) -> Option<T> {
    s.parse().ok()
}

impl Title {
    /// A `titles.tsv` row: ID, kind (`M`/`S`), year from, year to (unused), runtime, rating, votes,
    /// episode offset and length, genres, main title, original title, Czech, Slovak,
    /// normalized titles and (since 1.1.0, at the end because of older indexes) the English title.
    pub fn parse(line: &str) -> Option<Self> {
        let c: Vec<&str> = line.split('\t').collect();
        if c.len() < 15 {
            return None;
        }
        Some(Self {
            id: c[0].parse().ok()?,
            series: c[1] == "S",
            start: opt_num(c[2]),
            runtime: opt_num(c[4]),
            rating: opt_num(c[5]),
            votes: opt_num(c[6]).unwrap_or(0),
            episodes: opt_num(c[7]).zip(opt_num(c[8])),
            genres: c[9].into(),
            primary: c[10].into(),
            original: opt_str(c[11]),
            cz: opt_str(c[12]),
            sk: opt_str(c[13]),
            names: c[14].into(),
            en: c.get(15).and_then(|v| opt_str(v)),
            credits: c
                .get(16)
                .and_then(|o| opt_num(o))
                .zip(c.get(17).and_then(|l| opt_num(l))),
        })
    }

    /// Title in a language: Czech and Slovak from local titles, English from the
    /// English one, otherwise the main IMDb title.
    pub fn title(&self, lang: &str) -> &str {
        let lang = lang.to_ascii_lowercase();
        let local = if lang.starts_with("cs") || lang.starts_with("cz") {
            self.cz.as_ref().or(self.sk.as_ref())
        } else if lang.starts_with("sk") {
            self.sk.as_ref().or(self.cz.as_ref())
        } else if lang.starts_with("en") {
            self.en.as_ref()
        } else {
            None
        };
        local.unwrap_or(&self.primary)
    }

    /// Original title, if it differs from the displayed one.
    pub fn original_for(&self, shown: &str) -> Option<String> {
        let original = self.original.as_deref().unwrap_or(&self.primary);
        (original != shown).then(|| original.to_owned())
    }

    pub fn genre_list(&self) -> Vec<String> {
        self.genres
            .split(',')
            .filter(|g| !g.is_empty())
            .map(str::to_owned)
            .collect()
    }
}

/// Series episode from `episodes.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EpisodeRow {
    pub season: u16,
    pub episode: u16,
    pub id: u32,
    pub year: Option<u16>,
    pub title: String,
    /// Episode runtime (since 1.1.0).
    pub runtime: Option<u16>,
}

/// Actor or creator from `credits.tsv`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreditRow {
    /// Job, see [`crate::build::JOBS`] (0 = actor).
    pub job: u8,
    pub person: u32,
    pub name: String,
    pub role: String,
}

pub struct Index {
    dir: PathBuf,
    /// Sorted by ID.
    titles: Vec<Title>,
}

impl Index {
    /// Loads the index from the version directory (blocking).
    pub fn load(dir: &Path) -> io::Result<Self> {
        let reader = BufReader::with_capacity(1 << 20, File::open(dir.join(TITLES_FILE))?);
        let mut titles = Vec::new();
        for line in reader.lines() {
            if let Some(t) = Title::parse(&line?) {
                titles.push(t);
            }
        }
        titles.sort_unstable_by_key(|t| t.id);
        titles.shrink_to_fit();
        Ok(Self {
            dir: dir.to_owned(),
            titles,
        })
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.titles.len()
    }

    pub fn get(&self, id: u32) -> Option<&Title> {
        self.titles
            .binary_search_by_key(&id, |t| t.id)
            .ok()
            .map(|i| &self.titles[i])
    }

    /// Search by title: exact match, prefix, whole words in a row, all words; with a year
    /// only titles whose year matches (see [`names::year_distance`], closer first); among
    /// equals the vote count decides.
    pub fn search(
        &self,
        query: &str,
        series: bool,
        year: Option<u16>,
        limit: usize,
    ) -> Vec<&Title> {
        let query = names::normalize(query);
        if query.is_empty() {
            return Vec::new();
        }
        let mut found: Vec<(Match, u16, &Title)> = self
            .titles
            .iter()
            .filter(|t| t.series == series)
            .filter_map(|t| {
                let distance = names::year_distance(t.start, year, series)?;
                let quality = names::best_match(&t.names, &query)?;
                Some((quality, distance, t))
            })
            .collect();
        found.sort_by(|a, b| {
            (a.0, a.1)
                .cmp(&(b.0, b.1))
                .then(b.2.votes.cmp(&a.2.votes))
                .then(a.2.id.cmp(&b.2.id))
        });
        found.into_iter().take(limit).map(|(_, _, t)| t).collect()
    }

    /// Part of an index file (blocking).
    fn read_range(&self, file: &str, (offset, len): (u64, u32)) -> io::Result<String> {
        let mut f = File::open(self.dir.join(file))?;
        f.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len as usize];
        f.read_exact(&mut buf)?;
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    /// Cast of a title (blocking); an index without cast datasets = empty.
    pub fn credits(&self, title: &Title) -> io::Result<Vec<CreditRow>> {
        let Some(range) = title.credits else {
            return Ok(Vec::new());
        };
        let text = self.read_range(CREDITS_FILE, range)?;
        let parent = title.id.to_string();
        let mut out = Vec::new();
        for line in text.lines() {
            let c: Vec<&str> = line.splitn(5, '\t').collect();
            if c.len() < 5 || c[0] != parent {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "IMDb credits index does not match the titles",
                ));
            }
            if let (Some(job), Some(person)) = (opt_num(c[1]), opt_num(c[2])) {
                out.push(CreditRow {
                    job,
                    person,
                    name: c[3].to_owned(),
                    role: c[4].to_owned(),
                });
            }
        }
        Ok(out)
    }

    /// Series episodes (blocking, reads only its part of the file).
    pub fn episodes(&self, title: &Title) -> io::Result<Vec<EpisodeRow>> {
        let Some((offset, len)) = title.episodes else {
            return Ok(Vec::new());
        };
        let mut file = File::open(self.dir.join(EPISODES_FILE))?;
        file.seek(SeekFrom::Start(offset))?;
        let mut buf = vec![0u8; len as usize];
        file.read_exact(&mut buf)?;
        let text = String::from_utf8_lossy(&buf);
        let parent = title.id.to_string();
        let mut out = Vec::new();
        for line in text.lines() {
            // series, season, episode, ID, year, title (without tabs), runtime (since 1.1.0)
            let c: Vec<&str> = line.splitn(7, '\t').collect();
            if c.len() < 6 || c[0] != parent {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "IMDb episode index does not match the titles",
                ));
            }
            let (Some(season), Some(episode), Some(id)) =
                (opt_num(c[1]), opt_num(c[2]), opt_num(c[3]))
            else {
                continue;
            };
            out.push(EpisodeRow {
                season,
                episode,
                id,
                year: opt_num(c[4]),
                title: c[5].to_owned(),
                runtime: c.get(6).and_then(|v| opt_num(v)),
            });
        }
        Ok(out)
    }
}

// ---------- index versions in the data directory ----------

/// Valid index directory (`None` = not built yet).
pub fn current_dir(data: &Path) -> Option<PathBuf> {
    let name = std::fs::read_to_string(data.join(CURRENT)).ok()?;
    let name = name.trim();
    if !name.starts_with(PREFIX) || name.contains(['/', '\\']) {
        return None;
    }
    let dir = data.join(name);
    dir.join(TITLES_FILE).is_file().then_some(dir)
}

/// New empty directory for a build.
pub fn new_dir(data: &Path) -> io::Result<PathBuf> {
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let dir = data.join(format!("{PREFIX}{ms}"));
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Marks a built directory as valid (by renaming, i.e. atomically).
pub fn publish(data: &Path, dir: &Path) -> io::Result<()> {
    let name = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "bad index dir"))?;
    let tmp = data.join(format!("{CURRENT}.tmp"));
    std::fs::write(&tmp, name)?;
    std::fs::rename(&tmp, data.join(CURRENT))
}

/// Deletes older index versions except `keep` and one previous: a title load that still
/// holds the previous index can thus finish reading its episodes (open files on Windows are deleted next time).
pub fn cleanup(data: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(data) else {
        return;
    };
    let mut older: Vec<(u128, PathBuf)> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let stamp = name.to_str()?.strip_prefix(PREFIX)?.parse().ok()?;
            let path = entry.path();
            (path != keep && path.is_dir()).then_some((stamp, path))
        })
        .collect();
    older.sort_unstable_by_key(|(stamp, _)| std::cmp::Reverse(*stamp));
    for (_, path) in older.into_iter().skip(1) {
        let _ = std::fs::remove_dir_all(&path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::build::{Sources, build, tests::write_fixtures};

    fn built() -> (tempfile::TempDir, Index) {
        let dir = tempfile::tempdir().unwrap();
        write_fixtures(dir.path());
        let out = new_dir(dir.path()).unwrap();
        build(&Sources::in_dir(dir.path()), &out, &|_| {}).unwrap();
        publish(dir.path(), &out).unwrap();
        let current = current_dir(dir.path()).unwrap();
        let index = Index::load(&current).unwrap();
        (dir, index)
    }

    fn ids(found: &[&Title]) -> Vec<u32> {
        found.iter().map(|t| t.id).collect()
    }

    #[test]
    fn ranking_exact_prefix_contains_votes() {
        let (_dir, index) = built();
        assert_eq!(index.len(), 7);
        // exact match before a title prefix
        assert_eq!(
            ids(&index.search("forrest gump", false, None, 20)),
            vec![109830, 118800]
        );
        // occurrence in the middle: more votes first
        assert_eq!(
            ids(&index.search("gump", false, None, 20)),
            vec![109830, 118800]
        );
        // movie year: up to a year newer and up to three older, closer first
        assert_eq!(
            ids(&index.search("Forrest", false, Some(1995), 20)),
            vec![118800, 109830]
        );
        assert_eq!(
            ids(&index.search("Forrest Gump", false, Some(1997), 20)),
            vec![109830, 118800],
            "1994 and 1995 fit 1997 (up to three years older)"
        );
        assert!(
            index
                .search("Forrest Gump", false, Some(1992), 20)
                .is_empty(),
            "a year newer at most"
        );
        assert!(
            index
                .search("Forrest Gump", false, Some(2001), 20)
                .is_empty()
        );
        // a movie released on video, title without an article
        assert_eq!(
            ids(&index.search("video sequel", false, None, 20)),
            vec![888]
        );
        // druh titulu
        assert!(index.search("Breaking Bad", false, None, 20).is_empty());
        assert_eq!(
            ids(&index.search("breaking bad", true, None, 20)),
            vec![903747]
        );
        // local and original titles, without diacritics
        assert_eq!(
            ids(&index.search("Perníkový táta", true, None, 20)),
            vec![903747]
        );
        assert_eq!(
            ids(&index.search("zivot je krasny", false, None, 20)),
            vec![118799]
        );
        assert_eq!(
            ids(&index.search("La vita e bella", false, None, 20)),
            vec![118799]
        );
        assert!(index.search("  ", false, None, 20).is_empty());
        // result limit; a letter inside a word is not a match
        assert_eq!(index.search("forrest", false, None, 1).len(), 1);
        assert!(index.search("i", false, None, 20).is_empty());
    }

    #[test]
    fn local_titles_by_language() {
        let (_dir, index) = built();
        let life = index.get(118799).unwrap();
        assert_eq!(life.title("cs-CZ"), "Život je krásný");
        assert_eq!(life.title("sk"), "Život je krásny");
        assert_eq!(life.title("en-US"), "Life Is Beautiful");
        // a Czech title in another language (an English title used in the Czech Republic) does not beat the Czech one
        assert_ne!(life.title("cs"), "Life Is Beautiful (CZ)");
        assert_eq!(
            life.original_for("Život je krásný").as_deref(),
            Some("La vita è bella")
        );
        let gump = index.get(109830).unwrap();
        assert_eq!(gump.title("cs"), "Forrest Gump");
        assert_eq!(gump.original_for("Forrest Gump"), None);
        assert_eq!(gump.genre_list(), vec!["Drama", "Romance"]);
        assert_eq!(gump.rating, Some(8.8));
        assert_eq!(gump.votes, 2_400_000);
        assert!(index.get(1).is_none());
    }

    #[test]
    fn reads_series_episodes_only() {
        let (_dir, index) = built();
        let bb = index.get(903747).unwrap();
        let eps = index.episodes(bb).unwrap();
        assert_eq!(eps.len(), 4);
        assert_eq!(
            eps[1],
            EpisodeRow {
                season: 1,
                episode: 1,
                id: 959621,
                year: Some(2008),
                title: "Pilot".into(),
                runtime: Some(58),
            }
        );
        assert!(
            index
                .episodes(index.get(109830).unwrap())
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn versions_and_cleanup() {
        let dir = tempfile::tempdir().unwrap();
        assert!(current_dir(dir.path()).is_none());
        let old = dir.path().join("index-1");
        std::fs::create_dir(&old).unwrap();
        std::fs::write(old.join(TITLES_FILE), "").unwrap();
        publish(dir.path(), &old).unwrap();
        assert_eq!(current_dir(dir.path()), Some(old.clone()));
        let mid = dir.path().join("index-2");
        std::fs::create_dir(&mid).unwrap();
        let new = dir.path().join("index-3");
        std::fs::create_dir(&new).unwrap();
        std::fs::write(new.join(TITLES_FILE), "").unwrap();
        publish(dir.path(), &new).unwrap();
        cleanup(dir.path(), &new);
        // the newest previous one stays, older ones are deleted
        assert!(!old.exists() && mid.exists() && new.exists());
        assert_eq!(current_dir(dir.path()), Some(new));
    }
}
