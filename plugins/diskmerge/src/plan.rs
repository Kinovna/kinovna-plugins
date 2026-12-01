//! Grouping of library files: series and movies whose files lie on several storages.
//! Pure logic without the host (testable).

use std::collections::{BTreeMap, HashMap, HashSet};

use kinovna_extensions::types::ItemKind;
use kinovna_plugin_sdk::LibraryFile;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// File (version) in a group.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PartFile {
    pub file_id: Uuid,
    pub rel_path: String,
    pub label: Option<String>,
    pub season: Option<u16>,
    pub episode: Option<u16>,
    /// Size on disk (found after the search; `None` = missing or unknown).
    #[serde(default)]
    pub size: Option<u64>,
}

/// Part of a title in one folder of one storage.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Part {
    pub root_id: Uuid,
    /// Title folder (`Shows/Name (2020)`, for a movie the file's folder).
    pub folder: String,
    /// The folder holds no files of other titles: it is merged whole (including subtitles, images…).
    /// Otherwise only the title's files and files next to them with the same name prefix are moved.
    pub own_folder: bool,
    pub files: Vec<PartFile>,
}

/// Title with files on several storages.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Group {
    /// Series or movie.
    pub key: Uuid,
    pub kind: String,
    pub title: String,
    pub year: Option<u16>,
    pub parts: Vec<Part>,
    /// Proposed target storage: the one with the most files.
    pub target: Uuid,
    /// Episodes (versions for a movie) that are not on the target storage – truly split up.
    pub unique_elsewhere: usize,
    /// Episodes that are on the target and elsewhere (other versions of the same).
    pub duplicates: usize,
}

/// Title folder from the file path (shared rule in `kinovna_plugin_sdk::folders`).
fn folder_of(kind: ItemKind, rel_path: &str) -> String {
    kinovna_plugin_sdk::folders::title_dir(kind == ItemKind::Episode, rel_path)
}

/// Groups of titles split across several storages (by name).
pub fn groups(files: &[LibraryFile]) -> Vec<Group> {
    // title of a file: the series for an episode, otherwise the movie
    let key = |f: &LibraryFile| -> Option<(Uuid, ItemKind)> {
        match f.info.item.kind {
            ItemKind::Episode => f.info.series.as_ref().map(|s| (s.id, ItemKind::Episode)),
            ItemKind::Movie => Some((f.info.item.id, ItemKind::Movie)),
            _ => None,
        }
    };
    // index for the "folder of this title only" check: (storage, path) → title
    let mut by_root: HashMap<Uuid, Vec<(&str, Uuid)>> = HashMap::new();
    let mut titles: BTreeMap<Uuid, Vec<&LibraryFile>> = BTreeMap::new();
    for f in files {
        let Some((k, _)) = key(f) else { continue };
        by_root
            .entry(f.root_id)
            .or_default()
            .push((f.rel_path.as_str(), k));
        titles.entry(k).or_default().push(f);
    }
    for list in by_root.values_mut() {
        list.sort_unstable();
    }
    let own = |root: Uuid, folder: &str, title: Uuid| -> bool {
        if folder.is_empty() {
            return false;
        }
        let prefix = format!("{folder}/");
        let Some(list) = by_root.get(&root) else {
            return true;
        };
        let start = list.partition_point(|(p, _)| *p < prefix.as_str());
        list[start..]
            .iter()
            .take_while(|(p, _)| p.starts_with(&prefix))
            .all(|(_, k)| *k == title)
    };

    let mut out = Vec::new();
    for (k, list) in titles {
        let roots: HashSet<Uuid> = list.iter().map(|f| f.root_id).collect();
        if roots.len() < 2 {
            continue;
        }
        let kind = key(list[0])
            .map(|(_, kind)| kind)
            .unwrap_or(ItemKind::Movie);
        let mut parts: BTreeMap<(Uuid, String), Vec<PartFile>> = BTreeMap::new();
        for f in &list {
            parts
                .entry((f.root_id, folder_of(kind, &f.rel_path)))
                .or_default()
                .push(PartFile {
                    file_id: f.file_id,
                    rel_path: f.rel_path.clone(),
                    label: f.label.clone(),
                    season: f.info.item.season_number,
                    episode: f.info.item.episode_number,
                    size: None,
                });
        }
        let mut parts: Vec<Part> = parts
            .into_iter()
            .map(|((root_id, folder), mut files)| {
                files.sort_by(|a, b| {
                    (a.season, a.episode, &a.rel_path).cmp(&(b.season, b.episode, &b.rel_path))
                });
                Part {
                    own_folder: own(root_id, &folder, k),
                    root_id,
                    folder,
                    files,
                }
            })
            .collect();
        parts.sort_by_key(|p| std::cmp::Reverse(p.files.len()));
        let mut per_root: HashMap<Uuid, usize> = HashMap::new();
        for p in &parts {
            *per_root.entry(p.root_id).or_default() += p.files.len();
        }
        let target = parts
            .iter()
            .map(|p| p.root_id)
            .max_by_key(|r| per_root[r])
            .unwrap_or(parts[0].root_id);
        // episode = season + episode number, for a movie a single "episode"
        let unit = |f: &PartFile| (f.season, f.episode);
        let on_target: HashSet<_> = parts
            .iter()
            .filter(|p| p.root_id == target)
            .flat_map(|p| p.files.iter().map(unit))
            .collect();
        let elsewhere: HashSet<_> = parts
            .iter()
            .filter(|p| p.root_id != target)
            .flat_map(|p| p.files.iter().map(unit))
            .collect();
        let series = list[0].info.series.as_ref();
        out.push(Group {
            key: k,
            kind: if kind == ItemKind::Episode {
                "series"
            } else {
                "movie"
            }
            .into(),
            title: series.map_or_else(|| list[0].info.item.title.clone(), |s| s.title.clone()),
            year: series.map_or(list[0].info.item.year, |s| s.year),
            unique_elsewhere: elsewhere.difference(&on_target).count(),
            duplicates: elsewhere.intersection(&on_target).count(),
            parts,
            target,
        });
    }
    out.sort_by(|a, b| {
        (&a.kind, a.title.to_lowercase(), a.year).cmp(&(&b.kind, b.title.to_lowercase(), b.year))
    });
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinovna_extensions::host::ItemInfo;
    use kinovna_extensions::types::ItemRef;

    fn item(id: u128, kind: ItemKind, title: &str, s: Option<u16>, e: Option<u16>) -> ItemRef {
        ItemRef {
            id: Uuid::from_u128(id),
            kind,
            title: title.into(),
            year: Some(2020),
            season_number: s,
            episode_number: e,
            external_ids: vec![],
        }
    }

    fn episode(root: u128, path: &str, s: u16, e: u16) -> LibraryFile {
        LibraryFile {
            file_id: Uuid::now_v7(),
            root_id: Uuid::from_u128(root),
            rel_path: path.into(),
            label: None,
            info: ItemInfo {
                item: item(
                    100 + u128::from(s) * 100 + u128::from(e),
                    ItemKind::Episode,
                    "ep",
                    Some(s),
                    Some(e),
                ),
                series: Some(item(1, ItemKind::Series, "Show", None, None)),
                duration_ms: None,
            },
        }
    }

    fn movie(id: u128, root: u128, path: &str) -> LibraryFile {
        LibraryFile {
            file_id: Uuid::now_v7(),
            root_id: Uuid::from_u128(root),
            rel_path: path.into(),
            label: None,
            info: ItemInfo {
                item: item(id, ItemKind::Movie, "Film", None, None),
                series: None,
                duration_ms: None,
            },
        }
    }

    #[test]
    fn series_split_across_roots() {
        let files = vec![
            episode(1, "Shows/Show (2020)/Season 1/e1.mkv", 1, 1),
            episode(1, "Shows/Show (2020)/Season 1/e2.mkv", 1, 2),
            episode(1, "Shows/Show (2020)/Season 2/e1.mkv", 2, 1),
            episode(3, "Shows/Show (2020)/Season 2/e1.mkv", 2, 1),
            episode(3, "Shows/Show (2020)/Season 3/e1.mkv", 3, 1),
        ];
        let g = groups(&files);
        assert_eq!(g.len(), 1);
        let g = &g[0];
        assert_eq!(g.kind, "series");
        assert_eq!(g.target, Uuid::from_u128(1));
        assert_eq!(g.parts.len(), 2);
        assert!(
            g.parts
                .iter()
                .all(|p| p.folder == "Shows/Show (2020)" && p.own_folder)
        );
        assert_eq!(g.unique_elsewhere, 1);
        assert_eq!(g.duplicates, 1);
    }

    #[test]
    fn single_root_is_not_a_group() {
        let files = vec![
            episode(1, "Shows/Show/Season 1/e1.mkv", 1, 1),
            movie(7, 2, "Movies/Film (2020)/Film.mkv"),
        ];
        assert!(groups(&files).is_empty());
    }

    #[test]
    fn shared_folder_is_not_own() {
        let files = vec![
            movie(7, 1, "Movies/Film (2020)/Film.mkv"),
            movie(7, 2, "Movies/Film.mkv"),
            movie(8, 2, "Movies/Other.mkv"),
        ];
        let g = groups(&files);
        assert_eq!(g.len(), 1);
        let shared = g[0].parts.iter().find(|p| p.folder == "Movies").unwrap();
        assert!(!shared.own_folder);
        let own = g[0]
            .parts
            .iter()
            .find(|p| p.folder == "Movies/Film (2020)")
            .unwrap();
        assert!(own.own_folder);
    }
}
