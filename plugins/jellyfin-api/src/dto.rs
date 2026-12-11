//! Kinovna JSON (`ItemSummaryDto`, `ItemDto`, `VersionDto`) → Jellyfin DTOs (`BaseItemDto`,
//! `MediaSourceInfo`, `UserItemDataDto`). Only the fields Jellyfin apps actually read.

use serde_json::{Map, Value, json};
use uuid::Uuid;

use crate::ids::{self, jf};

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn i(v: &Value, key: &str) -> Option<i64> {
    v.get(key).and_then(Value::as_i64)
}

fn b(v: &Value, key: &str) -> bool {
    v.get(key).and_then(Value::as_bool).unwrap_or(false)
}

fn uuid(v: &Value, key: &str) -> Option<Uuid> {
    s(v, key).and_then(ids::parse)
}

/// Image tag: stable short hash of the image address without the signature (changes with the
/// image, so clients refresh their cache).
pub fn image_tag(url: &str) -> String {
    let path = url.split('?').next().unwrap_or(url);
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("{hash:016x}")
}

/// Jellyfin type of a Kinovna kind.
pub fn item_type(kind: &str) -> &'static str {
    match kind {
        "movie" => "Movie",
        "series" => "Series",
        "season" => "Season",
        "episode" => "Episode",
        _ => "Folder",
    }
}

/// Kinovna image for a Jellyfin image type (`Primary`, `Backdrop`, `Thumb`, `Logo`).
pub fn image_for<'a>(kind: &str, images: &'a Value, image_type: &str) -> Option<&'a str> {
    let still = s(images, "still");
    let poster = s(images, "poster");
    let backdrop = s(images, "backdrop");
    match image_type.to_lowercase().as_str() {
        "primary" if kind == "episode" => still.or(poster),
        "primary" => poster.or(still),
        "backdrop" | "art" => backdrop,
        "thumb" => still.or(backdrop),
        "logo" => s(images, "logo"),
        "banner" => backdrop,
        _ => None,
    }
}

/// `UserItemDataDto` from Kinovna `UserDataDto`.
pub fn user_data(item_id: Uuid, data: Option<&Value>) -> Value {
    let empty = Value::Null;
    let d = data.unwrap_or(&empty);
    let mut out = json!({
        "PlaybackPositionTicks": ids::ticks(i(d, "position_ms").unwrap_or(0)),
        "PlayCount": i(d, "watch_count").unwrap_or(0),
        "IsFavorite": b(d, "favorite"),
        "Played": b(d, "watched"),
        "Key": jf(item_id),
        "ItemId": jf(item_id),
    });
    if let Some(at) = s(d, "last_played_at") {
        out["LastPlayedDate"] = json!(at);
    }
    if let Some(p) = d.get("progress").and_then(Value::as_f64) {
        out["PlayedPercentage"] = json!(p * 100.0);
    }
    if let Some(n) = i(d, "unwatched_count") {
        out["UnplayedItemCount"] = json!(n);
    }
    out
}

/// Duration in milliseconds: the user's data, the detail runtime or the first version.
fn duration_ms(v: &Value) -> Option<i64> {
    v.get("user_data")
        .and_then(|d| i(d, "duration_ms"))
        .or_else(|| {
            v.get("versions")
                .and_then(Value::as_array)
                .and_then(|vs| vs.iter().find_map(|v| i(v, "duration_ms")))
        })
        .or_else(|| i(v, "runtime_minutes").map(|m| m * 60_000))
}

/// Where the item sits: parent (season of an episode) known from the query.
#[derive(Debug, Default, Clone, Copy)]
pub struct Parent {
    pub id: Option<Uuid>,
}

/// `BaseItemDto` of a Kinovna item (summary or detail).
pub fn item(v: &Value, server_id: &str, parent: Parent) -> Value {
    let id = uuid(v, "id").unwrap_or_default();
    let kind = s(v, "kind").unwrap_or("movie");
    let folder = matches!(kind, "series" | "season");
    let mut out = Map::new();
    let title =
        s(v, "title")
            .map(str::to_owned)
            .unwrap_or_else(|| match (kind, i(v, "season_number")) {
                ("season", Some(n)) => format!("Season {n}"),
                _ => String::new(),
            });
    out.insert("Name".into(), json!(title));
    out.insert("SortName".into(), json!(title.to_lowercase()));
    out.insert("Id".into(), json!(jf(id)));
    out.insert("ServerId".into(), json!(server_id));
    out.insert("Type".into(), json!(item_type(kind)));
    out.insert("IsFolder".into(), json!(folder));
    out.insert(
        "MediaType".into(),
        json!(if folder { "Unknown" } else { "Video" }),
    );
    let available = v.get("available").and_then(Value::as_bool).unwrap_or(true);
    out.insert(
        "LocationType".into(),
        json!(if available { "FileSystem" } else { "Virtual" }),
    );
    out.insert("PlayAccess".into(), json!("Full"));
    out.insert("CanDownload".into(), json!(!folder));
    out.insert("CanDelete".into(), json!(false));
    if !folder {
        out.insert("VideoType".into(), json!("VideoFile"));
    }
    if let Some(t) = s(v, "original_title") {
        out.insert("OriginalTitle".into(), json!(t));
    }
    if let Some(t) = s(v, "overview") {
        out.insert("Overview".into(), json!(t));
    }
    if let Some(y) = i(v, "year") {
        out.insert("ProductionYear".into(), json!(y));
        out.insert(
            "PremiereDate".into(),
            json!(format!("{y:04}-01-01T00:00:00.0000000Z")),
        );
    }
    if let Some(r) = v.get("rating").and_then(Value::as_f64) {
        out.insert("CommunityRating".into(), json!((r * 10.0).round() / 10.0));
    }
    if let Some(age) = i(v, "age_rating") {
        out.insert("OfficialRating".into(), json!(age.to_string()));
    }
    if let Some(ms) = duration_ms(v) {
        out.insert("RunTimeTicks".into(), json!(ids::ticks(ms)));
    }
    match kind {
        "episode" => {
            if let Some(n) = i(v, "episode_number") {
                out.insert("IndexNumber".into(), json!(n));
            }
            if let Some(n) = i(v, "episode_number_end") {
                out.insert("IndexNumberEnd".into(), json!(n));
            }
            if let Some(n) = i(v, "season_number") {
                out.insert("ParentIndexNumber".into(), json!(n));
            }
        }
        "season" => {
            if let Some(n) = i(v, "season_number") {
                out.insert("IndexNumber".into(), json!(n));
            }
        }
        _ => {}
    }
    let series_id = uuid(v, "series_id");
    if let Some(sid) = series_id {
        out.insert("SeriesId".into(), json!(jf(sid)));
        out.insert("ParentBackdropItemId".into(), json!(jf(sid)));
    }
    if let Some(name) = s(v, "series_title") {
        out.insert("SeriesName".into(), json!(name));
    }
    let parent_id = uuid(v, "parent_id").or(parent.id).or(match kind {
        "season" => series_id,
        _ => None,
    });
    if let Some(p) = parent_id {
        out.insert("ParentId".into(), json!(jf(p)));
        if kind == "episode" {
            out.insert("SeasonId".into(), json!(jf(p)));
        }
    }
    // images
    let images = v.get("images").cloned().unwrap_or(Value::Null);
    let mut tags = Map::new();
    for t in ["Primary", "Thumb", "Logo"] {
        if let Some(url) = image_for(kind, &images, t) {
            tags.insert(t.into(), json!(image_tag(url)));
        }
    }
    let backdrops: Vec<String> = image_for(kind, &images, "Backdrop")
        .map(image_tag)
        .into_iter()
        .collect();
    out.insert(
        "PrimaryImageAspectRatio".into(),
        json!(if kind == "episode" { 1.777_8 } else { 0.666_7 }),
    );
    out.insert("ImageTags".into(), Value::Object(tags));
    out.insert("BackdropImageTags".into(), json!(backdrops));
    // detail only
    if let Some(genres) = v.get("genres").and_then(Value::as_array) {
        out.insert("Genres".into(), json!(genres));
        let items: Vec<Value> = genres
            .iter()
            .filter_map(Value::as_str)
            .map(|g| json!({ "Name": g, "Id": jf(name_id(g)) }))
            .collect();
        out.insert("GenreItems".into(), json!(items));
    }
    if let Some(ext) = v.get("external_ids").and_then(Value::as_array) {
        let mut providers = Map::new();
        for e in ext {
            let (Some(p), Some(pid)) = (s(e, "provider"), s(e, "id")) else {
                continue;
            };
            let key = match p {
                "tmdb" => "Tmdb",
                "imdb" => "Imdb",
                "tvdb" => "Tvdb",
                _ => continue,
            };
            providers.insert(key.into(), json!(pid));
        }
        out.insert("ProviderIds".into(), Value::Object(providers));
    }
    if v.get("cast").is_some() || v.get("crew").is_some() {
        out.insert("People".into(), json!(people(v)));
    }
    if let Some(added) = v
        .get("versions")
        .and_then(Value::as_array)
        .and_then(|vs| vs.iter().find_map(|v| s(v, "added_at")))
    {
        out.insert("DateCreated".into(), json!(added));
    }
    out.insert("UserData".into(), user_data(id, v.get("user_data")));
    Value::Object(out)
}

/// Stable ID of a name (genre, person without an ID).
pub fn name_id(name: &str) -> Uuid {
    let tag = image_tag(&name.to_lowercase());
    let n = u64::from_str_radix(&tag, 16).unwrap_or(0);
    Uuid::from_u64_pair(0x4b49_4e4f_564e_4147, n)
}

fn people(v: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for c in v
        .get("cast")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(30)
    {
        let Some(name) = s(c, "name") else { continue };
        out.push(json!({
            "Name": name,
            "Id": uuid(c, "person_id").map(jf).unwrap_or_else(|| jf(name_id(name))),
            "Role": s(c, "character").unwrap_or(""),
            "Type": "Actor",
        }));
    }
    for c in v
        .get("crew")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let (Some(name), Some(job)) = (s(c, "name"), s(c, "job")) else {
            continue;
        };
        let kind = match job {
            "Director" => "Director",
            "Screenplay" | "Writer" | "Story" | "Novel" => "Writer",
            "Producer" | "Executive Producer" => "Producer",
            "Original Music Composer" => "Composer",
            _ => continue,
        };
        out.push(json!({
            "Name": name,
            "Id": uuid(c, "person_id").map(jf).unwrap_or_else(|| jf(name_id(name))),
            "Role": job,
            "Type": kind,
        }));
    }
    out
}

/// Library view (`CollectionFolder`).
pub fn view(id: Uuid, name: &str, collection: &str, server_id: &str) -> Value {
    json!({
        "Name": name,
        "SortName": name.to_lowercase(),
        "ServerId": server_id,
        "Id": jf(id),
        "Type": "CollectionFolder",
        "CollectionType": collection,
        "IsFolder": true,
        "MediaType": "Unknown",
        "LocationType": "FileSystem",
        "PlayAccess": "Full",
        "ImageTags": {},
        "BackdropImageTags": [],
        "PrimaryImageAspectRatio": 1.777_8,
        "CanDelete": false,
        "CanDownload": false,
        "UserData": user_data(id, None),
    })
}

/// Video range per Jellyfin (`VideoRange`, `VideoRangeType`).
fn video_range(st: &Value) -> (&'static str, &'static str) {
    let formats: Vec<String> = st
        .get("hdr_formats")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_lowercase)
        .collect();
    let has = |f: &str| formats.iter().any(|x| x.contains(f));
    if i(st, "dv_profile").is_some() || has("dv") || has("dolby") {
        ("HDR", "DOVI")
    } else if has("hdr10plus") || has("hdr10+") {
        ("HDR", "HDR10Plus")
    } else if has("hlg") {
        ("HDR", "HLG")
    } else if has("hdr") {
        ("HDR", "HDR10")
    } else {
        ("SDR", "SDR")
    }
}

const TEXT_SUBTITLES: &[&str] = &[
    "subrip", "srt", "ass", "ssa", "webvtt", "vtt", "mov_text", "text",
];

fn media_stream(st: &Value) -> Option<Value> {
    let kind = match s(st, "kind")? {
        "video" => "Video",
        "audio" => "Audio",
        "subtitle" => "Subtitle",
        _ => return None,
    };
    let codec = s(st, "codec").unwrap_or("").to_lowercase();
    let language = s(st, "language");
    let title = s(st, "title");
    let forced = b(st, "is_forced");
    let default = b(st, "is_default");
    let mut out = json!({
        "Type": kind,
        "Index": i(st, "index").unwrap_or(0),
        "Codec": codec,
        "IsDefault": default,
        "IsForced": forced,
        "IsExternal": false,
        "IsInterlaced": false,
        "IsHearingImpaired": b(st, "is_sdh"),
        "Level": 0,
    });
    if let Some(l) = language {
        out["Language"] = json!(l);
    }
    if let Some(t) = title {
        out["Title"] = json!(t);
    }
    if let Some(br) = i(st, "bitrate") {
        out["BitRate"] = json!(br);
    }
    if let Some(p) = s(st, "profile") {
        out["Profile"] = json!(p);
    }
    let lang = language
        .map(str::to_uppercase)
        .unwrap_or_else(|| "Und".into());
    let display = match kind {
        "Video" => {
            let (range, range_type) = video_range(st);
            out["VideoRange"] = json!(range);
            out["VideoRangeType"] = json!(range_type);
            if let Some(w) = i(st, "width") {
                out["Width"] = json!(w);
            }
            if let Some(h) = i(st, "height") {
                out["Height"] = json!(h);
            }
            if let Some(d) = i(st, "bit_depth") {
                out["BitDepth"] = json!(d);
            }
            if let Some(f) = st.get("frame_rate").and_then(Value::as_f64) {
                out["RealFrameRate"] = json!(f);
                out["AverageFrameRate"] = json!(f);
            }
            let height = i(st, "height")
                .map(|h| format!("{h}p "))
                .unwrap_or_default();
            let range = if range_type == "SDR" { "" } else { range_type };
            format!("{height}{} {range}", codec.to_uppercase())
                .trim()
                .to_owned()
        }
        "Audio" => {
            if let Some(c) = i(st, "channels") {
                out["Channels"] = json!(c);
            }
            if let Some(l) = s(st, "channel_layout") {
                out["ChannelLayout"] = json!(l);
            }
            let name = s(st, "codec_commercial")
                .map(str::to_owned)
                .unwrap_or_else(|| codec.to_uppercase());
            let layout = s(st, "channel_layout").unwrap_or("");
            format!("{lang} – {name} {layout}").trim().to_owned()
        }
        _ => {
            let text = st
                .get("is_text")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| TEXT_SUBTITLES.contains(&codec.as_str()));
            out["IsTextSubtitleStream"] = json!(text);
            out["SupportsExternalStream"] = json!(false);
            out["DeliveryMethod"] = json!("Embed");
            let forced = if forced { " (Forced)" } else { "" };
            format!("{lang} – {}{forced}", codec.to_uppercase())
        }
    };
    let display = match title {
        Some(t) if kind != "Video" => format!("{display} – {t}"),
        _ => display,
    };
    out["DisplayTitle"] = json!(display);
    Some(out)
}

/// `MediaSourceInfo` list of the playable versions of a detail (movie or episode).
pub fn media_sources(detail: &Value, token: &str) -> Vec<Value> {
    let item_id = uuid(detail, "id").unwrap_or_default();
    let title = s(detail, "title").unwrap_or("");
    detail
        .get("versions")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|v| s(v, "status") == Some("ok"))
        .filter_map(|v| {
            let id = uuid(v, "id")?;
            let streams: Vec<Value> = v
                .get("streams")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(media_stream)
                .collect();
            let first = |kind: &str, pick_default: bool| {
                streams
                    .iter()
                    .filter(|st| st["Type"] == kind)
                    .find(|st| !pick_default || st["IsDefault"] == true)
                    .and_then(|st| st["Index"].as_i64())
            };
            let audio = first("Audio", true).or_else(|| first("Audio", false));
            let subtitle = streams
                .iter()
                .filter(|st| st["Type"] == "Subtitle")
                .find(|st| st["IsForced"] == true || st["IsDefault"] == true)
                .and_then(|st| st["Index"].as_i64());
            let container = s(v, "container").map(container_name).unwrap_or("mkv");
            let name = s(v, "label")
                .map(str::to_owned)
                .or_else(|| {
                    let badges: Vec<&str> = v
                        .get("badges")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                        .filter_map(Value::as_str)
                        .collect();
                    (!badges.is_empty()).then(|| badges.join(" "))
                })
                .unwrap_or_else(|| title.to_owned());
            let path = v
                .get("source")
                .and_then(|src| s(src, "rel_path"))
                .unwrap_or(title);
            let mut out = json!({
                "Protocol": "File",
                "Id": jf(id),
                "Path": path,
                "Type": "Default",
                "Container": container,
                "Name": name,
                "IsRemote": false,
                "ETag": jf(id),
                "SupportsTranscoding": false,
                "SupportsDirectStream": true,
                "SupportsDirectPlay": true,
                "IsInfiniteStream": false,
                "RequiresOpening": false,
                "RequiresClosing": false,
                "RequiresLooping": false,
                "SupportsProbing": true,
                "VideoType": "VideoFile",
                "MediaStreams": streams,
                "MediaAttachments": [],
                "Formats": [],
                "RequiredHttpHeaders": {},
                "DirectStreamUrl": format!(
                    "/Videos/{}/stream.{container}?static=true&MediaSourceId={}&api_key={token}",
                    jf(item_id),
                    jf(id)
                ),
                "DefaultSubtitleStreamIndex": subtitle.unwrap_or(-1),
            });
            if let Some(a) = audio {
                out["DefaultAudioStreamIndex"] = json!(a);
            }
            if let Some(size) = i(v, "size") {
                out["Size"] = json!(size);
            }
            if let Some(br) = i(v, "bitrate") {
                out["Bitrate"] = json!(br);
            }
            if let Some(ms) = i(v, "duration_ms") {
                out["RunTimeTicks"] = json!(ids::ticks(ms));
            }
            Some(out)
        })
        .collect()
}

/// Jellyfin container name (`matroska` → `mkv`).
fn container_name(c: &str) -> &str {
    if c.contains("matroska") {
        "mkv"
    } else if c.contains("mp4") {
        "mp4"
    } else {
        c.split(',').next().unwrap_or(c)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_maps_to_base_item() {
        let id = Uuid::now_v7();
        let season = Uuid::now_v7();
        let series = Uuid::now_v7();
        let v = json!({
            "id": id.to_string(), "kind": "episode", "title": "Pilot",
            "season_number": 1, "episode_number": 2, "series_id": series.to_string(),
            "series_title": "Show", "available": true,
            "images": { "still": "/api/v1/images/x?sig=1", "poster": "/api/v1/images/y?sig=2" },
            "user_data": { "position_ms": 1000, "watched": false, "watch_count": 0, "started": true,
                "favorite": false, "watchlist": false, "lists": [], "duration_ms": 60000, "progress": 0.5 },
        });
        let out = item(&v, "srv", Parent { id: Some(season) });
        assert_eq!(out["Type"], "Episode");
        assert_eq!(out["IndexNumber"], 2);
        assert_eq!(out["ParentIndexNumber"], 1);
        assert_eq!(out["SeasonId"], jf(season));
        assert_eq!(out["SeriesId"], jf(series));
        assert_eq!(out["RunTimeTicks"], 600_000_000);
        assert_eq!(out["UserData"]["PlaybackPositionTicks"], 10_000_000);
        assert_eq!(out["ImageTags"]["Primary"], image_tag("/api/v1/images/x"));
    }

    #[test]
    fn version_maps_to_media_source() {
        let item_id = Uuid::now_v7();
        let file = Uuid::now_v7();
        let detail = json!({
            "id": item_id.to_string(), "kind": "movie", "title": "Film",
            "versions": [{
                "id": file.to_string(), "status": "ok", "container": "matroska,webm", "size": 5,
                "duration_ms": 1000, "label": "4K",
                "streams": [
                    { "kind": "video", "index": 0, "codec": "hevc", "height": 2160, "hdr_formats": ["hdr10"], "is_default": true, "is_forced": false },
                    { "kind": "audio", "index": 1, "codec": "eac3", "language": "cze", "is_default": true, "is_forced": false, "channel_layout": "5.1" },
                    { "kind": "subtitle", "index": 2, "codec": "subrip", "language": "cze", "is_default": false, "is_forced": true },
                ],
            }, { "id": Uuid::now_v7().to_string(), "status": "missing" }],
        });
        let sources = media_sources(&detail, "tok");
        assert_eq!(sources.len(), 1);
        let src = &sources[0];
        assert_eq!(src["Id"], jf(file));
        assert_eq!(src["Container"], "mkv");
        assert_eq!(src["DefaultAudioStreamIndex"], 1);
        assert_eq!(src["DefaultSubtitleStreamIndex"], 2);
        assert_eq!(src["MediaStreams"][0]["VideoRangeType"], "HDR10");
        assert_eq!(src["MediaStreams"][2]["IsTextSubtitleStream"], true);
    }
}
