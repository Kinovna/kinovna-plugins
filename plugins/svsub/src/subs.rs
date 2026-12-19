//! Subtitle files: languages in names, choosing the source next to a video, the name of the translation
//! (Jellyfin style: `Movie.eng.sdh.srt` → `Movie.cs.sdh.srt`) and decoding to UTF-8.

/// Formats SubTranslate accepts (the extension decides the format).
pub const SUPPORTED: [&str; 5] = ["srt", "vtt", "ass", "ssa", "sub"];

/// Limit of `systemPrompt` in the SubTranslate API.
pub const MAX_PROMPT: usize = 4000;

/// Target languages (ISO 639-1, as SubTranslate and Jellyfin want them) with names in cs, sk, en.
pub const TARGETS: [(&str, [&str; 3]); 11] = [
    ("cs", ["Čeština", "Čeština", "Czech"]),
    ("sk", ["Slovenština", "Slovenčina", "Slovak"]),
    ("en", ["Angličtina", "Angličtina", "English"]),
    ("de", ["Němčina", "Nemčina", "German"]),
    ("pl", ["Polština", "Poľština", "Polish"]),
    ("hu", ["Maďarština", "Maďarčina", "Hungarian"]),
    ("uk", ["Ukrajinština", "Ukrajinčina", "Ukrainian"]),
    ("ru", ["Ruština", "Ruština", "Russian"]),
    ("fr", ["Francouzština", "Francúzština", "French"]),
    ("es", ["Španělština", "Španielčina", "Spanish"]),
    ("it", ["Italština", "Taliančina", "Italian"]),
];

/// Language tokens in file names → ISO 639-1 (common codes and names, like mkvmerge).
const LANGS: &[(&str, &str)] = &[
    ("cs", "cs"),
    ("cz", "cs"),
    ("ces", "cs"),
    ("cze", "cs"),
    ("czech", "cs"),
    ("sk", "sk"),
    ("slo", "sk"),
    ("slk", "sk"),
    ("slovak", "sk"),
    ("en", "en"),
    ("eng", "en"),
    ("english", "en"),
    ("de", "de"),
    ("ger", "de"),
    ("deu", "de"),
    ("german", "de"),
    ("fr", "fr"),
    ("fra", "fr"),
    ("fre", "fr"),
    ("french", "fr"),
    ("es", "es"),
    ("spa", "es"),
    ("spanish", "es"),
    ("it", "it"),
    ("ita", "it"),
    ("italian", "it"),
    ("pl", "pl"),
    ("pol", "pl"),
    ("polish", "pl"),
    ("ru", "ru"),
    ("rus", "ru"),
    ("russian", "ru"),
    ("uk", "uk"),
    ("ukr", "uk"),
    ("ukrainian", "uk"),
    ("hu", "hu"),
    ("hun", "hu"),
    ("hungarian", "hu"),
    ("pt", "pt"),
    ("por", "pt"),
    ("portuguese", "pt"),
    ("nl", "nl"),
    ("dut", "nl"),
    ("nld", "nl"),
    ("dutch", "nl"),
    ("sv", "sv"),
    ("swe", "sv"),
    ("swedish", "sv"),
    ("no", "no"),
    ("nor", "no"),
    ("norwegian", "no"),
    ("da", "da"),
    ("dan", "da"),
    ("danish", "da"),
    ("fi", "fi"),
    ("fin", "fi"),
    ("finnish", "fi"),
    ("ja", "ja"),
    ("jpn", "ja"),
    ("japanese", "ja"),
    ("zh", "zh"),
    ("chi", "zh"),
    ("zho", "zh"),
    ("chinese", "zh"),
    ("ko", "ko"),
    ("kor", "ko"),
    ("korean", "ko"),
    ("und", "und"),
    ("undetermined", "und"),
];

/// Subtitle flags Jellyfin recognizes (`movie.cs.forced.srt`).
const FLAGS: [&str; 6] = ["forced", "foreign", "sdh", "cc", "hi", "default"];

/// Language of a name token as ISO 639-1 (`eng` → `en`).
pub fn lang_of(token: &str) -> Option<&'static str> {
    let token = token.to_ascii_lowercase();
    LANGS.iter().find(|(k, _)| *k == token).map(|(_, v)| *v)
}

/// ISO 639-2/B for a two-letter code (the language of a subtitle candidate in Kinovna).
pub fn iso639_2(code: &str) -> &'static str {
    match code {
        "cs" => "cze",
        "sk" => "slo",
        "en" => "eng",
        "de" => "ger",
        "pl" => "pol",
        "hu" => "hun",
        "uk" => "ukr",
        "ru" => "rus",
        "fr" => "fre",
        "es" => "spa",
        "it" => "ita",
        _ => "und",
    }
}

/// Two-letter code from an ISO 639-2 language of the subtitle search (`cze` → `cs`).
pub fn from_iso639_2(code: &str) -> Option<&'static str> {
    lang_of(code).filter(|l| TARGETS.iter().any(|(t, _)| t == l))
}

fn is_flag(token: &str) -> bool {
    FLAGS.contains(&token.to_ascii_lowercase().as_str())
}

fn is_track(token: &str) -> bool {
    let t = token.to_ascii_lowercase();
    t.strip_prefix("track")
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Splits `dir/name.ext` → (`dir/` or empty, name without extension, extension).
pub fn split(path: &str) -> (&str, &str, &str) {
    let (dir, file) = match path.rfind('/') {
        Some(i) => path.split_at(i + 1),
        None => ("", path),
    };
    match file.rfind('.') {
        Some(i) if i > 0 => (dir, &file[..i], &file[i + 1..]),
        _ => (dir, file, ""),
    }
}

pub fn extension(path: &str) -> String {
    split(path).2.to_ascii_lowercase()
}

pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Path of the translation: always the video name, the target language and the flags of the source, so the
/// folder watcher attaches it to the video (`Movie.eng.mp4` + `Movie.eng.sdh.srt` → `Movie.eng.cs.sdh.srt`,
/// `Movie.mkv` + `Movie.en.forced.srt` → `Movie.cs.forced.srt`).
pub fn output_path(video: &str, source: &str, target: &str) -> String {
    let (dir, video_stem, _) = split(video);
    let (_, source_stem, ext) = split(source);
    let middle = source_stem
        .strip_prefix(video_stem)
        .and_then(|rest| rest.strip_prefix('.'))
        .unwrap_or("");
    let mut name = format!("{dir}{video_stem}.{}", target.to_ascii_lowercase());
    for token in middle.split('.').filter(|t| !t.is_empty()) {
        if lang_of(token).is_none() && (is_flag(token) || is_track(token)) {
            name.push('.');
            name.push_str(token);
        }
    }
    if !ext.is_empty() {
        name.push('.');
        name.push_str(ext);
    }
    name
}

/// External subtitles next to a video (`Video.en.forced.srt` for `Video.mkv`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sidecar {
    /// Relative path in the root.
    pub path: String,
    /// Language from the name (ISO 639-1), `None` = unknown.
    pub lang: Option<&'static str>,
    pub forced: bool,
    pub sdh: bool,
}

/// Subtitles of video `video` among the file names of its folder (text formats only; VobSub
/// `.sub` + `.idx` are pictures and cannot be translated).
pub fn sidecars(video: &str, names: &[String]) -> Vec<Sidecar> {
    let (dir, stem, _) = split(video);
    let prefix = format!("{stem}.");
    let mut out = Vec::new();
    for name in names {
        let Some(rest) = name.strip_prefix(&prefix) else {
            continue;
        };
        let (middle, ext) = match rest.rfind('.') {
            Some(i) => (&rest[..i], &rest[i + 1..]),
            None => ("", rest),
        };
        let ext = ext.to_ascii_lowercase();
        if !SUPPORTED.contains(&ext.as_str()) {
            continue;
        }
        if ext == "sub" {
            let idx = format!("{}.idx", &name[..name.len() - 4]);
            if names.iter().any(|n| n.eq_ignore_ascii_case(&idx)) {
                continue;
            }
        }
        let tokens: Vec<&str> = middle.split('.').filter(|t| !t.is_empty()).collect();
        out.push(Sidecar {
            path: format!("{dir}{name}"),
            lang: tokens.iter().find_map(|t| lang_of(t)),
            forced: tokens
                .iter()
                .any(|t| t.eq_ignore_ascii_case("forced") || t.eq_ignore_ascii_case("foreign")),
            sdh: tokens.iter().any(|t| {
                t.eq_ignore_ascii_case("sdh")
                    || t.eq_ignore_ascii_case("cc")
                    || t.eq_ignore_ascii_case("hi")
            }),
        });
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// Best source for a translation into `target`: the required language, otherwise English, then subtitles without
/// a language, then any other; full subtitles before forced ones and plain before SDH.
pub fn pick_source<'a>(
    sidecars: &'a [Sidecar],
    target: &str,
    source: Option<&str>,
) -> Option<&'a Sidecar> {
    let rank = |s: &Sidecar| -> Option<(u8, bool, bool)> {
        let lang_rank = match (source, s.lang) {
            (_, Some(l)) if l == target => return None,
            (Some(want), Some(l)) if l == want => 0,
            (Some(_), _) => return None,
            (None, Some("en")) => 0,
            (None, None) => 1,
            (None, Some(_)) => 2,
        };
        Some((lang_rank, s.forced, s.sdh))
    };
    sidecars
        .iter()
        .filter_map(|s| rank(s).map(|r| (r, s)))
        .min_by_key(|(r, _)| *r)
        .map(|(_, s)| s)
}

/// Subtitles as text: BOM → strict UTF-8 → fallback windows-1250 (Czech and Slovak SRT).
/// Returns the text and the encoding used.
pub fn decode(bytes: &[u8]) -> (String, &'static str) {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return (String::from_utf8_lossy(rest).into_owned(), "utf-8");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let (text, _) = encoding_rs::UTF_16LE.decode_without_bom_handling(rest);
        return (text.into_owned(), "utf-16le");
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let (text, _) = encoding_rs::UTF_16BE.decode_without_bom_handling(rest);
        return (text.into_owned(), "utf-16be");
    }
    match std::str::from_utf8(bytes) {
        Ok(text) => (text.to_owned(), "utf-8"),
        Err(_) => {
            let (text, _) = encoding_rs::WINDOWS_1250.decode_without_bom_handling(bytes);
            (text.into_owned(), "windows-1250")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_follows_the_video_name_and_keeps_flags() {
        assert_eq!(
            output_path("a/Film.mkv", "a/Film.eng.sdh.srt", "cs"),
            "a/Film.cs.sdh.srt"
        );
        assert_eq!(output_path("Film.mkv", "Film.srt", "cs"), "Film.cs.srt");
        assert_eq!(
            output_path("a/Film.mkv", "a/Film.en.forced.ass", "sk"),
            "a/Film.sk.forced.ass"
        );
        assert_eq!(
            output_path("Film.mkv", "Film.track3.srt", "cs"),
            "Film.cs.track3.srt"
        );
        assert_eq!(output_path("Film.mkv", "Film.cs.srt", "cs"), "Film.cs.srt");
        // the video name itself ends with a language (YTS releases)
        assert_eq!(
            output_path(
                "M/Film.2011.[YTS.MX].eng.mp4",
                "M/Film.2011.[YTS.MX].eng.srt",
                "cs"
            ),
            "M/Film.2011.[YTS.MX].eng.cs.srt"
        );
    }

    #[test]
    fn finds_subtitles_of_the_video() {
        let names: Vec<String> = [
            "Show S01E01.mkv",
            "Show S01E01.en.srt",
            "Show S01E01.en.forced.srt",
            "Show S01E01.cs.srt",
            "Show S01E01.sub",
            "Show S01E01.idx",
            "Show S01E02.en.srt",
            "Show S01E01.nfo",
        ]
        .map(String::from)
        .to_vec();
        let found = sidecars("Season 01/Show S01E01.mkv", &names);
        let paths: Vec<&str> = found.iter().map(|s| s.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "Season 01/Show S01E01.cs.srt",
                "Season 01/Show S01E01.en.forced.srt",
                "Season 01/Show S01E01.en.srt"
            ]
        );
        let best = pick_source(&found, "cs", None).unwrap();
        assert_eq!(best.path, "Season 01/Show S01E01.en.srt");
        assert!(pick_source(&found, "cs", Some("de")).is_none());
        assert_eq!(
            pick_source(&found, "en", None).unwrap().path,
            "Season 01/Show S01E01.cs.srt"
        );
    }

    #[test]
    fn decodes_czech_windows_1250() {
        let (text, enc) = decode(&[0x9E, 0x6C, 0x75, 0x9D, 0x6F, 0x75, 0xE8, 0x6B, 0xFD]);
        assert_eq!(text, "žluťoučký");
        assert_eq!(enc, "windows-1250");
        let (text, enc) = decode("\u{feff}ahoj".as_bytes());
        assert_eq!((text.as_str(), enc), ("ahoj", "utf-8"));
    }

    #[test]
    fn maps_languages() {
        assert_eq!(lang_of("ENG"), Some("en"));
        assert_eq!(from_iso639_2("cze"), Some("cs"));
        assert_eq!(from_iso639_2("jpn"), None);
        assert_eq!(iso639_2("sk"), "slo");
    }
}
