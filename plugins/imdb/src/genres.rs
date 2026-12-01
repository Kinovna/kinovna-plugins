//! IMDb genres under the names TMDB uses (built-in source): in library filters, titles
//! from IMDb and TMDB then do not mix ("Comedy" vs. "Komedie"). Genres TMDB does not have (Biography,
//! Sport, Short) have their own translation.

/// Text language: English, Czech, Slovak.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Language {
    En,
    Cs,
    Sk,
}

impl Language {
    /// From the metadata language (`cs-CZ`, `sk`, `en-US`...); other languages use English.
    pub fn of(lang: &str) -> Self {
        let lang = lang.to_ascii_lowercase();
        if lang.starts_with("cs") || lang.starts_with("cz") {
            Self::Cs
        } else if lang.starts_with("sk") {
            Self::Sk
        } else {
            Self::En
        }
    }

    fn pick(self, [en, cs, sk]: [&'static str; 3]) -> &'static str {
        match self {
            Self::En => en,
            Self::Cs => cs,
            Self::Sk => sk,
        }
    }
}

/// IMDb genre → (en, cs, sk) per TMDB; `None` = omit.
fn movie_genre(imdb: &str) -> Option<[&'static str; 3]> {
    Some(match imdb {
        "Action" => ["Action", "Akční", "Akčný"],
        "Adventure" => ["Adventure", "Dobrodružný", "Dobrodružný"],
        "Animation" => ["Animation", "Animovaný", "Animovaný"],
        "Biography" => ["Biography", "Životopisný", "Životopisný"],
        "Comedy" => ["Comedy", "Komedie", "Komédia"],
        "Crime" | "Film-Noir" => ["Crime", "Krimi", "Kriminálny"],
        "Documentary" => ["Documentary", "Dokumentární", "Dokumentárny"],
        "Drama" => ["Drama", "Drama", "Dráma"],
        "Family" => ["Family", "Rodinný", "Rodinný"],
        "Fantasy" => ["Fantasy", "Fantasy", "Fantasy"],
        "Game-Show" | "Reality-TV" => ["Reality", "Reality", "Reality"],
        "History" => ["History", "Historický", "Historický"],
        "Horror" => ["Horror", "Horor", "Horror"],
        "Music" | "Musical" => ["Music", "Hudební", "Hudobný"],
        "Mystery" => ["Mystery", "Mysteriózní", "Mysteriózny"],
        "News" => ["News", "Zprávy", "Správy"],
        "Romance" => ["Romance", "Romantický", "Romantický"],
        "Sci-Fi" => ["Science Fiction", "Vědeckofantastický", "Sci-Fi"],
        "Short" => ["Short", "Krátkometrážní", "Krátkometrážny"],
        "Sport" => ["Sport", "Sportovní", "Športový"],
        "Talk-Show" => ["Talk", "Talk show", "Talk show"],
        "Thriller" => ["Thriller", "Thriller", "Thriller"],
        "War" => ["War", "Válečný", "Vojnový"],
        "Western" => ["Western", "Western", "Western"],
        _ => return None,
    })
}

/// Title genres in language `lang`: series "Action & Adventure" as in TMDB, without repetition.
pub fn localized(imdb: &[String], series: bool, lang: Language) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for genre in imdb {
        let names = match genre.as_str() {
            "Action" | "Adventure" if series => Some([
                "Action & Adventure",
                "Action & Adventure",
                "Akčný a Dobrodružný",
            ]),
            other => movie_genre(other),
        };
        if let Some(names) = names {
            let name = lang.pick(names).to_owned();
            if !out.contains(&name) {
                out.push(name);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn maps_to_tmdb_names() {
        let g = list(&["Comedy", "Drama", "Sci-Fi", "Adult"]);
        assert_eq!(
            localized(&g, false, Language::En),
            list(&["Comedy", "Drama", "Science Fiction"])
        );
        assert_eq!(
            localized(&g, false, Language::Cs),
            list(&["Komedie", "Drama", "Vědeckofantastický"])
        );
        assert_eq!(
            localized(&g, false, Language::Sk),
            list(&["Komédia", "Dráma", "Sci-Fi"])
        );
        // series: action and adventure as one TMDB genre
        assert_eq!(
            localized(&list(&["Action", "Adventure", "Crime"]), true, Language::Cs),
            list(&["Action & Adventure", "Krimi"])
        );
        assert_eq!(
            localized(&list(&["Music", "Musical"]), false, Language::Cs),
            list(&["Hudební"])
        );
    }

    #[test]
    fn language_of_metadata_lang() {
        assert_eq!(Language::of("cs-CZ"), Language::Cs);
        assert_eq!(Language::of("sk"), Language::Sk);
        assert_eq!(Language::of("en-US"), Language::En);
        assert_eq!(Language::of("de"), Language::En);
    }
}
