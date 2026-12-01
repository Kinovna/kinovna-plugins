//! A Jellyfin item as a 1:1 copy for Kinovna (`host.library.mirror`): title, season,
//! episode in Jellyfin numbering, texts, images and file tracks, as Jellyfin has them.

use std::collections::{BTreeMap, HashMap};
use std::hash::{Hash, Hasher};

use kinovna_extensions::types::ItemKind;
use kinovna_plugin_sdk::{
    MirrorEpisode, MirrorFile, MirrorImage, MirrorMeta, MirrorRequest, MirrorSeason, MirrorStream,
    MirrorTitle,
};

use crate::mapping::Target;
use crate::model::{Item, MediaSource, Stream};

/// Duration from ticks (100 ns).
fn ms(ticks: Option<u64>) -> Option<i64> {
    ticks.map(|t| (t / 10_000) as i64)
}

/// Date `YYYY-MM-DD` from a Jellyfin record.
fn date(value: Option<&str>) -> Option<String> {
    value?.get(..10).map(Into::into)
}

/// Item images at Jellyfin addresses (tag = image version, Kinovna detects the change).
pub fn images(base: &str, item: &Item, still: bool) -> Vec<MirrorImage> {
    let url = |kind: &str, tag: &str| format!("{base}/Items/{}/Images/{kind}?tag={tag}", item.id);
    let mut out = Vec::new();
    if let Some(tag) = item.image_tags.get("Primary") {
        out.push(MirrorImage {
            kind: if still { "still" } else { "poster" }.into(),
            url: url("Primary", tag),
        });
    }
    if let Some(tag) = item.backdrop_image_tags.first() {
        out.push(MirrorImage {
            kind: "backdrop".into(),
            url: url("Backdrop/0", tag),
        });
    }
    if let Some(tag) = item.image_tags.get("Logo") {
        out.push(MirrorImage {
            kind: "logo".into(),
            url: url("Logo", tag),
        });
    }
    out
}

fn meta(base: &str, item: &Item, still: bool) -> MirrorMeta {
    MirrorMeta {
        source_id: item.id.clone(),
        title: item.name.clone(),
        original_title: item
            .original_title
            .clone()
            .filter(|t| t.trim() != item.name.trim()),
        overview: item.overview.clone(),
        year: item.production_year,
        air_date: date(item.premiere_date.as_deref()),
        genres: item.genres.clone(),
        rating: item.community_rating,
        runtime_minutes: ms(item.run_time_ticks).map(|m| (m / 60_000) as u16),
        images: images(base, item, still),
    }
}

/// Codec in ffprobe naming (Jellyfin names some subtitles its own way).
fn codec(stream: &Stream) -> String {
    let codec = stream
        .codec
        .as_deref()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match codec.as_str() {
        "pgssub" | "pgs" => "hdmv_pgs_subtitle".into(),
        "dvdsub" => "dvd_subtitle".into(),
        "dvbsub" => "dvb_subtitle".into(),
        "srt" => "subrip".into(),
        "vtt" => "webvtt".into(),
        _ => codec,
    }
}

/// HDR by Jellyfin's `VideoRangeType`.
fn hdr(range: Option<&str>) -> Vec<String> {
    let range = range.unwrap_or_default().to_ascii_uppercase();
    let mut out = Vec::new();
    if range.contains("DOVI") {
        out.push("dv".into());
    }
    if range.contains("HDR10PLUS") {
        out.push("hdr10plus".into());
        out.push("hdr10".into());
    } else if range.contains("HDR10") || range == "HDR" {
        out.push("hdr10".into());
    }
    if range.contains("HLG") {
        out.push("hlg".into());
    }
    out
}

fn has(value: Option<&str>, needle: &str) -> bool {
    value.is_some_and(|v| v.to_ascii_lowercase().contains(needle))
}

fn stream(s: &Stream) -> Option<MirrorStream> {
    let kind = match s.kind.as_str() {
        "Video" => "video",
        "Audio" => "audio",
        "Subtitle" if !s.is_external => "subtitle",
        _ => return None,
    };
    let codec = codec(s);
    let profile = s.profile.clone();
    let title = s.title.clone();
    let spatial = if has(profile.as_deref(), "atmos") || has(title.as_deref(), "atmos") {
        Some("atmos".into())
    } else if has(profile.as_deref(), "dts:x") || has(title.as_deref(), "dts:x") {
        Some("dtsx".into())
    } else {
        None
    };
    let lossless = (kind == "audio").then(|| {
        ["truehd", "mlp", "flac", "alac"].contains(&codec.as_str())
            || codec.starts_with("pcm_")
            || (codec == "dts" && has(profile.as_deref(), "ma"))
    });
    Some(MirrorStream {
        index: s.index,
        kind: kind.into(),
        level: s
            .level
            .filter(|l| *l > 0.0 && kind == "video")
            .map(|l| format!("{l}")),
        profile,
        bitrate: s.bit_rate,
        language: s
            .language
            .clone()
            .filter(|l| !l.eq_ignore_ascii_case("und")),
        title,
        default: s.is_default,
        forced: s.is_forced,
        sdh: s.is_hearing_impaired,
        width: s.width,
        height: s.height,
        frame_rate: s.average_frame_rate.or(s.real_frame_rate),
        bit_depth: s.bit_depth,
        pixel_format: s.pixel_format.clone(),
        interlaced: s.is_interlaced,
        color_primaries: s.color_primaries.clone(),
        color_transfer: s.color_transfer.clone(),
        color_matrix: s.color_space.clone(),
        hdr: if kind == "video" {
            hdr(s.video_range_type.as_deref())
        } else {
            Vec::new()
        },
        dv_profile: s.dv_profile,
        dv_level: s.dv_level,
        dv_bl_compat: s.dv_bl_signal_compatibility_id,
        channels: s.channels,
        channel_layout: s.channel_layout.clone(),
        sample_rate: s.sample_rate,
        spatial,
        lossless,
        codec,
    })
}

/// File data (version) per Jellyfin.
fn file(item: &Item, source: Option<&MediaSource>, target: &Target) -> MirrorFile {
    let source = source.cloned().unwrap_or_default();
    MirrorFile {
        root_id: target.root_id,
        rel_path: target.rel_path.clone(),
        size: source.size,
        container: source
            .container
            .as_deref()
            .and_then(|c| c.split(',').next())
            .map(|c| c.trim().to_ascii_lowercase())
            .filter(|c| !c.is_empty()),
        duration_ms: ms(source.run_time_ticks.or(item.run_time_ticks)),
        bitrate: source.bitrate,
        chapters: 0,
        streams: source.media_streams.iter().filter_map(stream).collect(),
        added_at: item.date_created,
    }
}

/// External title IDs (`tmdb`, `imdb`, `tvdb`...) in lowercase.
fn external_ids(item: &Item) -> BTreeMap<String, String> {
    item.provider_ids
        .iter()
        .filter(|(_, v)| !v.trim().is_empty())
        .map(|(k, v)| (k.to_ascii_lowercase(), v.trim().to_owned()))
        .collect()
}

/// Request to copy file `path` of the item (`Err` = skip reason for the counts).
pub fn request(
    base: &str,
    item: &Item,
    path: &str,
    series: &HashMap<String, Item>,
    seasons: &HashMap<String, Item>,
    target: Target,
) -> Result<MirrorRequest, &'static str> {
    let source = item
        .media_sources
        .iter()
        .find(|s| s.path.as_deref() == Some(path));
    match item.kind.as_str() {
        "Movie" => Ok(MirrorRequest {
            title: MirrorTitle {
                kind: ItemKind::Movie,
                meta: meta(base, item, false),
                external_ids: external_ids(item),
            },
            season: None,
            episode: None,
            file: file(item, source, &target),
        }),
        "Episode" => {
            let show = item
                .series_id
                .as_ref()
                .and_then(|id| series.get(id))
                .ok_or("no_series")?;
            let number = item.index_number.ok_or("no_number")?;
            let season_number = item.parent_index_number.unwrap_or(0);
            let season_meta = match item.season_id.as_ref().and_then(|id| seasons.get(id)) {
                Some(season) => meta(base, season, false),
                None => MirrorMeta {
                    source_id: item
                        .season_id
                        .clone()
                        .unwrap_or_else(|| format!("{}:{season_number}", show.id)),
                    title: item
                        .season_name
                        .clone()
                        .unwrap_or_else(|| format!("Season {season_number}")),
                    ..MirrorMeta::default()
                },
            };
            Ok(MirrorRequest {
                title: MirrorTitle {
                    kind: ItemKind::Series,
                    meta: meta(base, show, false),
                    external_ids: external_ids(show),
                },
                season: Some(MirrorSeason {
                    number: season_number,
                    meta: season_meta,
                }),
                episode: Some(MirrorEpisode {
                    number,
                    number_end: item.index_number_end.filter(|e| *e > number),
                    meta: meta(base, item, true),
                }),
                file: file(item, source, &target),
            })
        }
        _ => Err("unsupported"),
    }
}

/// Fingerprint of the data the copy was made from: with no change in Jellyfin the file is skipped next time.
pub fn fingerprint(
    item: &Item,
    series: &HashMap<String, Item>,
    seasons: &HashMap<String, Item>,
) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    let etag = |i: Option<&Item>| i.and_then(|i| i.etag.clone()).unwrap_or_default();
    (
        env!("CARGO_PKG_VERSION"),
        item.etag.clone().unwrap_or_default(),
        etag(item.series_id.as_ref().and_then(|id| series.get(id))),
        etag(item.season_id.as_ref().and_then(|id| seasons.get(id))),
        item.image_tags.get("Primary"),
    )
        .hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stream_json(json: &str) -> Stream {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn streams_follow_ffprobe_names() {
        let video = stream(&stream_json(
            r#"{"Type":"Video","Index":0,"Codec":"hevc","Profile":"Main 10","Level":150,
                "Width":3840,"Height":2160,"BitDepth":10,"PixelFormat":"yuv420p10le",
                "VideoRangeType":"DOVIWithHDR10","DvProfile":8}"#,
        ))
        .unwrap();
        assert_eq!(video.codec, "hevc");
        assert_eq!(video.level.as_deref(), Some("150"));
        assert_eq!(video.hdr, ["dv", "hdr10"]);
        let audio = stream(&stream_json(
            r#"{"Type":"Audio","Index":1,"Codec":"TRUEHD","Profile":"Dolby TrueHD + Dolby Atmos",
                "Language":"cze","Channels":8,"IsDefault":true}"#,
        ))
        .unwrap();
        assert_eq!(audio.codec, "truehd");
        assert_eq!(audio.spatial.as_deref(), Some("atmos"));
        assert_eq!(audio.lossless, Some(true));
        let pgs = stream(&stream_json(
            r#"{"Type":"Subtitle","Index":2,"Codec":"PGSSUB","Language":"eng","IsForced":true}"#,
        ))
        .unwrap();
        assert_eq!(pgs.codec, "hdmv_pgs_subtitle");
        assert!(pgs.forced);
        // subtitles in a file next to the video and cover images are not copied as tracks
        assert!(
            stream(&stream_json(
                r#"{"Type":"Subtitle","Codec":"srt","IsExternal":true}"#
            ))
            .is_none()
        );
        assert!(stream(&stream_json(r#"{"Type":"EmbeddedImage","Codec":"mjpeg"}"#)).is_none());
    }
}
