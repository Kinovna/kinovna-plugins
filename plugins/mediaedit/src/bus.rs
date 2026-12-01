//! Bus service `tracks` for other plugins (e.g. after an import): removal of
//! embedded subtitles (and on request audio) in other languages. The new file is created in the background as a regular editor
//! job (visible in the job list); such jobs run one at a time so the disk is not overloaded.

use std::path::PathBuf;
use std::sync::Arc;

use kinovna_plugin_bus::routes::TrackEditor;
use kinovna_plugin_bus::tracks::{StripOutcome, StripRequest, StrippedTrack};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host, async_trait};
use tokio::sync::Semaphore;

use crate::jobs::Jobs;
use crate::mkv::{self, Plan, TrackEdit};
use crate::{locate, remux, tools};

pub struct BusTracks {
    pub host: Host,
    pub data: PathBuf,
    pub jobs: Arc<Jobs>,
    /// Bus edits one at a time.
    pub gate: Arc<Semaphore>,
}

/// The track stays: its language is allowed, or unknown (`und`).
fn keep_language(language: &str, keep: &[String]) -> bool {
    let lang = mkv::iso639_2(language);
    lang.as_deref().is_none_or(|l| l == "und") || lang.is_some_and(|l| keep.contains(&l))
}

#[async_trait]
impl TrackEditor for BusTracks {
    async fn strip(&self, request: StripRequest) -> ExtResult<StripOutcome> {
        let codes = |list: &[String]| -> Vec<String> {
            list.iter().filter_map(|c| mkv::iso639_2(c)).collect()
        };
        let keep = codes(&request.keep_subtitles);
        let keep_audio = request.keep_audio.as_deref().map(codes);
        if keep.is_empty() {
            return Err(ExtError::Invalid("no subtitle language to keep".into()));
        }
        let file = locate(&self.host, request.root_id, &request.path, true).await?;
        if self.jobs.busy(request.root_id, &file.rel) {
            return Err(ExtError::Invalid("the file is already being edited".into()));
        }
        let set = tools::detect(&self.data).await;
        let Some(merge) = set.mkvmerge.clone() else {
            return Err(ExtError::Unavailable("MKVToolNix is not installed".into()));
        };
        let current = mkv::identify(&merge, &file.abs)
            .await
            .map_err(ExtError::Invalid)?;
        if !current.matroska {
            return Ok(StripOutcome::default());
        }
        // audio only if some remains after the cleanup (otherwise all of it)
        let audio_keep = keep_audio.filter(|k| {
            current
                .tracks
                .iter()
                .any(|t| t.kind == "audio" && keep_language(&t.language, k))
        });
        let edits: Vec<TrackEdit> = current
            .tracks
            .iter()
            .map(|t| TrackEdit {
                id: t.id,
                keep: match t.kind.as_str() {
                    "subtitles" => keep_language(&t.language, &keep),
                    "audio" => audio_keep
                        .as_deref()
                        .is_none_or(|k| keep_language(&t.language, k)),
                    _ => true,
                },
                name: t.name.clone(),
                language: t.language.clone(),
                default: t.default,
                forced: t.forced,
            })
            .collect();
        let removed: Vec<StrippedTrack> = current
            .tracks
            .iter()
            .zip(&edits)
            .filter(|(_, e)| !e.keep)
            .map(|(t, _)| StrippedTrack {
                id: t.id,
                kind: t.kind.clone(),
                language: t.language.clone(),
                name: t.name.clone(),
            })
            .collect();
        if removed.is_empty() {
            return Ok(StripOutcome::default());
        }
        let Plan::Remux(args) =
            mkv::plan(&current, &edits, &[], &[], &file.abs).map_err(ExtError::Invalid)?
        else {
            return Ok(StripOutcome::default());
        };
        let origin = request.origin.unwrap_or_else(|| "a plugin".into());
        let audio = removed.iter().filter(|t| t.kind == "audio").count();
        self.host
            .log(
                "info",
                &format!(
                    "{origin}: removing {} subtitle and {audio} audio tracks from {}",
                    removed.len() - audio,
                    file.rel
                ),
            )
            .await;
        let (abs, name, gate) = (file.abs.clone(), file.entry.name.clone(), self.gate.clone());
        let job = self.jobs.start(
            "apply",
            Some(request.root_id),
            file.rel,
            move |job| async move {
                let _turn = gate.acquire_owned().await.map_err(|e| e.to_string())?;
                remux(&merge, &abs, &name, args, false, &job).await
            },
        );
        Ok(StripOutcome {
            removed,
            job: Some(job),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_allowed_and_unknown_languages() {
        let keep = vec!["cze".to_owned(), "slo".to_owned(), "eng".to_owned()];
        assert!(keep_language("cze", &keep));
        assert!(keep_language("ces", &keep));
        assert!(keep_language("en", &keep));
        assert!(keep_language("und", &keep));
        assert!(keep_language("", &keep));
        assert!(!keep_language("ger", &keep));
        assert!(!keep_language("hin", &keep));
        assert_eq!(mkv::iso639_2("id").as_deref(), Some("ind"));
    }
}
