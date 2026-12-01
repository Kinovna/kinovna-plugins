//! Name templates for renaming by metadata (`{title}.{year}.{resolution}…`), stored
//! in the plugin settings. Presets: release style (default), Plex/Jellyfin and Sonarr.

use serde::{Deserialize, Serialize};

/// Word separator in token values (`Rambo.Do.pekla` / `Rambo Do pekla`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Separator {
    #[default]
    Dot,
    Space,
}

impl Separator {
    pub fn char(self) -> char {
        match self {
            Self::Dot => '.',
            Self::Space => ' ',
        }
    }
}

/// Naming rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Naming {
    /// Movie without extension.
    pub movie: String,
    /// Episode without extension.
    pub episode: String,
    pub separator: Separator,
    /// Without diacritics (`Zpět` → `Zpet`).
    pub ascii: bool,
}

impl Default for Naming {
    fn default() -> Self {
        preset("release").expect("release preset")
    }
}

/// Presets for the UI (id → rules).
pub const PRESETS: &[&str] = &["release", "plex", "sonarr"];

pub fn preset(id: &str) -> Option<Naming> {
    Some(match id {
        "release" => Naming {
            movie: "{title}.{year}.{edition}.{languages}.{resolution}.{service}.{source}.{hdr}.{audio}.{codec}-{group}".into(),
            episode: "{series}.{code}.{title}.{edition}.{languages}.{resolution}.{service}.{source}.{hdr}.{audio}.{codec}-{group}".into(),
            separator: Separator::Dot,
            ascii: true,
        },
        "plex" => Naming {
            movie: "{title} ({year})".into(),
            episode: "{series} - {code} - {title}".into(),
            separator: Separator::Space,
            ascii: false,
        },
        "sonarr" => Naming {
            movie: "{title} ({year}) [{quality}] [{audio_langs}]".into(),
            episode: "{series} - {code} - {title} [{quality}] [{audio_langs}]".into(),
            separator: Separator::Space,
            ascii: false,
        },
        _ => return None,
    })
}

/// Tokens for the UI help.
pub const TOKENS: &[&str] = &[
    "{title}",
    "{series}",
    "{year}",
    "{code}",
    "{season:00}",
    "{episode:00}",
    "{edition}",
    "{languages}",
    "{audio_langs}",
    "{subs}",
    "{quality}",
    "{resolution}",
    "{service}",
    "{source}",
    "{hdr}",
    "{audio}",
    "{codec}",
    "{group}",
];

impl Naming {
    /// Empty templates → default.
    pub fn normalize(&mut self) {
        let default = Self::default();
        self.movie = self.movie.trim().to_owned();
        self.episode = self.episode.trim().to_owned();
        if self.movie.is_empty() {
            self.movie = default.movie;
        }
        if self.episode.is_empty() {
            self.episode = default.episode;
        }
    }
}

/// Token values (empty = the token disappears along with the separators around it).
#[derive(Debug, Clone, Default)]
pub struct Values {
    /// Movie, or the series for an episode.
    pub title: String,
    pub year: Option<u16>,
    /// Season and episode.
    pub episode: Option<(u16, u16)>,
    pub episode_title: Option<String>,
    /// Multi-word parts (`Directors.Cut`, `BluRay.REMUX`) are joined with the template separator.
    pub edition: Vec<String>,
    /// Audio languages as for releases (nothing when it is English only).
    pub languages: Vec<String>,
    /// All audio languages.
    pub audio_langs: Vec<String>,
    /// Subtitle languages (embedded and next to the video).
    pub subs: Vec<String>,
    pub resolution: Option<String>,
    pub service: Option<String>,
    pub source: Option<String>,
    pub hdr: Vec<String>,
    pub audio: Option<String>,
    pub codec: Option<String>,
    pub group: Option<String>,
}

impl Naming {
    /// Name without extension; an empty result of a custom template → the default template.
    pub fn render(&self, v: &Values) -> Option<String> {
        let template = if v.episode.is_some() {
            &self.episode
        } else {
            &self.movie
        };
        let name = render(template, v, self);
        if !name.is_empty() {
            return Some(name);
        }
        let default = Self::default();
        let name = render(
            if v.episode.is_some() {
                &default.episode
            } else {
                &default.movie
            },
            v,
            &default,
        );
        (!name.is_empty()).then_some(name)
    }
}

fn pad(n: u16, format: Option<&str>) -> String {
    let width = format.map_or(0, |f| f.chars().filter(|c| *c == '0').count());
    format!("{n:0width$}")
}

/// Token value; an unknown token stays as it is.
fn token(name: &str, format: Option<&str>, v: &Values, n: &Naming) -> Option<String> {
    let sep = n.separator.char().to_string();
    let join = |list: &[String], with: &str| {
        list.iter()
            .map(|s| s.replace('.', &sep))
            .collect::<Vec<_>>()
            .join(with)
    };
    let opt = |o: &Option<String>| o.clone().unwrap_or_default();
    let episode = v.episode.is_some();
    Some(match name.to_ascii_lowercase().as_str() {
        // for an episode {title} = the episode title, the series is {series}
        "title" if episode => v
            .episode_title
            .as_deref()
            .map(|t| words(t, n))
            .unwrap_or_default(),
        "title" => words(&v.title, n),
        "series" => {
            if episode {
                words(&v.title, n)
            } else {
                String::new()
            }
        }
        "year" => v.year.map(|y| y.to_string()).unwrap_or_default(),
        "code" => v
            .episode
            .map(|(s, e)| format!("S{s:02}E{e:02}"))
            .unwrap_or_default(),
        "season" => v.episode.map(|(s, _)| pad(s, format)).unwrap_or_default(),
        "episode" => v.episode.map(|(_, e)| pad(e, format)).unwrap_or_default(),
        "edition" => join(&v.edition, &sep),
        "languages" => join(&v.languages, &sep),
        "audio_langs" => v.audio_langs.join("+"),
        "subs" => v.subs.join("+"),
        "resolution" => opt(&v.resolution),
        "service" => opt(&v.service),
        "source" => opt(&v.source).replace('.', &sep),
        "quality" => [opt(&v.source).replace('.', &sep), opt(&v.resolution)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("-"),
        "hdr" => join(&v.hdr, &sep),
        "audio" => opt(&v.audio),
        "codec" => opt(&v.codec),
        "group" => opt(&v.group),
        _ => return None,
    })
}

/// Template → name; empty tokens leave no stray separators or empty brackets.
pub fn render(template: &str, v: &Values, n: &Naming) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        };
        let inner = &after[..end];
        let (name, format) = match inner.split_once(':') {
            Some((n, f)) => (n.trim(), Some(f)),
            None => (inner.trim(), None),
        };
        match token(name, format, v, n) {
            Some(value) => out.push_str(&value),
            None => out.push_str(&rest[start..start + end + 2]),
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    tidy(&safe(&out))
}

/// Characters forbidden in file names (Windows and Linux) removed, a colon becomes a dash.
fn safe(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            ':' => '-',
            '<' | '>' | '"' | '/' | '\\' | '|' | '?' | '*' => ' ',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}

/// Cleanup after empty tokens: `..`, `[]`, `(.`, `.-`, `- -` and separators at the edges.
fn tidy(text: &str) -> String {
    let mut s = text.to_owned();
    loop {
        let mut next = s.clone();
        for (from, to) in [
            ("()", ""),
            ("[]", ""),
            ("( ", "("),
            (" )", ")"),
            ("[ ", "["),
            (" ]", "]"),
            ("(.", "("),
            (".)", ")"),
            ("[.", "["),
            (".]", "]"),
            ("  ", " "),
            ("..", "."),
            (". .", "."),
            (".-", "-"),
            ("- -", "-"),
            ("-.", "."),
        ] {
            next = next.replace(from, to);
        }
        if next == s {
            break;
        }
        s = next;
    }
    s.trim_matches(|c: char| c == ' ' || c == '-' || c == '.' || c == '_')
        .to_owned()
}

/// Text as part of a name by the rules: with dots only letters and digits
/// (`Rambo: Do pekla a zpět` → `Rambo.Do.pekla.a.zpet`), with spaces readable
/// (`Rambo - Do pekla a zpět`).
pub fn words(text: &str, n: &Naming) -> String {
    match n.separator {
        Separator::Dot => dotted(text, n.ascii),
        Separator::Space => {
            let text: String = text
                .replace(':', " -")
                .chars()
                .map(|c| if n.ascii { fold(c) } else { c.to_string() })
                .collect();
            safe(&text)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .trim_matches('.')
                .to_owned()
        }
    }
}

fn dotted(text: &str, ascii: bool) -> String {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        match c {
            '\'' | '’' | '‘' | '`' | '´' => continue,
            '&' => {
                if !out.is_empty() {
                    out.push('.');
                }
                out.push_str("and");
                gap = true;
                continue;
            }
            _ => {}
        }
        let plain = if ascii { fold(c) } else { c.to_string() };
        let ok = !plain.is_empty()
            && plain.chars().all(|p| {
                if ascii {
                    p.is_ascii_alphanumeric()
                } else {
                    p.is_alphanumeric()
                }
            });
        if ok {
            if gap && !out.is_empty() {
                out.push('.');
            }
            gap = false;
            out.push_str(&plain);
        } else {
            gap = true;
        }
    }
    out
}

/// Character without diacritics (common European letters), others unchanged.
fn fold(c: char) -> String {
    let lower = c.to_lowercase().next().unwrap_or(c);
    let base = match lower {
        'á' | 'à' | 'â' | 'ä' | 'ã' | 'å' | 'ā' | 'ą' => "a",
        'č' | 'ç' | 'ć' => "c",
        'ď' | 'đ' => "d",
        'é' | 'è' | 'ê' | 'ë' | 'ě' | 'ē' | 'ę' => "e",
        'í' | 'ì' | 'î' | 'ï' | 'ī' => "i",
        'ľ' | 'ĺ' | 'ł' => "l",
        'ň' | 'ñ' | 'ń' => "n",
        'ó' | 'ò' | 'ô' | 'ö' | 'õ' | 'ø' | 'ő' | 'ō' => "o",
        'ř' | 'ŕ' => "r",
        'š' | 'ś' | 'ş' => "s",
        'ť' | 'ţ' => "t",
        'ú' | 'ù' | 'û' | 'ü' | 'ů' | 'ű' | 'ū' => "u",
        'ý' | 'ÿ' => "y",
        'ž' | 'ź' | 'ż' => "z",
        'ß' => return "ss".into(),
        'æ' => "ae",
        'œ' => "oe",
        _ => return c.to_string(),
    };
    if c.is_uppercase() {
        let mut s = base.to_uppercase();
        // "Œ" → "Oe", not "OE"
        if s.len() > 1 {
            s = s[..1].to_owned() + &s[1..].to_lowercase();
        }
        s
    } else {
        base.into()
    }
}

/// Sample values for the template preview in settings.
pub fn samples() -> [Values; 2] {
    let tech = Values {
        languages: vec!["CZ".into(), "EN".into()],
        audio_langs: vec!["CZ".into(), "EN".into()],
        subs: vec!["CZ".into(), "EN".into()],
        resolution: Some("1080p".into()),
        source: Some("WEB-DL".into()),
        service: Some("AMZN".into()),
        audio: Some("DDP5.1".into()),
        codec: Some("H264".into()),
        group: Some("GRP".into()),
        ..Values::default()
    };
    [
        Values {
            title: "Rambo: Do pekla a zpět".into(),
            year: Some(1988),
            hdr: vec!["HDR".into()],
            resolution: Some("2160p".into()),
            ..tech.clone()
        },
        Values {
            title: "Breaking Bad".into(),
            year: Some(2008),
            episode: Some((1, 2)),
            episode_title: Some("Cat's in the Bag...".into()),
            ..tech
        },
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_render_samples() {
        let [movie, episode] = samples();
        let release = Naming::default();
        assert_eq!(
            release.render(&movie).as_deref(),
            Some("Rambo.Do.pekla.a.zpet.1988.CZ.EN.2160p.AMZN.WEB-DL.HDR.DDP5.1.H264-GRP")
        );
        assert_eq!(
            release.render(&episode).as_deref(),
            Some("Breaking.Bad.S01E02.Cats.in.the.Bag.CZ.EN.1080p.AMZN.WEB-DL.DDP5.1.H264-GRP")
        );
        let plex = preset("plex").unwrap();
        assert_eq!(
            plex.render(&movie).as_deref(),
            Some("Rambo - Do pekla a zpět (1988)")
        );
        assert_eq!(
            plex.render(&episode).as_deref(),
            Some("Breaking Bad - S01E02 - Cat's in the Bag")
        );
        let sonarr = preset("sonarr").unwrap();
        assert_eq!(
            sonarr.render(&episode).as_deref(),
            Some("Breaking Bad - S01E02 - Cat's in the Bag [WEB-DL-1080p] [CZ+EN]")
        );
    }

    #[test]
    fn empty_tokens_leave_no_gaps() {
        let v = Values {
            title: "X".into(),
            codec: None,
            group: Some("GRP".into()),
            audio: Some("AAC2.0".into()),
            ..Values::default()
        };
        assert_eq!(
            Naming::default().render(&v).as_deref(),
            Some("X.AAC2.0-GRP")
        );
        let n = Naming {
            movie: "{title} ({year}) [{quality}] {unknown}".into(),
            separator: Separator::Space,
            ..Naming::default()
        };
        assert_eq!(n.render(&v).as_deref(), Some("X {unknown}"));
        let n = Naming {
            movie: "{year}".into(),
            ..Naming::default()
        };
        // empty result → default template
        assert_eq!(n.render(&v).as_deref(), Some("X.AAC2.0-GRP"));
    }

    #[test]
    fn cleans_titles() {
        let dot = Naming::default();
        assert_eq!(words("Schindler's List", &dot), "Schindlers.List");
        assert_eq!(words("Fast & Furious", &dot), "Fast.and.Furious");
        assert_eq!(
            words("Šíleně smutná princezna", &dot),
            "Silene.smutna.princezna"
        );
        assert_eq!(words("WALL·E", &dot), "WALL.E");
        assert_eq!(words("???", &dot), "");
        let keep = Naming {
            ascii: false,
            ..Naming::default()
        };
        assert_eq!(words("Šíleně smutná", &keep), "Šíleně.smutná");
        let space = preset("plex").unwrap();
        assert_eq!(
            words("Star Wars: Episode IV", &space),
            "Star Wars - Episode IV"
        );
    }
}
