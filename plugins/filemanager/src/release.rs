//! File name from Kinovna metadata and a template ([`Naming`]), default in release style:
//! `Title.Year.[Edition].[Languages].Resolution.[Service].[Source].[HDR].Audio.Codec-Group.extension`,
//! for episodes `Series.S01E02.Title.Episodes.…`.
//!
//! Title, year, season and episode come from the library (a file outside the library: from its name and folder);
//! resolution, HDR, audio, codec and languages from file analysis. What cannot be determined from the file
//! (source, service, edition, group) is taken from the existing name if it is there.

use std::sync::LazyLock;

use kinovna_extensions::files::{MediaInfo, MediaStream};
use kinovna_extensions::host::ItemInfo;
use kinovna_extensions::types::ItemKind;
use regex::Regex;

use crate::naming::{Naming, Values};

/// What the title is: from the library, or recognized from the file name.
#[derive(Debug, Clone, PartialEq)]
pub struct Title {
    pub title: String,
    pub year: Option<u16>,
    /// Season and episode (otherwise a movie).
    pub episode: Option<(u16, u16)>,
    pub episode_title: Option<String>,
}

impl Title {
    /// Movie or episode from the library (for an episode without the series year, as is usual for releases).
    pub fn from_item(info: &ItemInfo) -> Option<Self> {
        match info.item.kind {
            ItemKind::Movie => Some(Title {
                title: info.item.title.clone(),
                year: info.item.year,
                episode: None,
                episode_title: None,
            }),
            ItemKind::Episode => {
                let (season, episode) = (info.item.season_number?, info.item.episode_number?);
                let series = info.series.as_ref()?;
                Some(Title {
                    title: series.title.clone(),
                    year: series.year,
                    episode: Some((season, episode)),
                    episode_title: (!generic_episode_title(&info.item.title, episode))
                        .then(|| info.item.title.clone()),
                })
            }
            _ => None,
        }
    }

    /// From the file name and its folder (`12 12 12 -e01(2026).mkv` in folder
    /// `12.12.12.S01-E01-02` → `12 12 12`, 2026, S01E01).
    pub fn from_name(file: &str, folder: &str) -> Option<Self> {
        let (stem, _) = split_ext(file);
        let own = parse_name(stem);
        let dir = parse_name(folder);
        let title = Some(own.title.clone())
            .filter(|t| !t.is_empty())
            .or_else(|| Some(dir.title.clone()).filter(|t| !t.is_empty()))?;
        let episode = match (own.season, own.episode) {
            (Some(s), Some(e)) => Some((s, e)),
            // only the episode number in the file, the season in the folder (otherwise the first)
            (None, Some(e)) => Some((dir.season.unwrap_or(1), e)),
            _ => None,
        };
        Some(Title {
            title,
            year: own.year.or(dir.year),
            episode,
            episode_title: None,
        })
    }
}

#[derive(Debug, Default)]
struct Parsed {
    title: String,
    year: Option<u16>,
    season: Option<u16>,
    episode: Option<u16>,
}

static SEASON_EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\bs(\d{1,2})\s*-?\s*e(\d{1,3})\b|\b(\d{1,2})x(\d{2,3})\b").expect("regex")
});
static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:^|[\s\-\[(])(?:e|ep|epizoda|episode|dil|díl)\s?(\d{1,3})\b").expect("regex")
});
static SEASON: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\bs(?:eason|erie|ezona)?\s?(\d{1,2})\b").expect("regex"));
static YEAR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b((?:19|20)\d{2})\b").expect("regex"));
static TECH: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:\d{3,4}p|4k|uhd|bluray|blu-ray|web-?dl|webrip|web|hdtv|dvdrip|bdrip|brrip|remux|x26[45]|h\.?26[45]|hevc|cz|sk|dabing|titulky)\b")
        .expect("regex")
});

/// Title (text before the first marker), year, season and episode from the name.
fn parse_name(raw: &str) -> Parsed {
    let text: String = raw
        .chars()
        .map(|c| if c == '.' || c == '_' { ' ' } else { c })
        .collect();
    let mut out = Parsed::default();
    let mut cut = text.len();
    if let Some(c) = SEASON_EPISODE.captures(&text) {
        let num = |a: usize, b: usize| {
            c.get(a)
                .or_else(|| c.get(b))
                .and_then(|m| m.as_str().parse().ok())
        };
        out.season = num(1, 3);
        out.episode = num(2, 4);
        cut = cut.min(c.get(0).map_or(cut, |m| m.start()));
    } else if let Some(c) = EPISODE.captures(&text) {
        out.episode = c.get(1).and_then(|m| m.as_str().parse().ok());
        cut = cut.min(c.get(0).map_or(cut, |m| m.start()));
    } else if let Some(c) = SEASON.captures(&text) {
        out.season = c.get(1).and_then(|m| m.as_str().parse().ok());
        cut = cut.min(c.get(0).map_or(cut, |m| m.start()));
    }
    // year not at the start (movie „1917 (2019)“), the last of the possible ones
    if let Some(m) = YEAR.find_iter(&text).filter(|m| m.start() > 0).last() {
        out.year = m.as_str().parse().ok();
        cut = cut.min(m.start());
    }
    if let Some(m) = TECH.find(&text).filter(|m| m.start() > 0) {
        cut = cut.min(m.start());
    }
    out.title = text[..cut]
        .trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '(' | '[' | ','))
        .trim()
        .to_owned();
    out
}

/// New file name (with the original extension) by the template.
pub fn release_name(
    naming: &Naming,
    title: &Title,
    media: &MediaInfo,
    current: &str,
) -> Option<String> {
    let (stem, ext) = split_ext(current);
    let old = Tokens::parse(stem);
    let video = media
        .streams
        .iter()
        .find(|s| s.kind == "video" && !is_cover(s));
    let values = Values {
        title: title.title.clone(),
        year: title.year,
        episode: title.episode,
        episode_title: title.episode_title.clone(),
        edition: old.edition.iter().map(|s| (*s).to_owned()).collect(),
        languages: languages(&media.streams),
        audio_langs: audio_languages(&media.streams),
        subs: subtitle_languages(media),
        resolution: video.and_then(resolution).map(str::to_owned),
        service: old.service.map(str::to_owned),
        source: old.source.map(str::to_owned),
        hdr: video.map(hdr).unwrap_or_default(),
        audio: audio(&media.streams),
        codec: old
            .encoder
            .or_else(|| video.and_then(video_codec))
            .map(str::to_owned),
        group: old.group,
    };
    let mut name = naming.render(&values)?;
    if !ext.is_empty() {
        name.push('.');
        name.push_str(&ext.to_lowercase());
    }
    Some(name)
}

/// New file name next to the video (subtitles `Film.cs.forced.srt`): the same start as the
/// video, only the name base is swapped. A different start → `None` (the file is not renamed).
pub fn sidecar_name(old_video: &str, new_video: &str, sidecar: &str) -> Option<String> {
    let old_stem = split_ext(old_video).0;
    let new_stem = split_ext(new_video).0;
    let rest = sidecar.strip_prefix(old_stem)?;
    rest.starts_with('.').then(|| format!("{new_stem}{rest}"))
}

fn split_ext(name: &str) -> (&str, &str) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && ext.len() <= 5 && !ext.contains(' ') => {
            (stem, ext)
        }
        _ => (name, ""),
    }
}

/// „Episode 3“, „Epizoda 3“, „Díl 3“, „3“: a name that says nothing.
fn generic_episode_title(title: &str, number: u16) -> bool {
    let t = title.trim().to_lowercase();
    let n = number.to_string();
    t.is_empty()
        || t == n
        || [
            "episode", "epizoda", "epizóda", "díl", "diel", "folge", "épisode",
        ]
        .iter()
        .any(|w| t == format!("{w} {n}") || t == format!("{w} {number:02}"))
}

/// Cover image embedded as a video stream.
fn is_cover(s: &MediaStream) -> bool {
    matches!(s.codec.as_str(), "mjpeg" | "png" | "bmp" | "gif")
}

fn resolution(s: &MediaStream) -> Option<&'static str> {
    let (w, h) = (s.width.unwrap_or(0), s.height.unwrap_or(0));
    if w == 0 && h == 0 {
        return None;
    }
    // by width and height: a widescreen movie 1920×800 is still 1080p
    Some(if w >= 3200 || h >= 1800 {
        "2160p"
    } else if w >= 1800 || h >= 1000 {
        "1080p"
    } else if w >= 1200 || h >= 700 {
        "720p"
    } else if h >= 560 {
        "576p"
    } else {
        "480p"
    })
}

fn hdr(s: &MediaStream) -> Vec<String> {
    let has = |f: &str| s.hdr.iter().any(|h| h.eq_ignore_ascii_case(f));
    let mut out = Vec::new();
    if has("dv") {
        out.push("DV".to_owned());
    }
    if has("hdr10plus") {
        out.push("HDR10Plus".to_owned());
    } else if has("hdr10") {
        out.push("HDR".to_owned());
    }
    if has("hlg") {
        out.push("HLG".to_owned());
    }
    out
}

fn video_codec(s: &MediaStream) -> Option<&'static str> {
    Some(match s.codec.to_lowercase().as_str() {
        "hevc" | "h265" => "H265",
        "h264" | "avc" | "avc1" => "H264",
        "av1" => "AV1",
        "vp9" => "VP9",
        "vc1" => "VC-1",
        "mpeg2video" => "MPEG2",
        "mpeg4" => "XviD",
        _ => return None,
    })
}

/// Main audio track (default, otherwise the first; without commentary): `DDP5.1`, `TrueHD.7.1.Atmos`.
fn audio(streams: &[MediaStream]) -> Option<String> {
    let audio: Vec<&MediaStream> = streams
        .iter()
        .filter(|s| s.kind == "audio" && !s.commentary)
        .collect();
    let s = audio.iter().find(|s| s.default).or_else(|| audio.first())?;
    let name = s.codec_name.as_deref().unwrap_or("").to_lowercase();
    let atmos = name.contains("atmos");
    let (format, dotted) = match s.codec.to_lowercase().as_str() {
        "truehd" | "mlp" => ("TrueHD", true),
        "eac3" => ("DDP", false),
        "ac3" => ("DD", false),
        "dts" if name.contains("dts:x") || name.contains("dts-x") => ("DTS-X", true),
        "dts" if name.contains("master audio") || name.contains("dts-hd ma") => ("DTS-HD.MA", true),
        "dts" if name.contains("high resolution") || name.contains("dts-hd") => {
            ("DTS-HD.HRA", true)
        }
        "dts" => ("DTS", false),
        "aac" => ("AAC", false),
        "flac" => ("FLAC", false),
        "opus" => ("Opus", false),
        "mp3" => ("MP3", false),
        "mp2" => ("MP2", false),
        "vorbis" => ("Vorbis", false),
        c if c.starts_with("pcm") => ("LPCM", true),
        _ => return None,
    };
    let mut out = format.to_owned();
    if let Some(ch) = s.channels.and_then(channels) {
        if dotted {
            out.push('.');
        }
        out.push_str(ch);
    }
    if atmos {
        out.push_str(".Atmos");
    }
    Some(out)
}

fn channels(n: i16) -> Option<&'static str> {
    Some(match n {
        1 => "1.0",
        2 => "2.0",
        3 => "2.1",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => return None,
    })
}

/// Languages (without repeats) from tracks of the given kind.
fn tags<'a>(codes: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for code in codes.filter_map(lang_tag) {
        if !out.iter().any(|c| c == code) {
            out.push(code.to_owned());
        }
    }
    out
}

/// All audio languages (`CZ`, `EN`).
fn audio_languages(streams: &[MediaStream]) -> Vec<String> {
    tags(
        streams
            .iter()
            .filter(|s| s.kind == "audio" && !s.commentary)
            .filter_map(|s| s.language.as_deref()),
    )
}

/// Audio languages as for releases: only when at least one is not English (`CZ.EN`, `CZ`).
fn languages(streams: &[MediaStream]) -> Vec<String> {
    let all = audio_languages(streams);
    if all.iter().any(|l| l != "EN") {
        all
    } else {
        Vec::new()
    }
}

/// Subtitle languages embedded and next to the video.
fn subtitle_languages(media: &MediaInfo) -> Vec<String> {
    tags(
        media
            .streams
            .iter()
            .filter(|s| s.kind == "subtitle")
            .filter_map(|s| s.language.as_deref())
            .chain(
                media
                    .external
                    .iter()
                    .filter(|t| t.kind == "subtitle")
                    .filter_map(|t| t.language.as_deref()),
            ),
    )
}

fn lang_tag(code: &str) -> Option<&'static str> {
    Some(match code.to_lowercase().as_str() {
        "cs" | "cze" | "ces" => "CZ",
        "sk" | "slo" | "slk" => "SK",
        "en" | "eng" => "EN",
        "de" | "ger" | "deu" => "DE",
        "fr" | "fre" | "fra" => "FR",
        "es" | "spa" => "ES",
        "it" | "ita" => "IT",
        "pl" | "pol" => "PL",
        "hu" | "hun" => "HU",
        "ru" | "rus" => "RU",
        "uk" | "ukr" => "UA",
        "ja" | "jpn" => "JA",
        "ko" | "kor" => "KO",
        "zh" | "chi" | "zho" => "ZH",
        "pt" | "por" => "PT",
        "nl" | "dut" | "nld" => "NL",
        "sv" | "swe" => "SV",
        "da" | "dan" => "DA",
        "no" | "nor" | "nob" => "NO",
        "fi" | "fin" => "FI",
        _ => return None,
    })
}

/// What is taken from the existing name.
#[derive(Debug, Default, PartialEq)]
struct Tokens {
    edition: Vec<&'static str>,
    service: Option<&'static str>,
    source: Option<&'static str>,
    /// `x264`/`x265`: the codec chosen on conversion (cannot be recognized from analysis).
    encoder: Option<&'static str>,
    group: Option<String>,
}

impl Tokens {
    fn parse(stem: &str) -> Self {
        let words: Vec<String> = stem
            .split(['.', ' ', '_', '[', ']', '(', ')', '-'])
            .filter(|w| !w.is_empty())
            .map(str::to_lowercase)
            .collect();
        let has = |w: &str| words.iter().any(|x| x == w);
        let pair = |a: &str, b: &str| words.windows(2).any(|p| p[0] == a && p[1] == b);

        let mut edition = Vec::new();
        for (key, tag) in [
            ("extended", "EXTENDED"),
            ("uncut", "UNCUT"),
            ("unrated", "UNRATED"),
            ("remastered", "REMASTERED"),
            ("imax", "IMAX"),
            ("theatrical", "THEATRICAL"),
            ("criterion", "CRITERION"),
        ] {
            if has(key) {
                edition.push(tag);
            }
        }
        if pair("directors", "cut") || has("dc") {
            edition.push("Directors.Cut");
        }
        if has("proper") {
            edition.push("PROPER");
        }
        if has("repack") {
            edition.push("REPACK");
        }

        let service = [
            ("amzn", "AMZN"),
            ("nf", "NF"),
            ("dsnp", "DSNP"),
            ("atvp", "ATVP"),
            ("hmax", "HMAX"),
            ("hulu", "HULU"),
            ("pcok", "PCOK"),
            ("pmtp", "PMTP"),
            ("skst", "SKST"),
            ("voyo", "VOYO"),
        ]
        .into_iter()
        .find(|(k, _)| has(k))
        .map(|(_, v)| v);

        let remux = has("remux") || has("bdremux");
        let bluray = has("bluray") || pair("blu", "ray") || has("bdremux");
        let source = if remux {
            Some(if bluray || has("uhd") {
                "BluRay.REMUX"
            } else {
                "REMUX"
            })
        } else if bluray {
            Some("BluRay")
        } else if has("bdrip") {
            Some("BDRip")
        } else if has("brrip") {
            Some("BRRip")
        } else if pair("web", "dl") || has("webdl") {
            Some("WEB-DL")
        } else if has("webrip") || pair("web", "rip") {
            Some("WEBRip")
        } else if has("web") {
            Some("WEB")
        } else if has("hdtv") {
            Some("HDTV")
        } else if has("dvdrip") {
            Some("DVDRip")
        } else if has("hdrip") {
            Some("HDRip")
        } else if has("tvrip") {
            Some("TVRip")
        } else if has("dvd") {
            Some("DVD")
        } else {
            None
        };

        let encoder = if has("x265") {
            Some("x265")
        } else if has("x264") {
            Some("x264")
        } else {
            None
        };

        Tokens {
            edition,
            service,
            source,
            encoder,
            group: group(stem),
        }
    }
}

/// Group after the last dash (`…x264-SPARKS`), not part of a marker (`WEB-DL`, `DTS-HD`).
fn group(stem: &str) -> Option<String> {
    let stem = stem.trim_end_matches(|c: char| c == ']' || c == ')' || c.is_whitespace());
    let (before, group) = stem.rsplit_once('-')?;
    let group = group.trim();
    let valid = (2..=20).contains(&group.len())
        && group.chars().all(|c| c.is_ascii_alphanumeric())
        && group.chars().any(|c| c.is_ascii_alphabetic());
    let prev = before
        .rsplit(['.', ' ', '_'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    let lower = group.to_lowercase();
    let tag_part = matches!(prev.as_str(), "web" | "dts" | "blu" | "h" | "x" | "dd")
        || matches!(
            lower.as_str(),
            "dl" | "hd" | "ma" | "rip" | "ray" | "x" | "cut" | "dabing" | "titulky"
        )
        || lower.ends_with('p') && lower[..lower.len() - 1].chars().all(|c| c.is_ascii_digit());
    // a name without release markers („Spider-Man“) has no group
    // a release marker right before the dash (`… REMUX x265-GRP`) or a name with dots
    let tag_before = matches!(
        prev.as_str(),
        "x264"
            | "x265"
            | "h264"
            | "h265"
            | "hevc"
            | "avc"
            | "av1"
            | "xvid"
            | "remux"
            | "bluray"
            | "webrip"
            | "web"
            | "hdtv"
            | "atmos"
            | "aac"
            | "ac3"
            | "dts"
    ) || prev.ends_with('p')
        && prev[..prev.len() - 1].chars().all(|c| c.is_ascii_digit());
    let release_like = before.contains('.') || before.contains('_') || tag_before;
    (valid && !tag_part && release_like).then(|| group.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use kinovna_extensions::types::ItemRef;
    use uuid::Uuid;

    fn item(
        kind: ItemKind,
        title: &str,
        year: Option<u16>,
        s: Option<u16>,
        e: Option<u16>,
    ) -> ItemRef {
        ItemRef {
            id: Uuid::nil(),
            kind,
            title: title.into(),
            year,
            season_number: s,
            episode_number: e,
            external_ids: Vec::new(),
        }
    }

    fn movie(title: &str, year: u16) -> ItemInfo {
        ItemInfo {
            item: item(ItemKind::Movie, title, Some(year), None, None),
            series: None,
            duration_ms: None,
        }
    }

    fn video(w: i32, h: i32, codec: &str, hdr: &[&str]) -> MediaStream {
        MediaStream {
            kind: "video".into(),
            codec: codec.into(),
            width: Some(w),
            height: Some(h),
            hdr: hdr.iter().map(|s| (*s).to_owned()).collect(),
            ..Default::default()
        }
    }

    fn sound(codec: &str, name: Option<&str>, ch: i16, lang: &str, default: bool) -> MediaStream {
        MediaStream {
            kind: "audio".into(),
            codec: codec.into(),
            codec_name: name.map(Into::into),
            channels: Some(ch),
            language: Some(lang.into()),
            default,
            ..Default::default()
        }
    }

    fn media(streams: Vec<MediaStream>) -> MediaInfo {
        MediaInfo {
            streams,
            ..Default::default()
        }
    }

    #[test]
    fn movie_with_tags_from_old_name() {
        let m = media(vec![
            video(3840, 1600, "hevc", &["dv", "hdr10"]),
            sound(
                "truehd",
                Some("Dolby TrueHD with Dolby Atmos"),
                8,
                "eng",
                true,
            ),
            sound("ac3", None, 6, "cze", false),
        ]);
        assert_eq!(
            release_name(
                &Naming::default(),
                &Title::from_item(&movie("Rambo: First Blood Part II", 1985)).unwrap(),
                &m,
                "rambo 2 (1985) UHD BluRay REMUX x265-FraMeSToR.MKV"
            )
            .as_deref(),
            Some(
                "Rambo.First.Blood.Part.II.1985.EN.CZ.2160p.BluRay.REMUX.DV.HDR.TrueHD.7.1.Atmos.x265-FraMeSToR.mkv"
            )
        );
    }

    #[test]
    fn czech_title_without_diacritics_and_web_source() {
        let m = media(vec![
            video(1920, 800, "h264", &[]),
            sound("eac3", None, 6, "cze", true),
        ]);
        assert_eq!(
            release_name(
                &Naming::default(),
                &Title::from_item(&movie("Rambo: Do pekla a zpět", 1988)).unwrap(),
                &m,
                "Rambo.III.1988.1080p.AMZN.WEB-DL.DDP5.1.H.264.mkv"
            )
            .as_deref(),
            Some("Rambo.Do.pekla.a.zpet.1988.CZ.1080p.AMZN.WEB-DL.DDP5.1.H264.mkv")
        );
    }

    #[test]
    fn episode_with_title_and_group() {
        let info = ItemInfo {
            item: item(ItemKind::Episode, "Pilot", None, Some(1), Some(1)),
            series: Some(item(
                ItemKind::Series,
                "Breaking Bad",
                Some(2008),
                None,
                None,
            )),
            duration_ms: None,
        };
        let m = media(vec![
            video(1280, 720, "h264", &[]),
            sound("aac", None, 2, "eng", true),
        ]);
        assert_eq!(
            release_name(
                &Naming::default(),
                &Title::from_item(&info).unwrap(),
                &m,
                "breaking.bad.s01e01.720p.hdtv.x264-CTU.avi"
            )
            .as_deref(),
            Some("Breaking.Bad.S01E01.Pilot.720p.HDTV.AAC2.0.x264-CTU.avi")
        );
        // a generic episode title is omitted
        let info = ItemInfo {
            item: item(ItemKind::Episode, "Epizoda 3", None, Some(2), Some(3)),
            ..info
        };
        assert_eq!(
            release_name(
                &Naming::default(),
                &Title::from_item(&info).unwrap(),
                &m,
                "x.mkv"
            )
            .as_deref(),
            Some("Breaking.Bad.S02E03.720p.AAC2.0.H264.mkv")
        );
    }

    #[test]
    fn title_from_file_and_folder_names() {
        assert_eq!(
            Title::from_name("12 12 12 -e01(2026).mkv", "12.12.12.S01-E01-02"),
            Some(Title {
                title: "12 12 12".into(),
                year: Some(2026),
                episode: Some((1, 1)),
                episode_title: None
            })
        );
        let m = media(vec![
            video(1920, 1080, "hevc", &[]),
            sound("eac3", None, 6, "cze", true),
        ]);
        let t = Title::from_name("12 12 12 -e02(2026).mkv", "12.12.12.S01-E01-02").unwrap();
        assert_eq!(
            release_name(&Naming::default(), &t, &m, "12 12 12 -e02(2026).mkv").as_deref(),
            Some("12.12.12.S01E02.CZ.1080p.DDP5.1.H265.mkv")
        );
        let t = Title::from_name("The.Office.US.s03e05.720p.HDTV.x264-LOL.mkv", "").unwrap();
        assert_eq!(
            (t.title.as_str(), t.episode),
            ("The Office US", Some((3, 5)))
        );
        let t = Title::from_name("1917 (2019) 2160p.mkv", "Filmy").unwrap();
        assert_eq!(
            (t.title.as_str(), t.year, t.episode),
            ("1917", Some(2019), None)
        );
        let t = Title::from_name("Dune.Part.Two.2024.1080p.WEB-DL.mkv", "").unwrap();
        assert_eq!((t.title.as_str(), t.year), ("Dune Part Two", Some(2024)));
    }

    #[test]
    fn group_is_not_a_tag_or_title() {
        assert_eq!(group("Movie.2020.1080p.WEB-DL"), None);
        assert_eq!(group("Movie.2020.DTS-HD"), None);
        assert_eq!(group("Spider-Man"), None);
        assert_eq!(
            group("Movie.2020.1080p.BluRay.x264-SPARKS").as_deref(),
            Some("SPARKS")
        );
        assert_eq!(group("Movie 2020 1080p-720p"), None);
    }

    #[test]
    fn dts_variants() {
        let m = |name| media(vec![sound("dts", Some(name), 6, "eng", true)]);
        assert_eq!(
            audio(&m("DTS-HD Master Audio").streams).as_deref(),
            Some("DTS-HD.MA.5.1")
        );
        assert_eq!(audio(&m("DTS:X").streams).as_deref(), Some("DTS-X.5.1"));
        assert_eq!(audio(&m("DTS").streams).as_deref(), Some("DTS5.1"));
    }

    #[test]
    fn sidecars_follow_the_video() {
        assert_eq!(
            sidecar_name("old.name.mkv", "New.Name.mkv", "old.name.cs.forced.srt").as_deref(),
            Some("New.Name.cs.forced.srt")
        );
        assert_eq!(sidecar_name("old.mkv", "New.mkv", "other.srt"), None);
        assert_eq!(sidecar_name("old.mkv", "New.mkv", "older.srt"), None);
    }
}
