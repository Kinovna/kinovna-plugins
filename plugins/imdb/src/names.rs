//! Titles for comparison and the order of search results.
//!
//! Normalization matches the core (matching found files): lowercase without diacritics
//! and punctuation, "Beatles Anthology, The" = "The Beatles Anthology", `&` = `and`.

use unicode_normalization::UnicodeNormalization;

/// Title for comparison: lowercase without diacritics, words separated by a single space.
pub fn normalize(title: &str) -> String {
    let lower = title.trim().to_lowercase();
    let lower = ["the", "a", "an"]
        .iter()
        .find_map(|article| {
            lower
                .strip_suffix(&format!(", {article}"))
                .map(|rest| format!("{article} {rest}"))
        })
        .unwrap_or(lower);
    let plain: String = lower
        .replace('&', " and ")
        .nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .collect();
    plain
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Normalized title without a leading English article ("the matrix" → "matrix").
fn without_article(name: &str) -> &str {
    ["the ", "a ", "an "]
        .iter()
        .find_map(|a| name.strip_prefix(a).filter(|rest| !rest.is_empty()))
        .unwrap_or(name)
}

/// How well a title fits the query (lower = better).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Match {
    /// The same title (even without a leading article).
    Exact,
    /// The title starts with the query (whole words).
    Prefix,
    /// The query is in the title as whole words in a row.
    Contains,
    /// All query words are in the title, in any order.
    Words,
}

/// Does `name` contain the whole words of `query` in a row?
fn has_phrase(name: &str, query: &str) -> bool {
    format!(" {name} ").contains(&format!(" {query} "))
}

/// Match of a normalized title with a normalized query.
pub fn match_name(name: &str, query: &str) -> Option<Match> {
    if name == query || without_article(name) == without_article(query) {
        Some(Match::Exact)
    } else if format!("{name} ").starts_with(&format!("{query} "))
        || format!("{} ", without_article(name)).starts_with(&format!("{query} "))
    {
        Some(Match::Prefix)
    } else if has_phrase(name, query) {
        Some(Match::Contains)
    } else {
        let words: Vec<&str> = name.split(' ').collect();
        let wanted: Vec<&str> = without_article(query).split(' ').collect();
        // articles and conjunctions in the query do not matter ("lord of the rings fellowship of the ring")
        (wanted.len() > 1
            && wanted
                .iter()
                .all(|w| matches!(*w, "the" | "a" | "an" | "of" | "and") || words.contains(w)))
        .then_some(Match::Words)
    }
}

/// Separator of a title's normalized titles (in the index file and in memory).
pub const SEP: char = '\x1f';

/// Best match from several titles of a title (normalized titles separated by [`SEP`]).
pub fn best_match(names: &str, query: &str) -> Option<Match> {
    names.split(SEP).filter_map(|n| match_name(n, query)).min()
}

/// Candidate year relative to the searched one: 0 = same, larger = farther, `None` = does not fit. A movie may be
/// up to a year newer and up to three years older (festival, late Czech premiere), same as
/// recognition in the core; series ±1.
pub fn year_distance(candidate: Option<u16>, wanted: Option<u16>, series: bool) -> Option<u16> {
    match (candidate, wanted) {
        (_, None) => Some(0),
        (Some(c), Some(w)) if series && c.abs_diff(w) <= 1 => Some(c.abs_diff(w)),
        (Some(c), Some(w)) if !series && c <= w + 1 && c + 3 >= w => Some(c.abs_diff(w)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_like_core() {
        assert_eq!(normalize("  Pelíšky "), "pelisky");
        assert_eq!(normalize("Beatles Anthology, The"), "the beatles anthology");
        assert_eq!(normalize("Tom & Jerry"), "tom and jerry");
        assert_eq!(
            normalize("Mission: Impossible – Fallout"),
            "mission impossible fallout"
        );
        assert_eq!(normalize("Šakalí léta"), "sakali leta");
        assert_eq!(normalize("Léon"), "leon");
        assert_eq!(normalize("!!!"), "");
    }

    #[test]
    fn match_classes() {
        assert_eq!(
            match_name("forrest gump", "forrest gump"),
            Some(Match::Exact)
        );
        assert_eq!(match_name("the matrix", "matrix"), Some(Match::Exact));
        assert_eq!(match_name("matrix", "the matrix"), Some(Match::Exact));
        assert_eq!(
            match_name("forrest gump 2", "forrest gump"),
            Some(Match::Prefix)
        );
        assert_eq!(
            match_name("the matrix reloaded", "matrix"),
            Some(Match::Prefix)
        );
        assert_eq!(
            match_name("a tale of forrest gump", "forrest gump"),
            Some(Match::Contains)
        );
        // only whole words: "it" does not find "kitchen"
        assert_eq!(match_name("hells kitchen", "it"), None);
        assert_eq!(match_name("forrest gumpy", "forrest gump"), None);
        assert_eq!(
            match_name(
                "the lord of the rings the fellowship of the ring",
                "lord of the rings fellowship of the ring"
            ),
            Some(Match::Words)
        );
        assert_eq!(match_name("gump", "forrest"), None);
        assert_eq!(
            best_match("the matrix\x1fmatrix", "matrix"),
            Some(Match::Exact)
        );
        assert!(
            Match::Exact < Match::Prefix
                && Match::Prefix < Match::Contains
                && Match::Contains < Match::Words
        );
    }

    #[test]
    fn year_window() {
        // movie: up to a year newer and up to three older
        assert_eq!(year_distance(Some(1994), Some(1994), false), Some(0));
        assert_eq!(year_distance(Some(1995), Some(1994), false), Some(1));
        assert_eq!(year_distance(Some(1991), Some(1994), false), Some(3));
        assert_eq!(year_distance(Some(1990), Some(1994), false), None);
        assert_eq!(year_distance(Some(1996), Some(1994), false), None);
        // series ±1
        assert_eq!(year_distance(Some(1993), Some(1994), true), Some(1));
        assert_eq!(year_distance(Some(1992), Some(1994), true), None);
        assert_eq!(year_distance(None, Some(1994), false), None);
        assert_eq!(year_distance(None, None, true), Some(0));
    }
}
