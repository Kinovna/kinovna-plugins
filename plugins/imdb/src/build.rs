//! Building the index from the IMDb datasets (`title.*.tsv.gz`).
//!
//! The files are read line by line straight from gzip, never loaded into memory whole. The result is two
//! text files in the index directory:
//!
//! - `titles.tsv`: movies and series sorted by ID, one title per line (see [`TitleRow`]);
//!   for a series also the range of its episodes in `episodes.tsv` (offset and length in bytes),
//! - `episodes.tsv`: episodes sorted by series, season and episode number
//!   (`series \t season \t episode \t episode ID \t year \t title \t runtime`; the runtime is
//!   at the end since 1.1.0, an older index does not have it).
//!
//! - `credits.tsv` (optional, with the `title.principals` and `name.basics` datasets): main
//!   cast and creators of movies and series sorted by title
//!   (`title \t job \t person \t name \t role`, for jobs see [`JOBS`]).
//!
//! Memory: episodes (~9 million) as an array of 20 bytes each + episode titles in one string, titles
//! (~1.3 million) in a map; peak around 1 GB. The cast (up to ~15 million lines of 20 bytes each + roles
//! and names of the needed people) is read only after the episodes are freed.

use std::cell::Cell;
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::MultiGzDecoder;

use crate::names::{self, SEP};

pub const BASICS: &str = "title.basics.tsv.gz";
pub const AKAS: &str = "title.akas.tsv.gz";
pub const EPISODE: &str = "title.episode.tsv.gz";
pub const RATINGS: &str = "title.ratings.tsv.gz";
pub const PRINCIPALS: &str = "title.principals.tsv.gz";
pub const NAMES: &str = "name.basics.tsv.gz";
/// Datasets that are always needed.
pub const DATASETS: [&str; 4] = [BASICS, AKAS, EPISODE, RATINGS];
/// Cast datasets (optional, ~1 GB extra).
pub const CAST_DATASETS: [&str; 2] = [PRINCIPALS, NAMES];

pub const TITLES_FILE: &str = "titles.tsv";
pub const EPISODES_FILE: &str = "episodes.tsv";
pub const CREDITS_FILE: &str = "credits.tsv";

/// Job in `credits.tsv`: 0 = actor, others per TMDB (as the core and clients know it).
pub const JOBS: [&str; 9] = [
    "",
    "Director",
    "Screenplay",
    "Writer",
    "Story",
    "Novel",
    "Original Music Composer",
    "Director of Photography",
    "Producer",
];

/// Job from `category` and `job` of the `title.principals` dataset (`None` = do not take).
fn job_code(category: &str, job: Option<&str>) -> Option<u8> {
    let job = job.unwrap_or_default().to_ascii_lowercase();
    Some(match category {
        "actor" | "actress" | "self" => 0,
        "director" => 1,
        "writer" if job.contains("screenplay") => 2,
        "writer" if job.contains("novel") || job.contains("book") => 5,
        "writer" if job.contains("story") => 4,
        "writer" => 3,
        "composer" => 6,
        "cinematographer" => 7,
        // executive and other producers are not
        "producer" if job.is_empty() || job == "producer" => 8,
        _ => return None,
    })
}

/// `nm0000158` → 158.
pub fn parse_nconst(s: &str) -> Option<u32> {
    s.strip_prefix("nm")?.parse().ok()
}

/// 158 → `nm0000158`.
pub fn format_nconst(id: u32) -> String {
    format!("nm{id:07}")
}

/// Role herce: `["Forrest Gump","Narrator"]` → `Forrest Gump / Narrator`.
fn characters(raw: &str) -> String {
    serde_json::from_str::<Vec<String>>(raw)
        .map(|list| clean(&list.join(" / ")))
        .unwrap_or_default()
}

/// At most this many alternative titles per title (for search only).
const MAX_ALTS: usize = 8;
/// Regions whose titles are searched alongside the main and original ones.
const ALT_REGIONS: [&str; 5] = ["CZ", "SK", "US", "GB", "XWW"];
/// Regions of the English title in order of precedence.
const EN_REGIONS: [&str; 3] = ["US", "XWW", "GB"];
/// Progress is reported once per this many lines.
const REPORT_EVERY: u64 = 1 << 16;

/// `tt0109830` → 109830.
pub fn parse_tconst(s: &str) -> Option<u32> {
    s.strip_prefix("tt")?.parse().ok()
}

/// 109830 → `tt0109830` (IMDb pads with zeros to 7 digits, newer IDs are longer).
pub fn format_tconst(id: u32) -> String {
    format!("tt{id:07}")
}

/// `\N` (empty value in the datasets) → `None`.
fn val(s: &str) -> Option<&str> {
    (s != "\\N" && !s.is_empty()).then_some(s)
}

fn num<T: std::str::FromStr>(s: &str) -> Option<T> {
    val(s).and_then(|v| v.parse().ok())
}

/// First `N` columns of a line (without allocation); a shorter line = `None`.
fn columns<const N: usize>(line: &str) -> Option<[&str; N]> {
    let mut out = [""; N];
    let mut parts = line.split('\t');
    for slot in &mut out {
        *slot = parts.next()?;
    }
    Some(out)
}

/// String without characters that would break an index line.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| !matches!(*c, '\t' | '\n' | '\r' | SEP))
        .collect()
}

/// Reading gzipped TSV line by line (without the header) with progress reporting by the compressed
/// bytes read.
struct Rows<'a> {
    progress: &'a Progress<'a>,
}

/// Counter of (compressed) bytes read.
struct Counting<'a, R> {
    inner: R,
    read: &'a Cell<u64>,
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read.set(self.read.get() + n as u64);
        Ok(n)
    }
}

/// Build progress: share of bytes read across all datasets (0-0.95, the rest is writing).
pub struct Progress<'a> {
    total: u64,
    done: Cell<u64>,
    current: Cell<u64>,
    report: &'a (dyn Fn(f64) + Sync),
}

impl<'a> Progress<'a> {
    fn new(total: u64, report: &'a (dyn Fn(f64) + Sync)) -> Self {
        Self {
            total: total.max(1),
            done: Cell::new(0),
            current: Cell::new(0),
            report,
        }
    }

    fn tick(&self) {
        let read = self.done.get() + self.current.get();
        (self.report)(0.95 * (read as f64 / self.total as f64).min(1.0));
    }

    fn finish_file(&self) {
        self.done.set(self.done.get() + self.current.get());
        self.current.set(0);
        self.tick();
    }
}

impl Rows<'_> {
    /// Goes through the file lines and calls `f` for each.
    fn each(&self, path: &Path, mut f: impl FnMut(&str)) -> io::Result<()> {
        let file = Counting {
            inner: File::open(path)?,
            read: &self.progress.current,
        };
        self.each_in(BufReader::new(MultiGzDecoder::new(file)), &mut f)?;
        self.progress.finish_file();
        Ok(())
    }

    fn each_in(&self, mut reader: impl BufRead, f: &mut impl FnMut(&str)) -> io::Result<()> {
        let mut buf = Vec::with_capacity(512);
        let mut count = 0u64;
        // header
        reader.read_until(b'\n', &mut buf)?;
        loop {
            buf.clear();
            if reader.read_until(b'\n', &mut buf)? == 0 {
                return Ok(());
            }
            let line = String::from_utf8_lossy(&buf);
            let line = line.trim_end_matches(['\n', '\r']);
            if !line.is_empty() {
                f(line);
            }
            count += 1;
            if count.is_multiple_of(REPORT_EVERY) {
                self.progress.tick();
            }
        }
    }
}

/// Episode during the build (the title is in `Arena`).
#[derive(Clone, Copy)]
struct Ep {
    id: u32,
    parent: u32,
    season: u16,
    episode: u16,
    year: u16,
    runtime: u16,
    title_len: u16,
    title_off: u32,
}

/// Title during the build.
#[derive(Default)]
struct Building {
    series: bool,
    start: Option<u16>,
    end: Option<u16>,
    runtime: Option<u16>,
    genres: String,
    primary: String,
    original: String,
    /// Czech and Slovak title with priority (lower = better).
    cz: Option<(u8, String)>,
    sk: Option<(u8, String)>,
    en: Option<(u8, String)>,
    alts: Vec<String>,
    rating: Option<f32>,
    votes: u32,
    episodes: Option<(u64, u32)>,
    credits: Option<(u64, u32)>,
}

/// Title kind from `titleType`: `Some(true)` = series, `Some(false)` = movie, `None` = do not take.
fn title_kind(title_type: &str) -> Option<bool> {
    match title_type {
        // `video`: released straight to video (OVA, concerts, DVD sequels)
        "movie" | "tvMovie" | "tvSpecial" | "video" => Some(false),
        "tvSeries" | "tvMiniSeries" => Some(true),
        _ => None,
    }
}

/// Priority of a local title by type (`imdbDisplay` best, working and festival worst)
/// and language: a title from a region in another language (an English title used in the Czech Republic) after all
/// the others.
fn aka_priority(types: Option<&str>, language: Option<&str>, own: &str) -> u8 {
    let by_type = match types {
        Some(t) if t.contains("imdbDisplay") => 0,
        None => 1,
        Some(_) => 2,
    };
    match language {
        Some(l) if l != own => by_type + 3,
        _ => by_type,
    }
}

fn better(slot: &mut Option<(u8, String)>, priority: u8, title: &str) {
    if slot.as_ref().is_none_or(|(p, _)| priority < *p) {
        *slot = Some((priority, clean(title)));
    }
}

/// Paths to the downloaded dataset (`*.tsv.gz`).
pub struct Sources {
    pub basics: PathBuf,
    pub akas: PathBuf,
    pub episode: PathBuf,
    pub ratings: PathBuf,
    pub principals: PathBuf,
    pub names: PathBuf,
}

impl Sources {
    pub fn in_dir(dir: &Path) -> Self {
        Self {
            basics: dir.join(BASICS),
            akas: dir.join(AKAS),
            episode: dir.join(EPISODE),
            ratings: dir.join(RATINGS),
            principals: dir.join(PRINCIPALS),
            names: dir.join(NAMES),
        }
    }

    /// Are the cast datasets downloaded too?
    fn with_cast(&self) -> bool {
        self.principals.is_file() && self.names.is_file()
    }

    fn total_size(&self) -> u64 {
        [
            &self.basics,
            &self.akas,
            &self.episode,
            &self.ratings,
            &self.principals,
            &self.names,
        ]
        .iter()
        .filter_map(|p| std::fs::metadata(p).ok())
        .map(|m| m.len())
        .sum()
    }
}

/// Build summary.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub movies: usize,
    pub series: usize,
    pub episodes: usize,
    /// Cast lines (0 = without cast datasets).
    pub credits: usize,
}

/// Builds the index into directory `out` (must exist). Blocking, call outside the async runtime.
pub fn build(src: &Sources, out: &Path, report: &(dyn Fn(f64) + Sync)) -> io::Result<Stats> {
    let progress = Progress::new(src.total_size(), report);
    let rows = Rows {
        progress: &progress,
    };

    // 1) episodes: episode ID → series, season, number (without a season or number it is skipped)
    let mut eps: Vec<Ep> = Vec::new();
    rows.each(&src.episode, |line| {
        let Some([id, parent, season, episode]) = columns::<4>(line) else {
            return;
        };
        if let (Some(id), Some(parent), Some(season), Some(episode)) = (
            parse_tconst(id),
            parse_tconst(parent),
            num::<u16>(season),
            num::<u16>(episode),
        ) {
            eps.push(Ep {
                id,
                parent,
                season,
                episode,
                year: 0,
                runtime: 0,
                title_len: 0,
                title_off: u32::MAX,
            });
        }
    })?;
    eps.sort_unstable_by_key(|e| e.id);
    eps.shrink_to_fit();

    // 2) titles: movies and series, for episodes only the title and year
    let mut titles: HashMap<u32, Building> = HashMap::new();
    let mut arena = String::new();
    rows.each(&src.basics, |line| {
        let Some(
            [
                id,
                kind,
                primary,
                original,
                adult,
                start,
                end,
                runtime,
                genres,
            ],
        ) = columns::<9>(line)
        else {
            return;
        };
        let Some(id) = parse_tconst(id) else { return };
        if kind == "tvEpisode" {
            if let Ok(i) = eps.binary_search_by_key(&id, |e| e.id) {
                let mut title = clean(primary);
                while title.len() > u16::MAX as usize {
                    title.pop();
                }
                if let Ok(off) = u32::try_from(arena.len()) {
                    arena.push_str(&title);
                    let ep = &mut eps[i];
                    ep.title_off = off;
                    ep.title_len = title.len() as u16;
                    ep.year = num(start).unwrap_or(0);
                    ep.runtime = num(runtime).unwrap_or(0);
                }
            }
            return;
        }
        let Some(series) = title_kind(kind) else {
            return;
        };
        if adult == "1" {
            return;
        }
        let primary = clean(primary);
        let original = clean(original);
        titles.insert(
            id,
            Building {
                series,
                start: num(start),
                end: num(end),
                runtime: num(runtime),
                genres: val(genres).map(clean).unwrap_or_default(),
                original: if original == primary {
                    String::new()
                } else {
                    original
                },
                primary,
                ..Default::default()
            },
        );
    })?;

    // 3) local and alternative titles
    rows.each(&src.akas, |line| {
        let Some(
            [
                id,
                _ordering,
                title,
                region,
                language,
                types,
                _attributes,
                is_original,
            ],
        ) = columns::<8>(line)
        else {
            return;
        };
        let Some(t) = parse_tconst(id).and_then(|id| titles.get_mut(&id)) else {
            return;
        };
        let Some(raw) = val(title) else { return };
        let title = clean(raw);
        let region = val(region);
        let (types, language) = (val(types), val(language));
        match region {
            Some("CZ") => better(&mut t.cz, aka_priority(types, language, "cs"), &title),
            Some("SK") => better(&mut t.sk, aka_priority(types, language, "sk"), &title),
            Some(r) => {
                if let Some(rank) = EN_REGIONS.iter().position(|e| *e == r) {
                    let priority = aka_priority(types, language, "en") * 3 + rank as u8;
                    better(&mut t.en, priority, &title);
                }
            }
            None => {}
        }
        let wanted = is_original == "1" || region.is_some_and(|r| ALT_REGIONS.contains(&r));
        if wanted
            && t.alts.len() < MAX_ALTS
            && title != t.primary
            && title != t.original
            && !t.alts.contains(&title)
        {
            t.alts.push(title);
        }
    })?;

    // 4) ratings
    rows.each(&src.ratings, |line| {
        let Some([id, rating, votes]) = columns::<3>(line) else {
            return;
        };
        if let Some(t) = parse_tconst(id).and_then(|id| titles.get_mut(&id)) {
            t.rating = num(rating);
            t.votes = num(votes).unwrap_or(0);
        }
    })?;

    // 5) series episodes from the index, sorted by series, season and number
    eps.retain(|e| titles.get(&e.parent).is_some_and(|t| t.series));
    eps.sort_unstable_by_key(|e| (e.parent, e.season, e.episode, e.id));
    let mut stats = Stats {
        episodes: eps.len(),
        ..Default::default()
    };
    let mut w = BufWriter::new(File::create(out.join(EPISODES_FILE))?);
    let mut offset = 0u64;
    let mut line = String::new();
    let mut i = 0;
    while i < eps.len() {
        let parent = eps[i].parent;
        let start = offset;
        while i < eps.len() && eps[i].parent == parent {
            let e = eps[i];
            let title = if e.title_off == u32::MAX {
                ""
            } else {
                &arena[e.title_off as usize..e.title_off as usize + e.title_len as usize]
            };
            line.clear();
            let blank = |v: u16| {
                if v == 0 { String::new() } else { v.to_string() }
            };
            line.push_str(&format!(
                "{parent}\t{}\t{}\t{}\t{}\t{title}\t{}\n",
                e.season,
                e.episode,
                e.id,
                blank(e.year),
                blank(e.runtime),
            ));
            w.write_all(line.as_bytes())?;
            offset += line.len() as u64;
            i += 1;
        }
        if let Some(t) = titles.get_mut(&parent) {
            t.episodes = Some((start, (offset - start) as u32));
        }
    }
    w.flush()?;
    drop(eps);
    drop(arena);

    // 6) cast (optional)
    if src.with_cast() {
        stats.credits = build_credits(&rows, src, out, &mut titles)?;
    }

    // 7) titles by ID
    let mut ids: Vec<u32> = titles.keys().copied().collect();
    ids.sort_unstable();
    let mut w = BufWriter::new(File::create(out.join(TITLES_FILE))?);
    for id in ids {
        let t = &titles[&id];
        if t.series {
            stats.series += 1;
        } else {
            stats.movies += 1;
        }
        w.write_all(title_line(id, t).as_bytes())?;
    }
    w.flush()?;
    report(1.0);
    Ok(stats)
}

fn opt<T: ToString>(v: Option<T>) -> String {
    v.map(|v| v.to_string()).unwrap_or_default()
}

/// Actor or creator of a title during the build (the role is in the arena).
struct Cr {
    title: u32,
    person: u32,
    ordering: u16,
    job: u8,
    role_len: u16,
    role_off: u32,
}

/// Cast of movies and series from the index into `credits.tsv`; for titles it writes the range. Returns the number of lines.
fn build_credits(
    rows: &Rows<'_>,
    src: &Sources,
    out: &Path,
    titles: &mut HashMap<u32, Building>,
) -> io::Result<usize> {
    let mut crs: Vec<Cr> = Vec::new();
    let mut roles = String::new();
    rows.each(&src.principals, |line| {
        let Some([tconst, ordering, nconst, category, job, chars]) = columns::<6>(line) else {
            return;
        };
        let Some(title) = parse_tconst(tconst).filter(|t| titles.contains_key(t)) else {
            return;
        };
        let (Some(job), Some(person)) = (job_code(category, val(job)), parse_nconst(nconst)) else {
            return;
        };
        let mut role = if job == 0 {
            val(chars).map(characters).unwrap_or_default()
        } else {
            String::new()
        };
        while role.len() > u16::MAX as usize {
            role.pop();
        }
        let Ok(role_off) = u32::try_from(roles.len()) else {
            return;
        };
        roles.push_str(&role);
        crs.push(Cr {
            title,
            person,
            ordering: num(ordering).unwrap_or(u16::MAX),
            job,
            role_len: role.len() as u16,
            role_off,
        });
    })?;

    // names of only the needed people
    let mut people: Vec<u32> = crs.iter().map(|c| c.person).collect();
    people.sort_unstable();
    people.dedup();
    let mut names: Vec<(u32, u16)> = vec![(u32::MAX, 0); people.len()];
    let mut name_arena = String::new();
    rows.each(&src.names, |line| {
        let Some([nconst, name]) = columns::<2>(line) else {
            return;
        };
        let (Some(id), Some(name)) = (parse_nconst(nconst), val(name)) else {
            return;
        };
        if let Ok(i) = people.binary_search(&id) {
            let name = clean(name);
            if let (Ok(off), Ok(len)) = (u32::try_from(name_arena.len()), u16::try_from(name.len()))
            {
                name_arena.push_str(&name);
                names[i] = (off, len);
            }
        }
    })?;

    crs.sort_unstable_by_key(|c| (c.title, c.job, c.ordering));
    let mut w = BufWriter::new(File::create(out.join(CREDITS_FILE))?);
    let (mut offset, mut written, mut i) = (0u64, 0usize, 0usize);
    let mut line = String::new();
    while i < crs.len() {
        let title = crs[i].title;
        let start = offset;
        while i < crs.len() && crs[i].title == title {
            let c = &crs[i];
            i += 1;
            let Ok(p) = people.binary_search(&c.person) else {
                continue;
            };
            let (off, len) = names[p];
            if off == u32::MAX {
                continue;
            }
            let name = &name_arena[off as usize..off as usize + len as usize];
            let role = &roles[c.role_off as usize..c.role_off as usize + c.role_len as usize];
            line.clear();
            line.push_str(&format!(
                "{title}\t{}\t{}\t{name}\t{role}\n",
                c.job, c.person
            ));
            w.write_all(line.as_bytes())?;
            offset += line.len() as u64;
            written += 1;
        }
        if offset > start
            && let Some(t) = titles.get_mut(&title)
        {
            t.credits = Some((start, (offset - start) as u32));
        }
    }
    w.flush()?;
    Ok(written)
}

/// Row of `titles.tsv`; for column order see [`crate::index::Title::parse`].
fn title_line(id: u32, t: &Building) -> String {
    let local = |s: &Option<(u8, String)>| s.as_ref().map(|(_, n)| n.clone()).unwrap_or_default();
    let mut norm: Vec<String> = Vec::new();
    let cz = local(&t.cz);
    let sk = local(&t.sk);
    let en = Some(local(&t.en))
        .filter(|e| *e != t.primary)
        .unwrap_or_default();
    for name in [&t.primary, &t.original, &cz, &sk, &en]
        .into_iter()
        .chain(t.alts.iter())
    {
        let n = names::normalize(name);
        if !n.is_empty() && !norm.contains(&n) {
            norm.push(n);
        }
    }
    let range = |r: Option<(u64, u32)>| match r {
        Some((o, l)) => (o.to_string(), l.to_string()),
        None => (String::new(), String::new()),
    };
    let (ep_off, ep_len) = range(t.episodes);
    let (cr_off, cr_len) = range(t.credits);
    format!(
        "{id}\t{}\t{}\t{}\t{}\t{}\t{}\t{ep_off}\t{ep_len}\t{}\t{}\t{}\t{cz}\t{sk}\t{}\t{en}\t{cr_off}\t{cr_len}\n",
        if t.series { "S" } else { "M" },
        opt(t.start),
        opt(t.end),
        opt(t.runtime),
        opt(t.rating),
        if t.votes == 0 {
            String::new()
        } else {
            t.votes.to_string()
        },
        t.genres,
        t.primary,
        t.original,
        norm.join(&SEP.to_string()),
    )
}

#[cfg(test)]
pub mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    pub fn gzip(text: &str) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(text.as_bytes()).unwrap();
        enc.finish().unwrap()
    }

    pub const BASICS_TSV: &str = "tconst\ttitleType\tprimaryTitle\toriginalTitle\tisAdult\tstartYear\tendYear\truntimeMinutes\tgenres
tt0109830\tmovie\tForrest Gump\tForrest Gump\t0\t1994\t\\N\t142\tDrama,Romance
tt0119217\tmovie\tGood Will Hunting\tGood Will Hunting\t0\t1997\t\\N\t126\tDrama,Romance
tt0903747\ttvSeries\tBreaking Bad\tBreaking Bad\t0\t2008\t2013\t45\tCrime,Drama,Thriller
tt0959621\ttvEpisode\tPilot\tPilot\t0\t2008\t\\N\t58\tCrime,Drama
tt1054724\ttvEpisode\tCat's in the Bag...\tCat's in the Bag...\t0\t2008\t\\N\t48\tCrime,Drama
tt1232244\ttvEpisode\tSeven Thirty-Seven\tSeven Thirty-Seven\t0\t2009\t\\N\t47\tCrime,Drama
tt9999991\ttvEpisode\tEpisode #0.1\tEpisode #0.1\t0\t\\N\t\\N\t\\N\t\\N
tt0123456\tmovie\tPelíšky\tPelíšky\t0\t1999\t\\N\t115\tComedy,Drama
tt0000666\tmovie\tAdult Thing\tAdult Thing\t1\t2000\t\\N\t90\tAdult
tt0000777\tshort\tA Short\tA Short\t0\t2000\t\\N\t5\tShort
tt0000888\tvideo\tThe Video Sequel\tThe Video Sequel\t0\t2003\t\\N\t70\tAnimation
tt0118799\tmovie\tLife Is Beautiful\tLa vita è bella\t0\t1997\t\\N\t116\tComedy,Drama
tt0118800\tmovie\tForrest Gump 2\tForrest Gump 2\t0\t1995\t\\N\t\\N\t\\N
";

    pub const AKAS_TSV: &str =
        "titleId\tordering\ttitle\tregion\tlanguage\ttypes\tattributes\tisOriginalTitle
tt0118799\t1\tŽivot je krásný\tCZ\tcs\timdbDisplay\t\\N\t0
tt0118799\t2\tŽivot je krásny\tSK\t\\N\timdbDisplay\t\\N\t0
tt0118799\t3\tLa vita è bella\t\\N\t\\N\toriginal\t\\N\t1
tt0118799\t4\tLife Is Beautiful\tUS\t\\N\timdbDisplay\t\\N\t0
tt0118799\t5\tŽivot je pracovní\tCZ\tcs\tworking\t\\N\t0
tt0118799\t6\tLife Is Beautiful (CZ)\tCZ\ten\timdbDisplay\t\\N\t0
tt0903747\t1\tPerníkový táta\tCZ\t\\N\t\\N\t\\N\t0
tt0903747\t2\tBreaking Bad: Totál\tFR\t\\N\t\\N\t\\N\t0
tt0000666\t1\tNechci\tCZ\t\\N\timdbDisplay\t\\N\t0
";

    pub const EPISODE_TSV: &str = "tconst\tparentTconst\tseasonNumber\tepisodeNumber
tt1054724\ttt0903747\t1\t2
tt0959621\ttt0903747\t1\t1
tt1232244\ttt0903747\t2\t1
tt9999991\ttt0903747\t0\t1
tt8888888\ttt0903747\t\\N\t\\N
tt7777777\ttt5555555\t1\t1
";

    pub const RATINGS_TSV: &str = "tconst\taverageRating\tnumVotes
tt0109830\t8.8\t2400000
tt0118799\t8.6\t760000
tt0903747\t9.5\t2200000
tt0118800\t3.1\t120
";

    pub const PRINCIPALS_TSV: &str = "tconst\tordering\tnconst\tcategory\tjob\tcharacters
tt0109830\t2\tnm0000705\tactress\t\\N\t[\"Jenny Curran\"]
tt0109830\t1\tnm0000158\tactor\t\\N\t[\"Forrest Gump\",\"Narrator\"]
tt0109830\t5\tnm0000709\tdirector\t\\N\t\\N
tt0109830\t6\tnm0744839\twriter\tnovel\t\\N
tt0109830\t7\tnm0744840\twriter\tscreenplay\t\\N
tt0109830\t8\tnm0000001\tproducer\texecutive producer\t\\N
tt0109830\t9\tnm0000002\teditor\t\\N\t\\N
tt0959621\t1\tnm0186505\tactor\t\\N\t[\"Walter White\"]
tt0903747\t1\tnm0186505\tactor\t\\N\t[\"Walter White\"]
tt0903747\t2\tnm9999999\tactor\t\\N\t[\"Nobody\"]
";

    pub const NAMES_TSV: &str =
        "nconst\tprimaryName\tbirthYear\tdeathYear\tprimaryProfession\tknownForTitles
nm0000158\tTom Hanks\t1956\t\\N\tactor,producer\ttt0109830
nm0000705\tRobin Wright\t1966\t\\N\tactress\ttt0109830
nm0000709\tRobert Zemeckis\t1952\t\\N\tdirector\ttt0109830
nm0744839\tWinston Groom\t1943\t2020\twriter\ttt0109830
nm0744840\tEric Roth\t1945\t\\N\twriter\ttt0109830
nm0186505\tBryan Cranston\t1956\t\\N\tactor\ttt0903747
nm0000003\tUnused Person\t1900\t\\N\tactor\t\\N
";

    /// Writes the cast datasets too.
    pub fn write_cast_fixtures(dir: &Path) {
        for (name, text) in [(PRINCIPALS, PRINCIPALS_TSV), (NAMES, NAMES_TSV)] {
            std::fs::write(dir.join(name), gzip(text)).unwrap();
        }
    }

    /// Writes the fixture into the directory as `*.tsv.gz`.
    pub fn write_fixtures(dir: &Path) {
        for (name, text) in [
            (BASICS, BASICS_TSV),
            (AKAS, AKAS_TSV),
            (EPISODE, EPISODE_TSV),
            (RATINGS, RATINGS_TSV),
        ] {
            std::fs::write(dir.join(name), gzip(text)).unwrap();
        }
    }

    #[test]
    fn builds_credits_when_cast_datasets_are_there() {
        let dir = tempfile::tempdir().unwrap();
        write_fixtures(dir.path());
        write_cast_fixtures(dir.path());
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let stats = build(&Sources::in_dir(dir.path()), &out, &|_| {}).unwrap();
        // executive producer, editing, episode and a person without a name are not
        assert_eq!(stats.credits, 6);
        let credits = std::fs::read_to_string(out.join(CREDITS_FILE)).unwrap();
        let lines: Vec<&str> = credits.lines().collect();
        assert_eq!(
            lines,
            vec![
                "109830\t0\t158\tTom Hanks\tForrest Gump / Narrator",
                "109830\t0\t705\tRobin Wright\tJenny Curran",
                "109830\t1\t709\tRobert Zemeckis\t",
                "109830\t2\t744840\tEric Roth\t",
                "109830\t5\t744839\tWinston Groom\t",
                "903747\t0\t186505\tBryan Cranston\tWalter White",
            ]
        );
        assert_eq!(job_code("writer", Some("based on the novel by")), Some(5));
        assert_eq!(job_code("producer", Some("executive producer")), None);
        assert_eq!(format_nconst(158), "nm0000158");
        assert_eq!(parse_nconst("nm0000158"), Some(158));
    }

    #[test]
    fn tconst_roundtrip() {
        assert_eq!(parse_tconst("tt0109830"), Some(109830));
        assert_eq!(format_tconst(109830), "tt0109830");
        assert_eq!(format_tconst(10872600), "tt10872600");
        assert_eq!(parse_tconst("nm0000158"), None);
        assert_eq!(parse_tconst("\\N"), None);
    }

    #[test]
    fn builds_index_files() {
        let dir = tempfile::tempdir().unwrap();
        write_fixtures(dir.path());
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        let last = std::sync::Mutex::new(0.0);
        let stats = build(&Sources::in_dir(dir.path()), &out, &|p| {
            *last.lock().unwrap() = p;
        })
        .unwrap();
        assert_eq!(*last.lock().unwrap(), 1.0);
        assert_eq!(
            stats,
            Stats {
                movies: 6,
                series: 1,
                episodes: 4,
                credits: 0,
            }
        );
        let titles = std::fs::read_to_string(out.join(TITLES_FILE)).unwrap();
        // adult and short films are not, sorted by ID
        assert!(!titles.contains("Adult Thing") && !titles.contains("A Short"));
        let ids: Vec<u32> = titles
            .lines()
            .map(|l| l.split('\t').next().unwrap().parse().unwrap())
            .collect();
        assert_eq!(
            ids,
            vec![888, 109830, 118799, 118800, 119217, 123456, 903747]
        );
        let life = titles.lines().find(|l| l.starts_with("118799\t")).unwrap();
        assert!(
            life.contains("\tŽivot je krásný\tŽivot je krásny\t"),
            "{life}"
        );
        assert!(life.contains("zivot je krasny"), "{life}");
        // a working title is searched but not displayed; an English title from the Czech Republic does not beat the Czech one
        assert!(life.contains("zivot je pracovni"), "{life}");
        // an English title the same as the main one is not stored again
        assert!(!life.ends_with("\tLife Is Beautiful"), "{life}");

        let episodes = std::fs::read_to_string(out.join(EPISODES_FILE)).unwrap();
        let lines: Vec<&str> = episodes.lines().collect();
        assert_eq!(
            lines,
            vec![
                "903747\t0\t1\t9999991\t\tEpisode #0.1\t",
                "903747\t1\t1\t959621\t2008\tPilot\t58",
                "903747\t1\t2\t1054724\t2008\tCat's in the Bag...\t48",
                "903747\t2\t1\t1232244\t2009\tSeven Thirty-Seven\t47",
            ]
        );
        let bb = titles.lines().find(|l| l.starts_with("903747\t")).unwrap();
        let cols: Vec<&str> = bb.split('\t').collect();
        assert_eq!(cols[7], "0");
        assert_eq!(cols[8], episodes.len().to_string());
    }
}
