//! File tracks (`mkvmerge -J`) and building edits: headers via `mkvpropedit` (without rewriting
//! the file), adding, removing and reordering tracks via `mkvmerge` into a new file.

use std::ffi::OsString;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::tools::Tool;

/// File track for the UI.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Track {
    /// ID stopy v `mkvmerge` (`TID`).
    pub id: u32,
    /// `video`, `audio`, `subtitles`, `buttons`
    pub kind: String,
    pub codec: String,
    pub codec_id: Option<String>,
    /// ISO 639-2 (`cze`, `eng`, `und`).
    pub language: String,
    pub name: String,
    pub default: bool,
    pub forced: bool,
    pub uid: Option<u64>,
    /// `1920x1080`, `5.1`…
    pub details: Option<String>,
}

/// File analysis.
#[derive(Debug, Clone, Serialize)]
pub struct Identity {
    pub container: String,
    /// Matroska: jde upravovat.
    pub matroska: bool,
    pub tracks: Vec<Track>,
    pub attachments: usize,
    pub chapters: bool,
}

fn s(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(Value::as_str).map(str::to_owned)
}

fn b(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

/// Output of `mkvmerge -J` → tracks.
pub fn parse_identity(json: &Value) -> Result<Identity, String> {
    let container = json.get("container").ok_or("not a media file")?;
    if !b(container, "recognized") {
        return Err("the file format is not recognized".into());
    }
    let kind = s(container, "type").unwrap_or_default();
    let tracks = json
        .get("tracks")
        .and_then(Value::as_array)
        .map(|tracks| {
            tracks
                .iter()
                .filter_map(|t| {
                    let p = t.get("properties").cloned().unwrap_or(Value::Null);
                    let kind = s(t, "type")?;
                    let details = match kind.as_str() {
                        "video" => s(&p, "pixel_dimensions"),
                        "audio" => p
                            .get("audio_channels")
                            .and_then(Value::as_u64)
                            .map(channels),
                        _ => None,
                    };
                    Some(Track {
                        id: u32::try_from(t.get("id")?.as_u64()?).ok()?,
                        kind,
                        codec: s(t, "codec").unwrap_or_default(),
                        codec_id: s(&p, "codec_id"),
                        language: s(&p, "language").unwrap_or_else(|| "und".into()),
                        name: s(&p, "track_name").unwrap_or_default(),
                        default: b(&p, "default_track"),
                        forced: b(&p, "forced_track"),
                        uid: p.get("uid").and_then(Value::as_u64),
                        details,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Identity {
        matroska: kind.eq_ignore_ascii_case("Matroska") || kind.eq_ignore_ascii_case("WebM"),
        container: kind,
        tracks,
        attachments: json
            .get("attachments")
            .and_then(Value::as_array)
            .map_or(0, Vec::len),
        chapters: json
            .get("chapters")
            .and_then(Value::as_array)
            .is_some_and(|c| !c.is_empty()),
    })
}

fn channels(n: u64) -> String {
    match n {
        1 => "1.0".into(),
        2 => "2.0".into(),
        6 => "5.1".into(),
        7 => "6.1".into(),
        8 => "7.1".into(),
        n => format!("{n} ch"),
    }
}

/// File analysis with `mkvmerge -J`.
pub async fn identify(mkvmerge: &Tool, file: &Path) -> Result<Identity, String> {
    let out = mkvmerge
        .command()
        .arg("-J")
        .arg(file)
        .output()
        .await
        .map_err(|e| format!("cannot start mkvmerge: {e}"))?;
    let json: Value = serde_json::from_slice(&out.stdout)
        .map_err(|_| String::from_utf8_lossy(&out.stderr).trim().to_owned())?;
    if let Some(errors) = json.get("errors").and_then(Value::as_array)
        && let Some(first) = errors.first().and_then(Value::as_str)
    {
        return Err(first.to_owned());
    }
    parse_identity(&json)
}

/// Requested state of a file track.
#[derive(Debug, Clone, Deserialize)]
pub struct TrackEdit {
    pub id: u32,
    #[serde(default = "yes")]
    pub keep: bool,
    pub name: String,
    pub language: String,
    pub default: bool,
    pub forced: bool,
}

fn yes() -> bool {
    true
}

/// Track added from a file next to the video (subtitles, audio).
#[derive(Debug, Clone, Deserialize)]
pub struct AddTrack {
    /// Path in the storage.
    pub path: String,
    pub name: String,
    pub language: String,
    pub default: bool,
    pub forced: bool,
}

/// Position in the order: a file track, or an added track (index in `add`).
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Slot {
    Track(u32),
    Add(usize),
}

/// How to perform the edit.
#[derive(Debug, PartialEq)]
pub enum Plan {
    Nothing,
    /// Headers only (`mkvpropedit`, instantly).
    Header(Vec<OsString>),
    /// New file (`mkvmerge`): arguments without `-o` and the output.
    Remux(Vec<OsString>),
}

/// ISO 639-2 → BCP 47 (for `language-ietf`), common languages.
const LANGUAGES: &[(&str, &str)] = &[
    ("cze", "cs"),
    ("slo", "sk"),
    ("eng", "en"),
    ("ger", "de"),
    ("fre", "fr"),
    ("spa", "es"),
    ("ita", "it"),
    ("pol", "pl"),
    ("hun", "hu"),
    ("rus", "ru"),
    ("ukr", "uk"),
    ("jpn", "ja"),
    ("kor", "ko"),
    ("chi", "zh"),
    ("por", "pt"),
    ("dut", "nl"),
    ("swe", "sv"),
    ("dan", "da"),
    ("nor", "no"),
    ("fin", "fi"),
    ("tur", "tr"),
    ("gre", "el"),
    ("hrv", "hr"),
    ("srp", "sr"),
    ("slv", "sl"),
    ("rum", "ro"),
    ("bul", "bg"),
    ("heb", "he"),
    ("ara", "ar"),
    ("hin", "hi"),
    ("tha", "th"),
    ("vie", "vi"),
    ("ind", "id"),
    ("may", "ms"),
    ("tgl", "tl"),
    ("per", "fa"),
    ("ben", "bn"),
    ("tam", "ta"),
    ("tel", "te"),
    ("cat", "ca"),
    ("ice", "is"),
    ("est", "et"),
    ("lav", "lv"),
    ("lit", "lt"),
    ("und", "und"),
];

/// Language code from the UI: ISO 639-2 (3 letters, also terminological `ces`/`slk`/`deu`...).
pub fn normalize_language(code: &str) -> Result<String, String> {
    let c = code.trim().to_lowercase();
    let c = match c.as_str() {
        "ces" => "cze",
        "slk" => "slo",
        "deu" => "ger",
        "fra" => "fre",
        "zho" => "chi",
        "nld" => "dut",
        "ron" => "rum",
        "ell" => "gre",
        "" => "und",
        other => other,
    };
    if c.len() == 3 && c.chars().all(|ch| ch.is_ascii_lowercase()) {
        Ok(c.to_owned())
    } else {
        Err(format!("invalid language code: {code}"))
    }
}

/// Language code in any common form (`cs`, `cz`, `ces`, `cze`, `cs-CZ`) → ISO 639-2/B;
/// an unknown two-letter code and an empty string → `None`.
pub fn iso639_2(code: &str) -> Option<String> {
    let base = code.trim().split(['-', '_']).next()?.to_lowercase();
    match base.len() {
        2 if base == "cz" => Some("cze".into()),
        2 => LANGUAGES
            .iter()
            .find(|(_, i)| *i == base)
            .map(|(c, _)| (*c).to_owned()),
        3 => normalize_language(&base).ok(),
        _ => None,
    }
}

pub fn ietf(code: &str) -> Option<&'static str> {
    LANGUAGES.iter().find(|(c, _)| *c == code).map(|(_, i)| *i)
}

fn flag(on: bool) -> &'static str {
    if on { "1" } else { "0" }
}

fn os(s: impl Into<String>) -> OsString {
    OsString::from(s.into())
}

/// Edit per the request: headers, or a new file (removal, addition, order).
pub fn plan(
    current: &Identity,
    edits: &[TrackEdit],
    adds: &[(AddTrack, std::path::PathBuf)],
    order: &[Slot],
    input: &Path,
) -> Result<Plan, String> {
    if !current.matroska {
        return Err("only Matroska (MKV) files can be edited".into());
    }
    let mut wanted = Vec::with_capacity(current.tracks.len());
    for t in &current.tracks {
        let e = edits
            .iter()
            .find(|e| e.id == t.id)
            .ok_or_else(|| format!("track {} is missing in the request", t.id))?;
        wanted.push((t, e, normalize_language(&e.language)?));
    }
    if wanted.iter().all(|(_, e, _)| !e.keep) && adds.is_empty() {
        return Err("at least one track has to stay".into());
    }

    let kept: Vec<u32> = wanted
        .iter()
        .filter(|(_, e, _)| e.keep)
        .map(|(t, _, _)| t.id)
        .collect();
    let original: Vec<u32> = current.tracks.iter().map(|t| t.id).collect();
    // order only from valid positions; what is missing from it goes to the end
    let mut slots: Vec<Slot> = order
        .iter()
        .copied()
        .filter(|s| match s {
            Slot::Track(id) => kept.contains(id),
            Slot::Add(i) => *i < adds.len(),
        })
        .collect();
    for id in &kept {
        if !slots.contains(&Slot::Track(*id)) {
            slots.push(Slot::Track(*id));
        }
    }
    for i in 0..adds.len() {
        if !slots.contains(&Slot::Add(i)) {
            slots.push(Slot::Add(i));
        }
    }
    let track_order: Vec<u32> = slots
        .iter()
        .filter_map(|s| match s {
            Slot::Track(id) => Some(*id),
            Slot::Add(_) => None,
        })
        .collect();
    let removed = kept.len() != original.len();
    let reordered = !adds.is_empty() || track_order != original;

    if !removed && !reordered {
        let mut args: Vec<OsString> = vec![input.into()];
        for (t, e, lang) in &wanted {
            let mut sets: Vec<OsString> = Vec::new();
            if e.name.trim() != t.name {
                if e.name.trim().is_empty() {
                    sets.extend([os("--delete"), os("name")]);
                } else {
                    sets.extend([os("--set"), os(format!("name={}", e.name.trim()))]);
                }
            }
            if *lang != t.language {
                sets.extend([os("--set"), os(format!("language={lang}"))]);
                match ietf(lang) {
                    Some(i) => sets.extend([os("--set"), os(format!("language-ietf={i}"))]),
                    None => sets.extend([os("--delete"), os("language-ietf")]),
                }
            }
            if e.default != t.default {
                sets.extend([os("--set"), os(format!("flag-default={}", flag(e.default)))]);
            }
            if e.forced != t.forced {
                sets.extend([os("--set"), os(format!("flag-forced={}", flag(e.forced)))]);
            }
            if sets.is_empty() {
                continue;
            }
            // the UID is unambiguous; without it the track's ordinal number (from 1)
            let selector = match t.uid {
                Some(uid) => format!("track:={uid}"),
                None => format!("track:{}", t.id + 1),
            };
            args.extend([os("--edit"), os(selector)]);
            args.extend(sets);
        }
        return Ok(if args.len() == 1 {
            Plan::Nothing
        } else {
            Plan::Header(args)
        });
    }

    // new file: selected tracks by kind, properties, then added files and the order
    let mut args: Vec<OsString> = Vec::new();
    for (kind, keep_opt, none_opt) in [
        ("video", "--video-tracks", "--no-video"),
        ("audio", "--audio-tracks", "--no-audio"),
        ("subtitles", "--subtitle-tracks", "--no-subtitles"),
        ("buttons", "--button-tracks", "--no-buttons"),
    ] {
        let of_kind: Vec<&(&Track, &TrackEdit, String)> =
            wanted.iter().filter(|(t, _, _)| t.kind == kind).collect();
        if of_kind.iter().all(|(_, e, _)| e.keep) {
            continue;
        }
        let ids: Vec<String> = of_kind
            .iter()
            .filter(|(_, e, _)| e.keep)
            .map(|(t, _, _)| t.id.to_string())
            .collect();
        if ids.is_empty() {
            args.push(os(none_opt));
        } else {
            args.extend([os(keep_opt), os(ids.join(","))]);
        }
    }
    for (t, e, lang) in wanted.iter().filter(|(_, e, _)| e.keep) {
        push_props(&mut args, t.id, e.name.trim(), lang, e.default, e.forced);
    }
    args.push(input.into());
    for (add, file) in adds {
        let lang = normalize_language(&add.language)?;
        push_props(
            &mut args,
            0,
            add.name.trim(),
            &lang,
            add.default,
            add.forced,
        );
        args.push(file.into());
    }
    let order: Vec<String> = slots
        .iter()
        .map(|s| match s {
            Slot::Track(id) => format!("0:{id}"),
            Slot::Add(i) => format!("{}:0", i + 1),
        })
        .collect();
    args.extend([os("--track-order"), os(order.join(","))]);
    Ok(Plan::Remux(args))
}

fn push_props(
    args: &mut Vec<OsString>,
    id: u32,
    name: &str,
    lang: &str,
    default: bool,
    forced: bool,
) {
    args.extend([
        os("--track-name"),
        os(format!("{id}:{name}")),
        os("--language"),
        os(format!("{id}:{}", ietf(lang).unwrap_or(lang))),
        os("--default-track-flag"),
        os(format!("{id}:{}", flag(default))),
        os("--forced-display-flag"),
        os(format!("{id}:{}", flag(forced))),
    ]);
}

/// File extension for an extracted track by codec.
pub fn extension(codec_id: Option<&str>) -> Option<&'static str> {
    Some(match codec_id? {
        "S_TEXT/UTF8" | "S_TEXT/ASCII" => "srt",
        "S_TEXT/ASS" => "ass",
        "S_TEXT/SSA" => "ssa",
        "S_TEXT/WEBVTT" => "vtt",
        "S_HDMV/PGS" => "sup",
        "S_VOBSUB" => "sub",
        "A_AC3" => "ac3",
        "A_EAC3" => "eac3",
        "A_DTS" => "dts",
        "A_TRUEHD" => "thd",
        "A_FLAC" => "flac",
        "A_OPUS" => "opus",
        "A_VORBIS" => "ogg",
        "A_MPEG/L3" => "mp3",
        c if c.starts_with("A_AAC") => "aac",
        _ => return None,
    })
}

/// File next to the video that can be added as a track.
pub fn addable(name: &str) -> Option<&'static str> {
    let ext = name.rsplit_once('.')?.1.to_lowercase();
    Some(match ext.as_str() {
        "srt" | "ass" | "ssa" | "vtt" | "sup" | "sub" | "idx" => "subtitles",
        "ac3" | "eac3" | "ec3" | "dts" | "thd" | "flac" | "aac" | "m4a" | "mka" | "opus"
        | "ogg" | "mp3" | "wav" => "audio",
        _ => return None,
    })
}

/// Language and flags guessed from the file name (`Film.cs.forced.srt` → `cze`, forced).
pub fn guess(name: &str) -> (String, bool) {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    let forced = words.contains(&"forced");
    let language = words
        .iter()
        .rev()
        .find_map(|w| match *w {
            "cs" | "cz" | "cze" | "ces" | "czech" | "cesky" => Some("cze"),
            "sk" | "slo" | "slk" | "slovak" => Some("slo"),
            "en" | "eng" | "english" => Some("eng"),
            "de" | "ger" | "deu" | "german" => Some("ger"),
            "fr" | "fre" | "fra" | "french" => Some("fre"),
            "es" | "spa" | "spanish" => Some("spa"),
            "it" | "ita" | "italian" => Some("ita"),
            "pl" | "pol" | "polish" => Some("pol"),
            "hu" | "hun" | "hungarian" => Some("hun"),
            "ru" | "rus" | "russian" => Some("rus"),
            _ => None,
        })
        .unwrap_or("und");
    (language.to_owned(), forced)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn identity() -> Identity {
        parse_identity(&json!({
            "container": { "recognized": true, "supported": true, "type": "Matroska" },
            "tracks": [
                { "id": 0, "type": "video", "codec": "AVC/H.264",
                  "properties": { "uid": 11, "language": "und", "default_track": true, "pixel_dimensions": "1920x960" } },
                { "id": 1, "type": "audio", "codec": "E-AC-3",
                  "properties": { "uid": 22, "language": "eng", "default_track": true, "audio_channels": 6, "codec_id": "A_EAC3" } },
                { "id": 2, "type": "subtitles", "codec": "SubRip/SRT",
                  "properties": { "uid": 33, "language": "cze", "track_name": "Czech", "codec_id": "S_TEXT/UTF8" } }
            ],
            "attachments": [],
            "chapters": []
        }))
        .unwrap()
    }

    fn keep(t: &Track) -> TrackEdit {
        TrackEdit {
            id: t.id,
            keep: true,
            name: t.name.clone(),
            language: t.language.clone(),
            default: t.default,
            forced: t.forced,
        }
    }

    fn strings(args: &[OsString]) -> Vec<String> {
        args.iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn parses_tracks() {
        let id = identity();
        assert!(id.matroska);
        assert_eq!(id.tracks.len(), 3);
        assert_eq!(id.tracks[1].details.as_deref(), Some("5.1"));
        assert_eq!(id.tracks[2].name, "Czech");
    }

    #[test]
    fn header_only_edit_uses_mkvpropedit() {
        let id = identity();
        let mut edits: Vec<TrackEdit> = id.tracks.iter().map(keep).collect();
        edits[2].name = "Čeština".into();
        edits[2].forced = true;
        edits[1].language = "ces".into(); // terminological code → cze
        let plan = plan(&id, &edits, &[], &[], Path::new("f.mkv")).unwrap();
        let Plan::Header(args) = plan else {
            panic!("{plan:?}")
        };
        assert_eq!(
            strings(&args),
            [
                "f.mkv",
                "--edit",
                "track:=22",
                "--set",
                "language=cze",
                "--set",
                "language-ietf=cs",
                "--edit",
                "track:=33",
                "--set",
                "name=Čeština",
                "--set",
                "flag-forced=1"
            ]
        );
        let unchanged: Vec<TrackEdit> = id.tracks.iter().map(keep).collect();
        let none = plan_of(&id, &unchanged);
        assert_eq!(none, Plan::Nothing);
    }

    fn plan_of(id: &Identity, edits: &[TrackEdit]) -> Plan {
        plan(id, edits, &[], &[], Path::new("f.mkv")).unwrap()
    }

    #[test]
    fn removing_and_adding_remuxes() {
        let id = identity();
        let mut edits: Vec<TrackEdit> = id.tracks.iter().map(keep).collect();
        edits[2].keep = false;
        let add = AddTrack {
            path: "a/f.sk.srt".into(),
            name: "Slovak".into(),
            language: "slo".into(),
            default: false,
            forced: false,
        };
        let plan = plan(
            &id,
            &edits,
            &[(add, "/m/a/f.sk.srt".into())],
            &[Slot::Track(0), Slot::Add(0), Slot::Track(1)],
            Path::new("/m/a/f.mkv"),
        )
        .unwrap();
        let Plan::Remux(args) = plan else {
            panic!("{plan:?}")
        };
        let a = strings(&args);
        // the only subtitles gone → without subtitles from the file
        assert_eq!(&a[..2], ["--no-subtitles", "--track-name"]);
        assert!(a.contains(&"/m/a/f.mkv".to_owned()));
        assert!(a.contains(&"0:sk".to_owned()));
        assert_eq!(a.last().unwrap(), "0:0,1:0,0:1");
    }

    #[test]
    fn keeps_at_least_one_track() {
        let id = identity();
        let edits: Vec<TrackEdit> = id
            .tracks
            .iter()
            .map(|t| TrackEdit {
                keep: false,
                ..keep(t)
            })
            .collect();
        assert!(plan(&id, &edits, &[], &[], Path::new("f.mkv")).is_err());
    }

    #[test]
    fn guesses_language_and_kind() {
        assert_eq!(guess("Film.2020.cs.forced.srt"), ("cze".into(), true));
        assert_eq!(guess("Film.2020.srt"), ("und".into(), false));
        assert_eq!(addable("x.SRT"), Some("subtitles"));
        assert_eq!(addable("x.mka"), Some("audio"));
        assert_eq!(addable("x.mkv"), None);
        assert_eq!(extension(Some("A_AAC/MPEG4/LC")), Some("aac"));
    }
}
