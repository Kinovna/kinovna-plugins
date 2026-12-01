//! Mapping from Jellyfin to Kinovna:
//! - **paths**: the folder as Jellyfin sees it → Kinovna storage root. Detected automatically
//!   ([`splits`]: under which root the tail of the file path exists), manual rules take
//!   precedence. Written line by line or with semicolons (root by name or ID, optional
//!   subfolder): `/media/movies => Filmy`, `D:\Media\TV => NAS/serialy`;
//! - **users**: the same username (case-insensitive), exceptions
//!   in the setting `kinovna = jellyfin`.

use std::collections::{HashMap, HashSet};

use kinovna_plugin_sdk::{StorageRoot, UserSummary};
use uuid::Uuid;

use crate::model::User;

/// File path in Kinovna.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub root_id: Uuid,
    pub rel_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    /// Normalized prefix in Jellyfin (`/` as the separator, without a trailing `/`).
    prefix: String,
    /// Windows path (drive letter): compared case-insensitively.
    windows: bool,
    root_id: Uuid,
    /// Subfolder in the root (without `/` at the edges, may be empty).
    sub: String,
}

/// Path mapping rules.
#[derive(Debug, Default, Clone)]
pub struct PathMap {
    rules: Vec<Rule>,
}

fn normalize(path: &str) -> String {
    path.trim()
        .replace('\\', "/")
        .trim_end_matches('/')
        .to_owned()
}

fn is_windows(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' || path.starts_with("//")
}

impl PathMap {
    /// Loads the rules; also returns errors of individual lines (unknown root, missing `=>`).
    pub fn parse(text: &str, roots: &[StorageRoot]) -> (Self, Vec<String>) {
        let mut rules = Vec::new();
        let mut errors = Vec::new();
        for line in text
            .split(['\n', ';'])
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
        {
            let Some((from, to)) = line.split_once("=>") else {
                errors.push(format!(
                    "\"{line}\": use \"<Jellyfin folder> => <storage root>[/subfolder]\""
                ));
                continue;
            };
            let from = normalize(from);
            let to = normalize(to);
            let to = to.trim_start_matches('/');
            // longest root name matching the start (the name may contain `/`)
            let root = roots
                .iter()
                .filter(|r| {
                    let name = r.name.trim();
                    to.eq_ignore_ascii_case(name)
                        || to
                            .get(..name.len())
                            .is_some_and(|p| p.eq_ignore_ascii_case(name))
                            && to[name.len()..].starts_with('/')
                        || to.split('/').next() == Some(&r.id.to_string())
                })
                .max_by_key(|r| r.name.len());
            let Some(root) = root else {
                errors.push(format!("\"{line}\": no active storage root \"{to}\""));
                continue;
            };
            let head = if to.split('/').next() == Some(&root.id.to_string()) {
                root.id.to_string().len()
            } else {
                root.name.trim().len()
            };
            if from.is_empty() {
                errors.push(format!("\"{line}\": the Jellyfin folder is empty"));
                continue;
            }
            rules.push(Rule {
                windows: is_windows(&from),
                prefix: from,
                root_id: root.id,
                sub: to[head..].trim_matches('/').to_owned(),
            });
        }
        // the longest prefix wins
        rules.sort_by_key(|r| std::cmp::Reverse(r.prefix.len()));
        (Self { rules }, errors)
    }

    /// Adds an automatically detected rule (prefix in Jellyfin → root without a subfolder).
    pub fn learn(&mut self, prefix: &str, root_id: Uuid) {
        let prefix = normalize(prefix);
        self.rules.push(Rule {
            windows: is_windows(&prefix),
            prefix,
            root_id,
            sub: String::new(),
        });
        self.rules
            .sort_by_key(|r| std::cmp::Reverse(r.prefix.len()));
    }

    /// File path from Jellyfin → root and relative path in Kinovna.
    pub fn map(&self, path: &str) -> Option<Target> {
        let path = normalize(path);
        self.rules.iter().find_map(|r| {
            let head = path.get(..r.prefix.len())?;
            let same = if r.windows {
                head.eq_ignore_ascii_case(&r.prefix)
            } else {
                head == r.prefix
            };
            let rest = path[r.prefix.len()..].strip_prefix('/')?;
            if !same || rest.is_empty() {
                return None;
            }
            let rel_path = if r.sub.is_empty() {
                rest.to_owned()
            } else {
                format!("{}/{rest}", r.sub)
            };
            Some(Target {
                root_id: r.root_id,
                rel_path,
            })
        })
    }
}

/// Splits of a Jellyfin path into (prefix, path in the root), from the longest path in the root.
/// For automatic mapping: the first path that exists in some root determines the rule.
pub fn splits(path: &str) -> Vec<(String, String)> {
    let path = normalize(path);
    path.match_indices('/')
        .map(|(i, _)| (path[..i].to_owned(), path[i + 1..].to_owned()))
        .filter(|(_, tail)| !tail.is_empty())
        .collect()
}

/// Root for an automatic rule when the path tail exists in several roots (the same title on
/// two disks): the root named like the last folder of the prefix (`/data/MEDIA0` → `MEDIA0`),
/// otherwise a root that has no rule yet, otherwise the first.
pub fn pick_root<'a>(
    prefix: &str,
    candidates: &[&'a StorageRoot],
    used: &[Uuid],
) -> Option<&'a StorageRoot> {
    let last = normalize(prefix)
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_lowercase();
    candidates
        .iter()
        .find(|r| !last.is_empty() && r.name.trim().to_lowercase() == last)
        .or_else(|| candidates.iter().find(|r| !used.contains(&r.id)))
        .or_else(|| candidates.first())
        .copied()
}

/// Names from a list (commas, semicolons, lines), lowercase.
fn name_set(list: &str) -> HashSet<String> {
    list.split(['\n', ';', ','])
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect()
}

/// User pairs: Kinovna → Jellyfin. Users from `skip` (name in Kinovna or in Jellyfin)
/// are left out, e.g. those already migrated who only watch in Kinovna now.
pub fn pair_users(
    kinovna: &[UserSummary],
    jellyfin: &[User],
    overrides: &str,
    skip: &str,
) -> (Vec<(Uuid, User)>, Vec<String>) {
    let skip = name_set(skip);
    let mut errors = Vec::new();
    let mut explicit: HashMap<String, String> = HashMap::new();
    for pair in overrides
        .split(['\n', ';', ','])
        .map(str::trim)
        .filter(|p| !p.is_empty())
    {
        match pair.split_once('=') {
            Some((k, j)) if !k.trim().is_empty() && !j.trim().is_empty() => {
                explicit.insert(k.trim().to_lowercase(), j.trim().to_lowercase());
            }
            _ => errors.push(format!(
                "\"{pair}\": use \"<Kinovna user> = <Jellyfin user>\""
            )),
        }
    }
    let by_name: HashMap<String, &User> = jellyfin
        .iter()
        .filter(|u| !u.policy.as_ref().is_some_and(|p| p.is_disabled))
        .map(|u| (u.name.to_lowercase(), u))
        .collect();
    let mut out = Vec::new();
    for user in kinovna.iter().filter(|u| !u.disabled) {
        let name = user.username.to_lowercase();
        let wanted = explicit.get(&name).unwrap_or(&name);
        if skip.contains(&name) {
            continue;
        }
        match by_name.get(wanted) {
            Some(j) if skip.contains(&j.name.to_lowercase()) => {}
            Some(j) => out.push((user.id, (*j).clone())),
            None if explicit.contains_key(&name) => {
                errors.push(format!(
                    "Jellyfin user \"{wanted}\" for {} does not exist",
                    user.username
                ));
            }
            None => {}
        }
    }
    (out, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> StorageRoot {
        StorageRoot {
            id: Uuid::now_v7(),
            name: name.into(),
            writable: false,
            path: String::new(),
        }
    }

    #[test]
    fn maps_paths_by_longest_prefix() {
        let roots = [root("Filmy"), root("NAS"), root("NAS/TV")];
        let (map, errors) = PathMap::parse(
            "/media/movies => Filmy\n/media => NAS/media\n# komentář\nD:\\Media\\TV\\ => NAS/TV/en; /x => Neni; bad",
            &roots,
        );
        assert_eq!(errors.len(), 2, "{errors:?}");
        assert_eq!(
            map.map("/media/movies/Dune (2021)/Dune.mkv"),
            Some(Target {
                root_id: roots[0].id,
                rel_path: "Dune (2021)/Dune.mkv".into()
            })
        );
        assert_eq!(
            map.map("/media/other/a.mkv"),
            Some(Target {
                root_id: roots[1].id,
                rel_path: "media/other/a.mkv".into()
            })
        );
        assert_eq!(
            map.map("d:\\media\\tv\\Show\\S01E01.mkv"),
            Some(Target {
                root_id: roots[2].id,
                rel_path: "en/Show/S01E01.mkv".into()
            })
        );
        // whole folders only, not "/mediaX"
        assert_eq!(map.map("/mediaX/a.mkv"), None);
        assert_eq!(map.map("/srv/a.mkv"), None);
    }

    #[test]
    fn learns_and_splits() {
        assert_eq!(
            splits("/media/movies/Dune/Dune.mkv"),
            vec![
                ("".to_owned(), "media/movies/Dune/Dune.mkv".to_owned()),
                ("/media".to_owned(), "movies/Dune/Dune.mkv".to_owned()),
                ("/media/movies".to_owned(), "Dune/Dune.mkv".to_owned()),
                ("/media/movies/Dune".to_owned(), "Dune.mkv".to_owned()),
            ]
        );
        assert_eq!(
            splits(r"D:\TV\a.mkv")[0],
            ("D:".to_owned(), "TV/a.mkv".to_owned())
        );
        let roots = [root("Filmy")];
        let (mut map, _) = PathMap::parse("/media/movies/Dune => Filmy/x", &roots);
        let other = Uuid::now_v7();
        map.learn("/media/movies", other);
        map.learn("", roots[0].id);
        // a manual (longer) rule wins, otherwise the learned one
        assert_eq!(
            map.map("/media/movies/Dune/a.mkv").unwrap().rel_path,
            "x/a.mkv"
        );
        assert_eq!(map.map("/media/movies/Up/a.mkv").unwrap().root_id, other);
        assert_eq!(map.map("/srv/a.mkv").unwrap().rel_path, "srv/a.mkv");
    }

    #[test]
    fn picks_root_by_folder_name() {
        let roots = [root("MEDIA3"), root("MEDIA0"), root("Other")];
        let both = [&roots[0], &roots[1]];
        assert_eq!(
            pick_root("/data/media/MEDIA0", &both, &[]).unwrap().name,
            "MEDIA0"
        );
        // without a name match: a root without a rule
        let pair = [&roots[0], &roots[2]];
        assert_eq!(
            pick_root("/srv/disk", &pair, &[roots[0].id]).unwrap().name,
            "Other"
        );
        assert_eq!(pick_root("/srv/disk", &[], &[]), None);
    }

    #[test]
    fn root_by_id() {
        let roots = [root("Disk")];
        let (map, errors) = PathMap::parse(&format!("/m => {}/sub", roots[0].id), &roots);
        assert!(errors.is_empty());
        assert_eq!(map.map("/m/a.mkv").unwrap().rel_path, "sub/a.mkv");
    }

    fn jf(name: &str, disabled: bool) -> User {
        User {
            id: format!("jf-{name}"),
            name: name.into(),
            policy: Some(crate::model::UserPolicy {
                is_disabled: disabled,
            }),
        }
    }

    fn kin(name: &str) -> UserSummary {
        UserSummary {
            id: Uuid::now_v7(),
            username: name.into(),
            ..Default::default()
        }
    }

    #[test]
    fn pairs_users_by_name_and_overrides() {
        let kinovna = [kin("Michal"), kin("petra"), kin("host"), kin("eva")];
        let jellyfin = [jf("michal", false), jf("Petra.N", false), jf("host", true)];
        let (pairs, errors) = pair_users(&kinovna, &jellyfin, "petra = petra.n, eva=nobody", "");
        let names: Vec<(&str, &str)> = pairs
            .iter()
            .map(|(id, u)| {
                let k = kinovna.iter().find(|k| k.id == *id).unwrap();
                (k.username.as_str(), u.name.as_str())
            })
            .collect();
        assert_eq!(names, vec![("Michal", "michal"), ("petra", "Petra.N")]);
        assert_eq!(errors.len(), 1);
    }

    #[test]
    fn skipped_users_are_not_paired() {
        let kinovna = [kin("Michal"), kin("petra"), kin("jan")];
        let jellyfin = [jf("michal", false), jf("Petra.N", false), jf("jan", false)];
        // Kinovna name and Jellyfin name, case-insensitive
        let (pairs, errors) = pair_users(&kinovna, &jellyfin, "petra = petra.n", "MICHAL; petra.n");
        assert!(errors.is_empty());
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].1.name, "jan");
    }
}
