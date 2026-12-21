//! SubTranslate (svsub.net) as a Kinovna plugin: AI translation of subtitles with the user's own AI key.
//!
//! - **Action on a title** (movie, episode, season, series): "Translate subtitles (AI)" with a form (target
//!   language, AI provider, source language, instructions, overwrite). For every video file of the title the best
//!   external text subtitles next to it are chosen and queued.
//! - **Queue in the background** (`worker`): upload → polling → download, 1:1 with the JellyManager worker
//!   (recovery after an outage without a second upload, backoffs, rate limit per token, 401 and a missing key stop
//!   the user's jobs). The translation is saved next to the video (`Movie.cs.srt`), the Kinovna folder watcher
//!   attaches it to the version; outside a writable root it stays in the plugin and is offered in the subtitle search.
//! - **"Subtitle translations" page**: the queue with progress, retry and deletion (also on svsub.net).
//! - Every user has their own token (secret user setting), the AI key is stored at svsub.net (BYOK).

mod api;
mod library;
mod settings;
mod store;
mod subs;
mod texts;
mod worker;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use base64::Engine as _;
use kinovna_extensions::files::FilesHost;
use kinovna_extensions::host::{KvStore, LibraryHost, UserSettings};
use kinovna_extensions::import::UserDirectory;
use kinovna_extensions::notify::{Notifier, Notify};
use kinovna_extensions::subtitle::{SubtitleCandidate, SubtitleFile};
use kinovna_extensions::tasks::TaskOutcome;
use kinovna_extensions::types::{FileRef, ItemKind, ItemRef, JsonSchema, Lang, UserCtx};
use kinovna_extensions::ui::{ActionResult, TrackAction, TrackTarget, UiAction};
use kinovna_plugin_sdk::protocol::{PageArea, PageSpec, permissions};
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, PermissionSpec, Plugin, PluginInfo, TaskRun, TaskSpec,
    UiCallParams, async_trait,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::api::PROVIDERS;
use crate::library::VideoFile;
use crate::settings::Settings;
use crate::store::{Job, Status, output_key};
use crate::subs::{MAX_PROMPT, TARGETS};
use crate::texts::{Locale, fill};
use crate::worker::Engine;

pub const ID: &str = "svsub";
const USE: &str = "plugin.svsub.use";
/// Sees and manages the translations of all users.
const MANAGE: &str = "plugin.svsub.manage";
const CLEANUP_TASK: &str = "cleanup";
const UI_LANGUAGE: &str = "general.ui_language";
/// Item actions have a 10 s limit: longer queueing finishes in the background with a notification.
const ACTION_WAIT: Duration = Duration::from_secs(8);
const DESCRIPTION: &str = "AI translation of subtitles through SubTranslate (svsub.net) with your own AI key (Gemini, OpenAI, Anthropic, DeepSeek): translate the subtitles of a movie, an episode, a season or a whole series from the title page. Translations run in the background, are saved next to the video (Movie.cs.srt) and attached to the title; progress, retries and the queue are on the Subtitle translations page.";

#[derive(Default)]
struct SubTranslate {
    engine: OnceLock<Arc<Engine>>,
}

/// Form of the "Translate subtitles" action.
#[derive(Debug, Deserialize)]
struct TranslateInput {
    #[serde(default)]
    target: Option<String>,
    #[serde(default)]
    provider: Option<String>,
    /// `auto` = English first, otherwise any other language.
    #[serde(default)]
    source: Option<String>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    overwrite: bool,
}

/// Validated translation request.
#[derive(Debug, Clone)]
struct Request {
    user_id: Uuid,
    lang: Option<String>,
    target: String,
    provider: String,
    source: Option<String>,
    /// A specific subtitle file chosen in the form: video version + file name next to it.
    pick: Option<(Uuid, String)>,
    prompt: Option<String>,
    overwrite: bool,
}

/// Prefix of a form value that names a specific subtitle file (`file:<file id>/<name>`).
const PICK: &str = "file:";

/// The user's defaults for the form (target language, provider, prompt).
struct Defaults {
    target: String,
    provider: String,
    prompt: String,
}

impl Defaults {
    async fn load(host: &Host, ctx: &UserCtx) -> Self {
        let get = async |key: &str| {
            host.get_str(ctx.user_id, key)
                .await
                .ok()
                .flatten()
                .filter(|v| !v.is_empty())
        };
        Self {
            target: get(settings::TARGET).await.unwrap_or_else(|| "cs".into()),
            provider: get(settings::PROVIDER)
                .await
                .unwrap_or_else(|| "gemini".into()),
            prompt: get(settings::PROMPT).await.unwrap_or_default(),
        }
    }
}

fn lang_name(l: Locale, code: &str) -> String {
    TARGETS
        .iter()
        .find(|(c, _)| *c == code)
        .map_or(code.to_owned(), |(_, n)| n[l.index()].to_owned())
}

/// The translation form: target, provider, the source choice (item form only), prompt, overwrite.
fn form(l: Locale, defaults: &Defaults, source: Option<Value>) -> JsonSchema {
    let mut properties = json!({
        "target": {
            "type": "string",
            "title": l.pick(["Cílový jazyk", "Cieľový jazyk", "Target language"]),
            "enum": TARGETS.iter().map(|(c, _)| *c).collect::<Vec<_>>(),
            "x-enum-labels": TARGETS.iter().map(|(c, _)| lang_name(l, c)).collect::<Vec<_>>(),
            "default": defaults.target,
        },
        "provider": {
            "type": "string",
            "title": l.pick(["AI provider", "AI provider", "AI provider"]),
            "description": l.pick([
                "Klíč pro providera musíš mít uložený na svsub.net (Nastavení).",
                "Kľúč pre providera musíš mať uložený na svsub.net (Nastavenia).",
                "You need the provider's key saved on svsub.net (Settings).",
            ]),
            "enum": PROVIDERS,
            "x-enum-labels": ["Gemini", "OpenAI", "Anthropic", "DeepSeek"],
            "default": defaults.provider,
        },
        "prompt": {
            "type": "string",
            "title": l.pick([
                "Instrukce pro překlad (volitelné)",
                "Inštrukcie pre preklad (voliteľné)",
                "Translation instructions (optional)",
            ]),
            "description": l.pick([
                "Např.: Postavy si tykají. Jména nepřekládej. Prázdné = obecný prompt z Nastavení na svsub.net.",
                "Napr.: Postavy si tykajú. Mená neprekladaj. Prázdne = všeobecný prompt z Nastavení na svsub.net.",
                "E.g.: The characters use informal speech. Do not translate names. Empty = the general prompt from svsub.net settings.",
            ]),
            "x-multiline": true,
            "maxLength": MAX_PROMPT,
            "default": defaults.prompt,
        },
        "overwrite": {
            "type": "boolean",
            "title": l.pick([
                "Přepsat existující překlady",
                "Prepísať existujúce preklady",
                "Overwrite existing translations",
            ]),
            "default": false,
        }
    });
    let mut order = vec!["target", "provider"];
    if let Some(source) = source {
        properties["source"] = source;
        order.push("source");
    }
    order.extend(["prompt", "overwrite"]);
    JsonSchema(json!({
        "type": "object",
        "required": ["target", "provider"],
        "x-order": order,
        "properties": properties,
    }))
}

/// Checks the form input (token, language, provider, source, prompt).
async fn parse_request(
    engine: &Engine,
    host: &Host,
    ctx: &UserCtx,
    l: Locale,
    input: Value,
) -> ExtResult<Request> {
    if engine.token(ctx.user_id).await.is_none() {
        return Err(ExtError::Invalid(no_token(l)));
    }
    let input: TranslateInput = serde_json::from_value(input).unwrap_or(TranslateInput {
        target: None,
        provider: None,
        source: None,
        prompt: None,
        overwrite: false,
    });
    let defaults = Defaults::load(host, ctx).await;
    let target = match trimmed(input.target) {
        Some(t) => t,
        None => defaults.target,
    };
    if !TARGETS.iter().any(|(c, _)| *c == target) {
        return Err(ExtError::Invalid(format!("unsupported language {target}")));
    }
    let provider = match trimmed(input.provider) {
        Some(p) => p,
        None => defaults.provider,
    };
    if !PROVIDERS.contains(&provider.as_str()) {
        return Err(ExtError::Invalid(format!(
            "unsupported provider {provider}"
        )));
    }
    let mut source = trimmed(input.source).filter(|s| s != "auto");
    let mut pick = None;
    if let Some(value) = source.as_deref().and_then(|s| s.strip_prefix(PICK)) {
        let (id, name) = value
            .split_once('/')
            .and_then(|(id, name)| Some((id.parse::<Uuid>().ok()?, name.to_owned())))
            .filter(|(_, name)| !name.is_empty() && !name.contains(['/', '\\']))
            .ok_or_else(|| ExtError::Invalid("invalid subtitle file".into()))?;
        pick = Some((id, name));
        source = None;
    } else if source
        .as_deref()
        .is_some_and(|s| subs::lang_of(s).is_none())
    {
        return Err(ExtError::Invalid("unsupported source language".into()));
    }
    let prompt = trimmed(input.prompt);
    if prompt
        .as_ref()
        .is_some_and(|p| p.chars().count() > MAX_PROMPT)
    {
        return Err(ExtError::Invalid(fill(
            l.pick([
                "Instrukce mohou mít max {0} znaků.",
                "Inštrukcie môžu mať max {0} znakov.",
                "Instructions may have at most {0} characters.",
            ]),
            &[&MAX_PROMPT.to_string()],
        )));
    }
    Ok(Request {
        user_id: ctx.user_id,
        lang: ctx.lang.as_ref().map(|l| l.0.clone()),
        target,
        provider,
        source,
        pick,
        prompt,
        overwrite: input.overwrite,
    })
}

/// External subtitles of the video versions of a movie or episode (for the form), only when the index is loaded.
async fn version_subtitles(
    engine: &Engine,
    item: &ItemRef,
) -> Vec<(VideoFile, Vec<subs::Sidecar>)> {
    let Some(files) = engine.index.cached(item) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for file in files {
        let dir = file.rel_path.rsplit_once('/').map_or("", |(d, _)| d);
        let Ok(entries) = engine.host.list(file.root_id, dir).await else {
            continue;
        };
        let names: Vec<String> = entries
            .into_iter()
            .filter(|e| !e.dir)
            .map(|e| e.name)
            .collect();
        let sidecars = subs::sidecars(&file.rel_path, &names);
        if !sidecars.is_empty() {
            out.push((file, sidecars));
        }
    }
    out
}

/// A checked translation waiting to be added to the store.
struct NewJob {
    file: VideoFile,
    source: String,
    source_lang: Option<&'static str>,
    output: String,
    /// Track of the version (`emb_…`/`ext_…`) instead of the file next to the video.
    track: Option<String>,
}

/// Queueing result: added jobs and skipped files with a reason.
#[derive(Debug, Default)]
struct Queued {
    added: usize,
    skipped: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct IdParams {
    id: u64,
    #[serde(default)]
    remote: bool,
}

/// Job for the page (with the note in the user's language).
#[derive(Serialize)]
struct JobView<'a> {
    #[serde(flatten)]
    job: &'a Job,
    message: Option<String>,
    user: Option<String>,
}

fn locale(ctx: &UserCtx) -> Locale {
    Locale::parse(ctx.lang.as_ref().map(Lang::as_str))
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn no_token(l: Locale) -> String {
    texts::note(l, &store::Note::new("no_token", None))
}

impl SubTranslate {
    fn engine(&self) -> ExtResult<&Arc<Engine>> {
        self.engine
            .get()
            .ok_or_else(|| ExtError::Unavailable("the plugin is starting".into()))
    }

    /// Form of the action with the user's defaults.
    async fn translate_action(
        &self,
        host: &Host,
        ctx: &UserCtx,
        l: Locale,
        versions: &[(VideoFile, Vec<subs::Sidecar>)],
    ) -> UiAction {
        let defaults = Defaults::load(host, ctx).await;
        let target = defaults.target.clone();
        let names = |code: &str| lang_name(l, code);
        let mut sources = vec!["auto".to_owned()];
        let mut source_labels = vec![
            l.pick([
                "Automaticky (angličtina, jinak jiný jazyk)",
                "Automaticky (angličtina, inak iný jazyk)",
                "Automatic (English, otherwise another language)",
            ])
            .to_owned(),
        ];
        let mut source_default = "auto".to_owned();
        if versions.is_empty() {
            // a season or series (or the index is loading): choose by language
            sources.extend(TARGETS.iter().map(|(c, _)| (*c).to_owned()));
            source_labels.extend(TARGETS.iter().map(|(c, _)| names(c)));
        } else {
            // a movie or episode: the specific files next to each version, the recommended one preselected
            let several = versions.len() > 1;
            for (video, sidecars) in versions {
                let best = subs::pick_source(sidecars, &target, None).map(|s| s.path.clone());
                for sidecar in sidecars {
                    let name = subs::file_name(&sidecar.path);
                    let value = format!("{PICK}{}/{name}", video.file_id);
                    let mut label = name.to_owned();
                    let mut tags = vec![sidecar.lang.map_or_else(
                        || {
                            l.pick(["jazyk neuveden", "jazyk neuvedený", "no language"])
                                .to_owned()
                        },
                        names,
                    )];
                    if sidecar.forced {
                        tags.push("forced".into());
                    }
                    if sidecar.sdh {
                        tags.push("SDH".into());
                    }
                    if several {
                        tags.push(
                            video
                                .version
                                .clone()
                                .unwrap_or_else(|| subs::file_name(&video.rel_path).to_owned()),
                        );
                    }
                    if best.as_deref() == Some(sidecar.path.as_str()) {
                        tags.push(l.pick(["doporučeno", "odporúčané", "recommended"]).into());
                        if source_default == "auto" && !several {
                            source_default = value.clone();
                        }
                    }
                    label.push_str(&format!(" ({})", tags.join(", ")));
                    sources.push(value);
                    source_labels.push(label);
                }
            }
        }
        let source = json!({
            "type": "string",
            "title": l.pick(["Zdrojové titulky", "Zdrojové titulky", "Source subtitles"]),
            "description": l.pick([
                "Externí textové titulky vedle videa (srt, vtt, ass, ssa, sub). Automaticky = u každé verze ta doporučená. Vložené stopy přeložíš ikonou u stopy v sekci Stopy.",
                "Externé textové titulky vedľa videa (srt, vtt, ass, ssa, sub). Automaticky = pri každej verzii tá odporúčaná. Vložené stopy preložíš ikonou pri stope v sekcii Stopy.",
                "External text subtitles next to the video (srt, vtt, ass, ssa, sub). Automatic = the recommended one of every version. Embedded tracks are translated with the icon next to the track in Tracks.",
            ]),
            "enum": sources,
            "x-enum-labels": source_labels,
            "default": source_default,
        });
        UiAction {
            id: "translate".into(),
            label: l
                .pick([
                    "Přeložit titulky (AI)",
                    "Preložiť titulky (AI)",
                    "Translate subtitles (AI)",
                ])
                .into(),
            icon: Some("captions".into()),
            input_schema: Some(form(l, &defaults, Some(source))),
        }
    }

    /// Jobs of the title (movie, episode, or the episodes of a series or season).
    async fn item_jobs(engine: &Engine, host: &Host, item: &ItemRef) -> Vec<Job> {
        let season_series = if item.kind == ItemKind::Season {
            host.item(item.id)
                .await
                .ok()
                .flatten()
                .and_then(|i| i.series)
                .map(|s| s.id)
        } else {
            None
        };
        let store = engine.store.lock().await;
        store
            .jobs
            .iter()
            .filter(|j| match item.kind {
                ItemKind::Movie | ItemKind::Episode => j.item_id == item.id,
                ItemKind::Series => j.series_id == Some(item.id),
                ItemKind::Season => {
                    j.series_id.is_some()
                        && j.series_id == season_series
                        && j.season == item.season_number
                }
            })
            .cloned()
            .collect()
    }

    /// Queues the translation of all video files of a title.
    async fn enqueue(engine: &Engine, files: Vec<VideoFile>, req: &Request) -> ExtResult<Queued> {
        let host = &engine.host;
        let l = Locale::parse(req.lang.as_deref());
        let mut result = Queued::default();
        // folder listings are shared by the episodes of one folder
        let mut listings: HashMap<(Uuid, String), Vec<String>> = HashMap::new();
        let mut new_jobs = Vec::new();
        for file in files {
            if req.pick.as_ref().is_some_and(|(id, _)| *id != file.file_id) {
                continue;
            }
            let dir = file
                .rel_path
                .rsplit_once('/')
                .map_or("", |(d, _)| d)
                .to_owned();
            let key = (file.root_id, dir.clone());
            if !listings.contains_key(&key) {
                let names = match host.list(file.root_id, &dir).await {
                    Ok(entries) => entries
                        .into_iter()
                        .filter(|e| !e.dir)
                        .map(|e| e.name)
                        .collect(),
                    Err(e) => {
                        result.skipped.push((file.label.clone(), e.to_string()));
                        continue;
                    }
                };
                listings.insert(key.clone(), names);
            }
            let names = &listings[&key];
            let sidecars = subs::sidecars(&file.rel_path, names);
            let chosen = match &req.pick {
                Some((_, name)) => sidecars.iter().find(|s| subs::file_name(&s.path) == name),
                None => subs::pick_source(&sidecars, &req.target, req.source.as_deref()),
            };
            let Some(source) = chosen else {
                let reason = if sidecars.is_empty() {
                    l.pick([
                        "nemá externí textové titulky",
                        "nemá externé textové titulky",
                        "has no external text subtitles",
                    ])
                } else {
                    l.pick([
                        "nemá titulky ve zdrojovém jazyce",
                        "nemá titulky v zdrojovom jazyku",
                        "has no subtitles in the source language",
                    ])
                };
                result.skipped.push((file.label.clone(), reason.into()));
                continue;
            };
            let output = subs::output_path(&file.rel_path, &source.path, &req.target);
            if output == source.path {
                result.skipped.push((
                    file.label.clone(),
                    l.pick([
                        "titulky už jsou v cílovém jazyce",
                        "titulky už sú v cieľovom jazyku",
                        "subtitles are already in the target language",
                    ])
                    .into(),
                ));
                continue;
            }
            if !req.overwrite && names.iter().any(|n| n == subs::file_name(&output)) {
                result.skipped.push((
                    file.label.clone(),
                    fill(
                        l.pick([
                            "překlad už existuje ({0})",
                            "preklad už existuje ({0})",
                            "the translation already exists ({0})",
                        ]),
                        &[subs::file_name(&output)],
                    ),
                ));
                continue;
            }
            new_jobs.push(NewJob {
                file,
                source: source.path.clone(),
                source_lang: source.lang,
                output,
                track: None,
            });
        }
        Self::push_jobs(engine, req, new_jobs, &mut result).await?;
        Ok(result)
    }

    /// Adds the checked jobs (skips those already translating the same source into the same language).
    async fn push_jobs(
        engine: &Engine,
        req: &Request,
        new_jobs: Vec<NewJob>,
        result: &mut Queued,
    ) -> ExtResult<()> {
        let l = Locale::parse(req.lang.as_deref());

        let mut store = engine.store.lock().await;
        let now = OffsetDateTime::now_utc();
        for NewJob {
            file,
            source,
            source_lang,
            output,
            track,
        } in new_jobs
        {
            if store.running(file.root_id, &source, &req.target) {
                result.skipped.push((
                    file.label.clone(),
                    l.pick([
                        "už se do stejného jazyka překládá",
                        "už sa do rovnakého jazyka prekladá",
                        "is already being translated into the same language",
                    ])
                    .into(),
                ));
                continue;
            }
            let id = store.allocate();
            store.jobs.push(Job {
                id,
                user_id: req.user_id,
                lang: req.lang.clone(),
                item_id: file.item_id,
                file_id: file.file_id,
                series_id: file.series_id,
                season: file.season,
                title: file.label,
                root_id: file.root_id,
                source_path: source,
                output_path: output,
                provider: req.provider.clone(),
                target_lang: req.target.clone(),
                // the form's choice wins, otherwise the language from the file name (the model guesses without it)
                source_lang: req
                    .source
                    .clone()
                    .or_else(|| source_lang.filter(|l| *l != "und").map(str::to_owned)),
                system_prompt: req.prompt.clone(),
                source_track: track,
                overwrite: req.overwrite,
                remote_id: None,
                status: Status::Queued,
                progress: 0,
                cue_count: None,
                translated_count: None,
                restart_attempts: 0,
                transient_errors: 0,
                poll_step: 0,
                note: None,
                encoding: None,
                stored: false,
                created_at: now,
                updated_at: now,
                started_at: None,
                finished_at: None,
                next_check_at: None,
            });
            result.added += 1;
        }
        if result.added > 0 {
            engine.persist(&store).await?;
            drop(store);
            engine.wake();
        }
        Ok(())
    }

    /// A translation of one track of a version (`Tracks` in the version detail).
    async fn enqueue_track(
        engine: &Engine,
        item: &ItemRef,
        track: &TrackTarget,
        req: &Request,
    ) -> ExtResult<Queued> {
        let l = Locale::parse(req.lang.as_deref());
        let (Some(root_id), Some(rel_path)) = (track.root_id, track.rel_path.clone()) else {
            return Err(ExtError::Invalid(
                l.pick([
                    "Překládat jde jen titulky verze z úložiště.",
                    "Prekladať sa dajú len titulky verzie z úložiska.",
                    "Only subtitles of a version in storage can be translated.",
                ])
                .into(),
            ));
        };
        if !track.text {
            return Err(ExtError::Invalid(
                l.pick([
                    "Obrázkové titulky (PGS, VobSub) přeložit nejde.",
                    "Obrázkové titulky (PGS, VobSub) sa preložiť nedajú.",
                    "Picture subtitles (PGS, VobSub) cannot be translated.",
                ])
                .into(),
            ));
        }
        let source_lang = track.language.as_deref().and_then(subs::lang_of);
        if source_lang == Some(req.target.as_str()) {
            return Err(ExtError::Invalid(
                l.pick([
                    "Titulky už jsou v cílovém jazyce.",
                    "Titulky už sú v cieľovom jazyku.",
                    "The subtitles are already in the target language.",
                ])
                .into(),
            ));
        }
        // the name the track is known by (sent to svsub.net): the video, language, flags, format
        let (dir, stem, _) = subs::split(&rel_path);
        let mut source = format!("{dir}{stem}");
        for token in [
            track.language.as_deref(),
            track.forced.then_some("forced"),
            track.sdh.then_some("sdh"),
        ]
        .into_iter()
        .flatten()
        {
            source.push('.');
            source.push_str(token);
        }
        let format = if matches!(track.codec.as_str(), "ass" | "ssa") {
            "ass"
        } else {
            "vtt"
        };
        source.push('.');
        source.push_str(format);
        let output = subs::output_path(&rel_path, &source, &req.target);
        if !req.overwrite && engine.exists(root_id, &output).await {
            return Err(ExtError::Invalid(fill(
                l.pick([
                    "Překlad už existuje ({0}). Zapni Přepsat existující překlady.",
                    "Preklad už existuje ({0}). Zapni Prepísať existujúce preklady.",
                    "The translation already exists ({0}). Turn on Overwrite existing translations.",
                ]),
                &[subs::file_name(&output)],
            )));
        }
        let file = engine
            .index
            .cached(item)
            .and_then(|files| files.into_iter().find(|f| f.file_id == track.file_id))
            .unwrap_or_else(|| VideoFile {
                file_id: track.file_id,
                root_id,
                rel_path: rel_path.clone(),
                item_id: item.id,
                series_id: None,
                season: item.season_number,
                episode: item.episode_number,
                label: item.title.clone(),
                version: None,
            });
        let mut result = Queued::default();
        let job = NewJob {
            file,
            source,
            source_lang,
            output,
            track: Some(track.track_ref.clone()),
        };
        Self::push_jobs(engine, req, vec![job], &mut result).await?;
        Ok(result)
    }

    fn summary(l: Locale, q: &Queued) -> String {
        let mut text = if q.added > 0 {
            fill(
                l.pick([
                    "Do fronty překladu přidáno: {0}. Průběh najdeš v Překlady titulků.",
                    "Do frontu prekladu pridané: {0}. Priebeh nájdeš v Preklady titulkov.",
                    "Queued for translation: {0}. Progress is on the Subtitle translations page.",
                ]),
                &[&q.added.to_string()],
            )
        } else {
            l.pick([
                "Nic nebylo přidáno.",
                "Nič nebolo pridané.",
                "Nothing was queued.",
            ])
            .to_owned()
        };
        if !q.skipped.is_empty() {
            text.push(' ');
            text.push_str(&fill(
                l.pick(["Přeskočeno {0}:", "Preskočené {0}:", "Skipped {0}:"]),
                &[&q.skipped.len().to_string()],
            ));
            for (label, reason) in q.skipped.iter().take(5) {
                text.push_str(&format!(" {label} – {reason};"));
            }
            if q.skipped.len() > 5 {
                text.push_str(" …");
            }
        }
        text
    }

    async fn translate(
        &self,
        host: &Host,
        ctx: &UserCtx,
        item: ItemRef,
        input: Value,
    ) -> ExtResult<ActionResult> {
        let l = locale(ctx);
        let engine = Arc::clone(self.engine()?);
        let req = parse_request(&engine, host, ctx, l, input).await?;

        // the library index and folder listings may take longer than the action limit (a large series)
        let work = {
            let engine = Arc::clone(&engine);
            let req = req.clone();
            tokio::spawn(async move {
                let files = engine.index.files(&engine.host, &item).await?;
                Self::enqueue(&engine, files, &req).await
            })
        };
        let mut work = work;
        match tokio::time::timeout(ACTION_WAIT, &mut work).await {
            Ok(joined) => {
                let queued = joined.map_err(|e| ExtError::Other(e.to_string()))??;
                if queued.added == 0 && queued.skipped.is_empty() {
                    return Err(ExtError::Invalid(
                        l.pick([
                            "Titul nemá v úložišti žádný video soubor.",
                            "Titul nemá v úložisku žiadny video súbor.",
                            "The title has no video file in storage.",
                        ])
                        .into(),
                    ));
                }
                Ok(ActionResult {
                    message: Some(Self::summary(l, &queued)),
                    refresh: true,
                })
            }
            Err(_) => {
                // finish in the background and tell the user with a notification
                let user = ctx.user_id;
                let host = host.clone();
                tokio::spawn(async move {
                    let text = match work.await {
                        Ok(Ok(q)) => Self::summary(l, &q),
                        Ok(Err(e)) => e.to_string(),
                        Err(e) => e.to_string(),
                    };
                    let _ = host
                        .notify(
                            ID,
                            Notify {
                                users: vec![user],
                                title: l
                                    .pick([
                                        "Překlad titulků",
                                        "Preklad titulkov",
                                        "Subtitle translation",
                                    ])
                                    .into(),
                                body: Some(text),
                                link: Some(format!("/plugins/{ID}/jobs")),
                                ..Default::default()
                            },
                        )
                        .await;
                });
                Ok(ActionResult {
                    message: Some(
                        l.pick([
                            "Hledám titulky ve složkách, výsledek ti přijde jako upozornění.",
                            "Hľadám titulky v priečinkoch, výsledok ti príde ako upozornenie.",
                            "Looking for subtitles in the folders, the result will come as a notification.",
                        ])
                        .into(),
                    ),
                    refresh: true,
                })
            }
        }
    }

    fn status_text(l: Locale, jobs: &[Job]) -> String {
        let count = |s: Status| jobs.iter().filter(|j| j.status == s).count();
        let active = jobs.iter().filter(|j| j.status.active()).count();
        let mut parts = Vec::new();
        if active > 0 {
            parts.push(fill(
                l.pick(["{0} běží", "{0} beží", "{0} running"]),
                &[&active.to_string()],
            ));
        }
        let done = count(Status::Done);
        if done > 0 {
            parts.push(fill(
                l.pick(["{0} hotovo", "{0} hotovo", "{0} done"]),
                &[&done.to_string()],
            ));
        }
        let failed = count(Status::Error);
        if failed > 0 {
            parts.push(fill(
                l.pick(["{0} chyba", "{0} chyba", "{0} failed"]),
                &[&failed.to_string()],
            ));
        }
        parts.join(" · ")
    }

    fn job_line(l: Locale, j: &Job) -> String {
        let state = match j.status {
            Status::Queued => l.pick(["ve frontě", "vo fronte", "queued"]).to_owned(),
            Status::Uploading => l.pick(["nahrávám", "nahrávam", "uploading"]).to_owned(),
            Status::Translating => format!("{} %", j.progress),
            Status::Done => l.pick(["hotovo", "hotovo", "done"]).to_owned(),
            Status::Error => l.pick(["chyba", "chyba", "failed"]).to_owned(),
        };
        let mut line = format!("{} → {}: {state}", j.title, j.target_lang);
        if let Some(n) = &j.note {
            line.push_str(" – ");
            line.push_str(&texts::note(l, n));
        }
        line
    }

    async fn page_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let engine = self.engine()?;
        let ctx = &call.ctx;
        let l = locale(ctx);
        let manager = ctx.can(MANAGE);
        let owned = async |id: u64| -> ExtResult<()> {
            let store = engine.store.lock().await;
            let job = store
                .jobs
                .iter()
                .find(|j| j.id == id)
                .ok_or(ExtError::NotFound)?;
            if job.user_id == ctx.user_id || manager {
                Ok(())
            } else {
                Err(ExtError::Unauthorized("forbidden".into()))
            }
        };
        match call.method.as_str() {
            "config" => Ok(json!({
                "user_id": ctx.user_id,
                "manager": manager,
                "has_token": engine.token(ctx.user_id).await.is_some(),
            })),
            "list" => {
                let names: HashMap<Uuid, String> = if manager {
                    host.users()
                        .await
                        .map(|u| u.into_iter().map(|u| (u.id, u.username)).collect())
                        .unwrap_or_default()
                } else {
                    HashMap::new()
                };
                let store = engine.store.lock().await;
                let mut jobs: Vec<&Job> = store
                    .jobs
                    .iter()
                    .filter(|j| manager || j.user_id == ctx.user_id)
                    .collect();
                jobs.sort_by_key(|j| std::cmp::Reverse(j.id));
                let views: Vec<JobView> = jobs
                    .into_iter()
                    .take(500)
                    .map(|j| JobView {
                        job: j,
                        message: j.note.as_ref().map(|n| texts::note(l, n)),
                        user: names.get(&j.user_id).cloned(),
                    })
                    .collect();
                serde_json::to_value(views).map_err(|e| ExtError::Other(e.to_string()))
            }
            "retry" => {
                let p: IdParams = params(call.params)?;
                owned(p.id).await?;
                match engine.retry(p.id).await {
                    Err(ExtError::Invalid(code)) if code == "no_token" => {
                        Err(ExtError::Invalid(no_token(l)))
                    }
                    other => other.map(|()| Value::Null),
                }
            }
            "delete" => {
                let p: IdParams = params(call.params)?;
                owned(p.id).await?;
                engine.delete(p.id, p.remote).await.map(|()| Value::Null)
            }
            other => Err(ExtError::Invalid(format!("unknown method {other}"))),
        }
    }
}

#[async_trait]
impl Plugin for SubTranslate {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "SubTranslate".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: DESCRIPTION.into(),
            author: "Kinovna".into(),
            homepage: api::DEFAULT_BASE_URL.into(),
            permissions: vec![
                permissions::NETWORK.into(),
                permissions::LIBRARY_READ.into(),
                permissions::FILES_READ.into(),
                permissions::FILES_WRITE.into(),
                permissions::NOTIFICATIONS.into(),
                permissions::USERS_READ.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "manage".into(),
                title: "Manage all subtitle translations".into(),
                description: "See, retry and delete the subtitle translations of all users.".into(),
            }],
            capabilities: Capabilities {
                item_actions: true,
                track_actions: true,
                subtitles: true,
                user_settings_check: true,
                tasks: vec![TaskSpec {
                    id: CLEANUP_TASK.into(),
                    name: "Clean up subtitle translations".into(),
                    description: "Removes finished and failed SubTranslate jobs older than the configured number of days."
                        .into(),
                    default_schedule: "0 50 4 * * *".into(),
                }],
                pages: vec![PageSpec {
                    id: "jobs".into(),
                    title: "Subtitle translations".into(),
                    icon: "languages".into(),
                    area: PageArea::Extensions,
                    order: 30,
                    permission: None,
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            settings: settings::server(),
            user_settings: settings::user(),
            ..Default::default()
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let engine = Engine::load(host.clone()).await;
        if self.engine.set(Arc::clone(&engine)).is_ok() {
            // the library index takes a while on a large library: load it before the first click
            let warm = Arc::clone(&engine);
            tokio::spawn(async move {
                if let Err(e) = warm.index.warm(&warm.host).await {
                    eprintln!("svsub: loading the library index failed: {e}");
                }
            });
            tokio::spawn(engine.run());
        }
        Ok(())
    }

    async fn item_actions(
        &self,
        host: &Host,
        ctx: UserCtx,
        item: ItemRef,
    ) -> ExtResult<Vec<UiAction>> {
        if !ctx.can(USE) {
            return Ok(Vec::new());
        }
        let Ok(engine) = self.engine() else {
            return Ok(Vec::new());
        };
        let l = locale(&ctx);
        let versions = version_subtitles(engine, &item).await;
        let mut actions = vec![self.translate_action(host, &ctx, l, &versions).await];
        let jobs: Vec<Job> = Self::item_jobs(engine, host, &item)
            .await
            .into_iter()
            .filter(|j| j.user_id == ctx.user_id || ctx.can(MANAGE))
            .collect();
        if !jobs.is_empty() {
            actions.push(UiAction {
                id: "status".into(),
                label: format!(
                    "{}: {}",
                    l.pick([
                        "Překlad titulků",
                        "Preklad titulkov",
                        "Subtitle translation"
                    ]),
                    Self::status_text(l, &jobs)
                ),
                icon: Some("refresh".into()),
                input_schema: None,
            });
            let failed = jobs.iter().filter(|j| j.status == Status::Error).count();
            if failed > 0 {
                actions.push(UiAction {
                    id: "retry".into(),
                    label: fill(
                        l.pick([
                            "Zkusit znovu chybné překlady ({0})",
                            "Skúsiť znova chybné preklady ({0})",
                            "Retry failed translations ({0})",
                        ]),
                        &[&failed.to_string()],
                    ),
                    icon: Some("refresh".into()),
                    input_schema: None,
                });
            }
        }
        Ok(actions)
    }

    async fn invoke_action(
        &self,
        host: &Host,
        ctx: UserCtx,
        action_id: String,
        item: ItemRef,
        input: Value,
    ) -> ExtResult<ActionResult> {
        if !ctx.can(USE) {
            return Err(ExtError::Unauthorized("forbidden".into()));
        }
        let l = locale(&ctx);
        match action_id.as_str() {
            "translate" => self.translate(host, &ctx, item, input).await,
            "status" => {
                let engine = self.engine()?;
                let jobs = Self::item_jobs(engine, host, &item).await;
                let lines: Vec<String> = jobs
                    .iter()
                    .filter(|j| j.user_id == ctx.user_id || ctx.can(MANAGE))
                    .rev()
                    .take(8)
                    .map(|j| Self::job_line(l, j))
                    .collect();
                Ok(ActionResult {
                    message: Some(lines.join("\n")),
                    refresh: true,
                })
            }
            "retry" => {
                let engine = self.engine()?;
                let ids: Vec<u64> = Self::item_jobs(engine, host, &item)
                    .await
                    .into_iter()
                    .filter(|j| {
                        j.status == Status::Error && (j.user_id == ctx.user_id || ctx.can(MANAGE))
                    })
                    .map(|j| j.id)
                    .collect();
                let mut ok = 0;
                let mut last_error = None;
                for id in ids {
                    match engine.retry(id).await {
                        Ok(()) => ok += 1,
                        Err(ExtError::Invalid(code)) if code == "no_token" => {
                            last_error = Some(no_token(l))
                        }
                        Err(e) => last_error = Some(e.to_string()),
                    }
                }
                if ok == 0
                    && let Some(e) = last_error
                {
                    return Err(ExtError::Invalid(e));
                }
                Ok(ActionResult {
                    message: Some(fill(
                        l.pick([
                            "Znovu zařazeno: {0}.",
                            "Znova zaradené: {0}.",
                            "Queued again: {0}.",
                        ]),
                        &[&ok.to_string()],
                    )),
                    refresh: true,
                })
            }
            _ => Err(ExtError::NotFound),
        }
    }

    async fn track_actions(
        &self,
        host: &Host,
        ctx: UserCtx,
        _item: ItemRef,
    ) -> ExtResult<Vec<TrackAction>> {
        if !ctx.can(USE) || self.engine().is_err() {
            return Ok(Vec::new());
        }
        let l = locale(&ctx);
        let defaults = Defaults::load(host, &ctx).await;
        Ok(vec![TrackAction {
            action: UiAction {
                id: "translate".into(),
                label: l
                    .pick([
                        "Přeložit tyto titulky (AI)",
                        "Preložiť tieto titulky (AI)",
                        "Translate these subtitles (AI)",
                    ])
                    .into(),
                icon: Some("languages".into()),
                input_schema: Some(form(l, &defaults, None)),
            },
            kinds: vec!["subtitle".into()],
            text_only: true,
        }])
    }

    async fn invoke_track_action(
        &self,
        host: &Host,
        ctx: UserCtx,
        action_id: String,
        item: ItemRef,
        track: TrackTarget,
        input: Value,
    ) -> ExtResult<ActionResult> {
        if !ctx.can(USE) {
            return Err(ExtError::Unauthorized("forbidden".into()));
        }
        if action_id != "translate" {
            return Err(ExtError::NotFound);
        }
        let l = locale(&ctx);
        let engine = Arc::clone(self.engine()?);
        let req = parse_request(&engine, host, &ctx, l, input).await?;
        let queued = Self::enqueue_track(&engine, &item, &track, &req).await?;
        if queued.added == 0 {
            let reason = queued.skipped.first().map(|(_, r)| r.clone());
            return Err(ExtError::Invalid(
                reason.unwrap_or_else(|| Self::summary(l, &queued)),
            ));
        }
        Ok(ActionResult {
            message: Some(Self::summary(l, &queued)),
            refresh: true,
        })
    }

    async fn run_task(&self, host: &Host, task: TaskRun) -> ExtResult<TaskOutcome> {
        if task.task_id.rsplit('.').next() != Some(CLEANUP_TASK) {
            return Err(ExtError::NotFound);
        }
        let engine = self.engine()?;
        let cfg = Settings::load(host).await;
        let removed = engine.cleanup(cfg.keep_days).await?;
        let active = engine
            .store
            .lock()
            .await
            .jobs
            .iter()
            .filter(|j| j.status.active())
            .count();
        Ok(TaskOutcome {
            message: format!("removed {removed} old jobs, {active} in progress"),
            result: json!({ "removed": removed, "active": active }),
        })
    }

    async fn check_user_settings(
        &self,
        host: &Host,
        user_id: Uuid,
        values: HashMap<String, Value>,
    ) -> ExtResult<String> {
        let l = Locale::parse(
            host.setting_str(UI_LANGUAGE)
                .await
                .ok()
                .flatten()
                .as_deref(),
        );
        let token = match values
            .get(settings::TOKEN)
            .and_then(Value::as_str)
            .map(str::trim)
        {
            Some(t) if !t.is_empty() => t.to_owned(),
            _ => host
                .get_str(user_id, settings::TOKEN)
                .await?
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .ok_or_else(|| ExtError::Invalid(no_token(l)))?,
        };
        let cfg = Settings::load(host).await;
        let client = api::Client::new();
        match client.jobs(&cfg.base_url, &token, 1).await {
            Ok(_) => Ok(l
                .pick([
                    "Token je platný, SubTranslate odpovídá.",
                    "Token je platný, SubTranslate odpovedá.",
                    "The token is valid, SubTranslate responds.",
                ])
                .into()),
            Err(e) if e.is_auth() => Err(ExtError::Invalid(texts::note(
                l,
                &store::Note::new("token_invalid", e.code.clone()),
            ))),
            Err(e) => Err(ExtError::Unavailable(e.describe())),
        }
    }

    /// Finished translations kept in the plugin (they could not be written next to the video) for the version.
    async fn subtitles_search(
        &self,
        _host: &Host,
        _item: ItemRef,
        file: FileRef,
        langs: Vec<Lang>,
    ) -> ExtResult<Vec<SubtitleCandidate>> {
        let engine = self.engine()?;
        let wanted: Vec<&str> = langs
            .iter()
            .filter_map(|l| subs::from_iso639_2(l.as_str()))
            .collect();
        let store = engine.store.lock().await;
        Ok(store
            .jobs
            .iter()
            .filter(|j| {
                j.file_id == file.id
                    && j.status == Status::Done
                    && j.stored
                    && (wanted.is_empty() || wanted.contains(&j.target_lang.as_str()))
            })
            .map(|j| SubtitleCandidate {
                provider: ID.into(),
                id: j.id.to_string(),
                lang: Lang(subs::iso639_2(&j.target_lang).into()),
                title: format!(
                    "SubTranslate · AI ({}) · {}",
                    j.provider,
                    subs::file_name(&j.source_path)
                ),
                format: subs::extension(&j.output_path),
                is_forced: j.output_path.to_ascii_lowercase().contains(".forced."),
                is_sdh: false,
                release_match: true,
            })
            .collect())
    }

    async fn subtitles_download(
        &self,
        host: &Host,
        candidate: SubtitleCandidate,
    ) -> ExtResult<SubtitleFile> {
        let engine = self.engine()?;
        let id: u64 = candidate.id.parse().map_err(|_| ExtError::NotFound)?;
        let job = engine
            .store
            .lock()
            .await
            .jobs
            .iter()
            .find(|j| j.id == id && j.stored)
            .cloned()
            .ok_or(ExtError::NotFound)?;
        let stored: Option<Value> = KvStore::get(host, &output_key(id)).await?;
        let data = stored
            .and_then(|v| v.as_str().map(str::to_owned))
            .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
            .ok_or(ExtError::NotFound)?;
        Ok(SubtitleFile {
            file_name: format!("SubTranslate ({})", job.provider),
            format: subs::extension(&job.output_path),
            lang: candidate.lang,
            data,
        })
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        self.page_call(host, call).await
    }
}

fn main() {
    kinovna_plugin_sdk::run(SubTranslate::default());
}
