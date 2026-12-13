//! ČSFD as a metadata source: converting ČSFD pages to search candidates, title metadata (including
//! seasons and episodes), cast and core people.

use kinovna_extensions::types::{ExternalId, ItemKind};
use kinovna_plugin_sdk::{
    Credit, CreditKind, CreditPerson, EpisodeMetadata, ItemMetadata, MetadataCandidate,
    PersonMetadata, SeasonMetadata,
};

use crate::PROVIDER;
use crate::parse::{Creator, Episodes, Found, Title};

/// At most this many search candidates.
const SEARCH_LIMIT: usize = 20;
/// How many actors a title stores (as with TMDB).
const MAX_CAST: usize = 25;
/// ČSFD creator groups → TMDB job (as the core and clients know it) and how many people.
const CREW: &[(&str, &str, usize)] = &[
    ("Režie", "Director", 3),
    ("Scénář", "Screenplay", 3),
    ("Předloha", "Novel", 2),
    ("Hudba", "Original Music Composer", 2),
    ("Kamera", "Director of Photography", 2),
    ("Produkce", "Producer", 3),
];
const CAST: &str = "Hrají";
/// Qualifiers in movie results that are not movies.
const NOT_MOVIES: &[&str] = &["epizoda", "série", "seriál", "TV seriál", "TV pořad"];
/// Series parts in series results (the title is the whole series).
const NOT_SERIES: &[&str] = &["epizoda", "série"];

fn external(kind: ItemKind, id: impl Into<String>) -> ExternalId {
    ExternalId {
        provider: PROVIDER.into(),
        kind,
        id: id.into(),
    }
}

/// Comparable name: lowercase without diacritics and punctuation.
pub fn comparable(s: &str) -> String {
    let folded: String = s
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' => 'a',
            'č' | 'ç' | 'ć' => 'c',
            'ď' => 'd',
            'é' | 'ě' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ľ' | 'ĺ' | 'ł' => 'l',
            'ň' | 'ñ' | 'ń' => 'n',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ő' => 'o',
            'ř' | 'ŕ' => 'r',
            'š' | 'ś' => 's',
            'ť' => 't',
            'ú' | 'ů' | 'ù' | 'û' | 'ü' | 'ű' => 'u',
            'ý' | 'ÿ' => 'y',
            'ž' | 'ź' | 'ż' => 'z',
            c if c.is_alphanumeric() => c,
            _ => ' ',
        })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Does the year match? Movie: up to a year newer and up to three years older (festival, late Czech premiere), the same
/// as recognition in the core; series ±1.
fn year_fits(kind: ItemKind, wanted: u16, found: u16) -> bool {
    match kind {
        ItemKind::Series => wanted.abs_diff(found) <= 1,
        _ => found <= wanted + 1 && found + 3 >= wanted,
    }
}

/// Search candidates: exact name with a matching year first, then a matching year, then ČSFD order.
pub fn candidates(
    found: Vec<Found>,
    query: &str,
    year: Option<u16>,
    kind: ItemKind,
) -> Vec<MetadataCandidate> {
    let wanted = comparable(query);
    let mut ranked: Vec<(u8, usize, Found)> = found
        .into_iter()
        .filter(|f| {
            let skip = if kind == ItemKind::Series {
                NOT_SERIES
            } else {
                NOT_MOVIES
            };
            f.subtype.as_deref().is_none_or(|s| !skip.contains(&s))
        })
        .enumerate()
        .map(|(order, f)| {
            let exact = comparable(&f.title) == wanted
                || f.other_name.as_deref().map(comparable).as_deref() == Some(wanted.as_str());
            let year_ok = match (year, f.year) {
                (Some(y), Some(fy)) => year_fits(kind, y, fy),
                (Some(_), None) => false,
                (None, _) => true,
            };
            let score = match (exact, year_ok) {
                (true, true) => 0,
                (false, true) => 1,
                (true, false) => 2,
                (false, false) => 3,
            };
            (score, order, f)
        })
        .collect();
    ranked.sort_by_key(|(score, order, _)| (*score, *order));
    ranked
        .into_iter()
        .take(SEARCH_LIMIT)
        .map(|(_, _, f)| MetadataCandidate {
            external_id: external(kind, f.id),
            // the other name from the result (mostly the original): the core identifies found files by it
            original_title: f
                .other_name
                .filter(|n| comparable(n) != comparable(&f.title)),
            title: f.title,
            year: f.year,
            // a result only has country and genres: they help distinguish identical names
            overview: match (f.subtype, f.summary) {
                (Some(t), Some(s)) => Some(format!("{t} · {s}")),
                (t, s) => t.or(s),
            },
            poster_url: f.poster_url,
        })
        .collect()
}

fn credits(title: &Title) -> Vec<Credit> {
    let mut out = Vec::new();
    for (group, people) in &title.creators {
        if group == CAST {
            out.extend(
                people
                    .iter()
                    .take(MAX_CAST)
                    .enumerate()
                    .map(|(i, p)| Credit {
                        person: CreditPerson {
                            id: p.id.clone(),
                            name: p.name.clone(),
                            profile_url: None,
                        },
                        kind: CreditKind::Cast,
                        character: None,
                        job: None,
                        order: i as u16,
                    }),
            );
        } else if let Some((_, job, max)) = CREW.iter().find(|(g, _, _)| g == group) {
            out.extend(people.iter().take(*max).enumerate().map(|(i, p)| Credit {
                person: CreditPerson {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    profile_url: None,
                },
                kind: CreditKind::Crew,
                character: None,
                job: Some((*job).to_owned()),
                order: i as u16,
            }));
        }
    }
    out
}

/// Seasons and episodes from the episode list (`Série 1` → season 1).
fn seasons(list: Episodes) -> Vec<SeasonMetadata> {
    let mut out: Vec<SeasonMetadata> = Vec::new();
    for e in list.episodes {
        let season = match out.iter_mut().find(|s| s.season_number == e.season) {
            Some(s) => s,
            None => {
                let title = list
                    .seasons
                    .iter()
                    .find(|(n, _)| *n == e.season)
                    .map(|(_, t)| t.clone())
                    .unwrap_or_else(|| format!("Série {}", e.season));
                out.push(SeasonMetadata {
                    season_number: e.season,
                    title,
                    overview: None,
                    poster_url: None,
                    episodes: Vec::new(),
                });
                out.last_mut().expect("just pushed")
            }
        };
        if !season.episodes.iter().any(|x| x.episode_number == e.number) {
            season.episodes.push(EpisodeMetadata {
                season_number: e.season,
                episode_number: e.number,
                title: e.title,
                overview: None,
                runtime_minutes: None,
                air_date: None,
                still_url: None,
            });
        }
    }
    out.sort_by_key(|s| s.season_number);
    for s in &mut out {
        s.episodes.sort_by_key(|e| e.episode_number);
    }
    out
}

/// Title metadata: ČSFD rating (0-100 %) as 0-10.
pub fn metadata(
    id: &str,
    kind: ItemKind,
    title: Title,
    episodes: Option<Episodes>,
) -> ItemMetadata {
    let credits = credits(&title);
    ItemMetadata {
        external_id: external(kind, id),
        kind,
        title: title.title,
        original_title: title.original_title,
        year: title.year,
        overview: title.plot,
        runtime_minutes: title.runtime_minutes,
        genres: title.genres,
        other_ids: Vec::new(),
        seasons: episodes.map(seasons).unwrap_or_default(),
        age_rating: None,
        adult: false,
        rating: title.rating_percent.map(|p| p.round() / 10.0),
        rating_votes: title.rating_votes,
        credits,
    }
}

pub fn person(id: &str, c: Creator) -> PersonMetadata {
    PersonMetadata {
        id: id.to_owned(),
        name: c.name,
        biography: c.biography,
        birthday: c.birthday,
        deathday: c.deathday,
        place_of_birth: c.place_of_birth,
        known_for: None,
        profile_url: c.photo_url,
        imdb_id: None,
    }
}

/// Kind by page: a series has a list of seasons or episodes.
/// ČSFD kinds that are a series even without an episode list (a show without listed episodes).
const SERIES_TYPES: &[&str] = &["seriál", "pořad", "série", "tv seriál", "tv pořad"];

fn series_like(title: &Title) -> bool {
    title.has_episodes
        || title
            .subtype
            .as_deref()
            .is_some_and(|t| SERIES_TYPES.contains(&t.to_lowercase().as_str()))
}

pub fn kind_matches(kind: ItemKind, title: &Title) -> bool {
    match kind {
        ItemKind::Series => series_like(title),
        ItemKind::Movie => !series_like(title),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::{Episode, Person};

    fn found(id: &str, title: &str, year: Option<u16>, subtype: Option<&str>) -> Found {
        Found {
            id: id.into(),
            title: title.into(),
            year,
            subtype: subtype.map(str::to_owned),
            poster_url: None,
            summary: None,
            other_name: None,
        }
    }

    #[test]
    fn other_name_is_the_original_title() {
        // real search for a release name: ČSFD lists the Czech title, the matched name under it
        let mut chimp = found("596790", "Americký šimpanz", Some(2017), Some("TV film"));
        chimp.other_name = Some("American Chimpanzee".into());
        let mut same = found("1", "Pelíšky", Some(1999), None);
        same.other_name = Some("Pelíšky".into());
        let c = candidates(
            vec![found("9", "Jiný", Some(2017), None), chimp, same],
            "American Chimpanzee",
            Some(2017),
            ItemKind::Movie,
        );
        assert_eq!(c[0].external_id.id, "596790", "matched by the other name");
        assert_eq!(c[0].original_title.as_deref(), Some("American Chimpanzee"));
        assert_eq!(c[2].original_title, None, "same as the title");
    }

    #[test]
    fn ranking_and_kind_filter() {
        let list = vec![
            found("2", "Pelíšky 2", Some(2010), None),
            found("3", "Film o filmu: Pelíšky", Some(1999), Some("TV film")),
            found("4", "Pelíšky", Some(1999), Some("epizoda")),
            found("1", "Pelíšky", Some(1999), None),
        ];
        let c = candidates(list, "pelisky", Some(2001), ItemKind::Movie);
        let ids: Vec<&str> = c.iter().map(|c| c.external_id.id.as_str()).collect();
        assert_eq!(ids, vec!["1", "3", "2"], "episode dropped, year window -3");
        assert_eq!(c[1].overview.as_deref(), Some("TV film"));
        let series = vec![
            found("1", "MOST!", Some(2019), Some("seriál")),
            found("2", "MOST! - Epizoda 1", Some(2019), Some("epizoda")),
        ];
        assert_eq!(candidates(series, "most!", None, ItemKind::Series).len(), 1);
        assert!(year_fits(ItemKind::Movie, 2024, 2022));
        assert!(!year_fits(ItemKind::Movie, 2020, 2022));
        assert!(!year_fits(ItemKind::Series, 2024, 2022));
    }

    #[test]
    fn show_is_a_series_even_without_episodes() {
        let show = Title {
            subtype: Some("pořad".into()),
            ..Title::default()
        };
        assert!(kind_matches(ItemKind::Series, &show));
        assert!(!kind_matches(ItemKind::Movie, &show));
        let tv_film = Title {
            subtype: Some("TV film".into()),
            ..Title::default()
        };
        assert!(kind_matches(ItemKind::Movie, &tv_film));
        assert!(!kind_matches(ItemKind::Series, &tv_film));
        let with_episodes = Title {
            has_episodes: true,
            ..Title::default()
        };
        assert!(kind_matches(ItemKind::Series, &with_episodes));
    }

    #[test]
    fn credits_map_to_tmdb_jobs() {
        let p = |id: &str| Person {
            id: id.into(),
            name: format!("P{id}"),
        };
        let t = Title {
            title: "X".into(),
            creators: vec![
                ("Režie".into(), vec![p("1")]),
                ("Hrají".into(), vec![p("2"), p("3")]),
                ("Kostýmy".into(), vec![p("4")]),
            ],
            rating_percent: Some(91.157),
            ..Title::default()
        };
        let m = metadata("4570", ItemKind::Movie, t, None);
        assert_eq!(m.credits.len(), 3, "unknown group skipped");
        assert_eq!(m.credits[0].job.as_deref(), Some("Director"));
        assert_eq!(m.credits[2].kind, CreditKind::Cast);
        assert_eq!(m.credits[2].order, 1);
        assert_eq!(m.rating, Some(9.1));
        assert_eq!(m.external_id.provider, "csfd");
    }

    #[test]
    fn seasons_from_episode_list() {
        let ep = |s, n| Episode {
            season: s,
            number: n,
            title: format!("E{s}x{n}"),
        };
        let list = Episodes {
            episodes: vec![ep(2, 1), ep(1, 2), ep(1, 1), ep(1, 1)],
            seasons: vec![(1, "Série 1".into())],
            next_page: None,
        };
        let s = seasons(list);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].title, "Série 1");
        assert_eq!(s[1].title, "Série 2");
        assert_eq!(s[0].episodes.len(), 2, "duplicate episode skipped");
        assert_eq!(s[0].episodes[0].episode_number, 1);
    }
}
