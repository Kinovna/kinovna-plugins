//! Plugin settings: the server (SubTranslate address and limits) and every user (their token and defaults).

use kinovna_plugin_sdk::kit::{section, spec};
use kinovna_plugin_sdk::{Host, SettingKind, SettingSpec};
use serde_json::json;

use crate::api::{DEFAULT_BASE_URL, PROVIDERS};
use crate::subs::{MAX_PROMPT, TARGETS};

pub const BASE_URL: &str = "plugin.svsub.base_url";
pub const MAX_UPLOAD: &str = "plugin.svsub.max_upload_bytes";
pub const MAX_CONCURRENT: &str = "plugin.svsub.max_concurrent";
pub const KEEP_DAYS: &str = "plugin.svsub.keep_days";

pub const TOKEN: &str = "plugin.svsub.token";
pub const PROVIDER: &str = "plugin.svsub.provider";
pub const TARGET: &str = "plugin.svsub.target_lang";
pub const PROMPT: &str = "plugin.svsub.system_prompt";

/// The server has a default request body limit of 512 KB: larger files are skipped beforehand.
pub const DEFAULT_MAX_UPLOAD: usize = 450_000;
/// Max. concurrent jobs per token (API recommendation).
pub const DEFAULT_MAX_CONCURRENT: u32 = 3;
pub const DEFAULT_KEEP_DAYS: i64 = 30;

/// Server settings read for one worker round.
pub struct Settings {
    pub base_url: String,
    pub max_upload: usize,
    pub max_concurrent: u32,
    pub keep_days: i64,
}

impl Settings {
    pub async fn load(host: &Host) -> Self {
        let str_of = |v: Option<serde_json::Value>| v.and_then(|v| v.as_str().map(str::to_owned));
        let int_of = |v: Option<serde_json::Value>| v.and_then(|v| v.as_i64());
        let base_url = str_of(host.setting(BASE_URL).await.ok().flatten())
            .map(|u| u.trim().trim_end_matches('/').to_owned())
            .filter(|u| u.starts_with("http"))
            .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned());
        Self {
            base_url,
            max_upload: int_of(host.setting(MAX_UPLOAD).await.ok().flatten())
                .filter(|v| *v > 0)
                .map_or(DEFAULT_MAX_UPLOAD, |v| v as usize),
            max_concurrent: int_of(host.setting(MAX_CONCURRENT).await.ok().flatten())
                .filter(|v| *v > 0)
                .map_or(DEFAULT_MAX_CONCURRENT, |v| v as u32),
            keep_days: int_of(host.setting(KEEP_DAYS).await.ok().flatten())
                .filter(|v| *v > 0)
                .unwrap_or(DEFAULT_KEEP_DAYS),
        }
    }
}

fn provider_kind() -> SettingKind {
    SettingKind::Enum {
        values: PROVIDERS.iter().map(|p| (*p).to_owned()).collect(),
        labels: vec![
            "Gemini".into(),
            "OpenAI".into(),
            "Anthropic".into(),
            "DeepSeek".into(),
        ],
    }
}

fn target_kind() -> SettingKind {
    SettingKind::Enum {
        values: TARGETS.iter().map(|(c, _)| (*c).to_owned()).collect(),
        labels: TARGETS.iter().map(|(_, n)| n[2].to_owned()).collect(),
    }
}

pub fn server() -> Vec<SettingSpec> {
    vec![
        spec(
            BASE_URL,
            "SubTranslate address",
            "Address of the SubTranslate server without a trailing slash.",
            SettingKind::Url { allow_empty: false },
            json!(DEFAULT_BASE_URL),
            false,
        ),
        spec(
            MAX_UPLOAD,
            "Largest subtitle file (bytes)",
            "Larger files are skipped beforehand. The svsub.net server accepts request bodies up to 512 KB by default.",
            SettingKind::Integer {
                min: 10_000,
                max: 5_000_000,
            },
            json!(DEFAULT_MAX_UPLOAD),
            false,
        ),
        spec(
            MAX_CONCURRENT,
            "Concurrent translations per user",
            "SubTranslate recommends at most 3 jobs at once per token; more only hits the AI provider's rate limit.",
            SettingKind::Integer { min: 1, max: 10 },
            json!(DEFAULT_MAX_CONCURRENT),
            false,
        ),
        spec(
            KEEP_DAYS,
            "Keep finished jobs (days)",
            "The task \"Clean up subtitle translations\" removes finished and failed jobs older than this from the queue.",
            SettingKind::Integer { min: 1, max: 3650 },
            json!(DEFAULT_KEEP_DAYS),
            false,
        ),
    ]
}

pub fn user() -> Vec<SettingSpec> {
    vec![
        section(
            spec(
                TOKEN,
                "API token",
                "Personal token from svsub.net → API (svs_…). Translations run on your AI key saved in svsub.net → Settings. Stored encrypted; use \"Test\" to check it.",
                SettingKind::String { max_len: Some(200) },
                json!(""),
                true,
            ),
            "SubTranslate account",
            "Create an account on svsub.net, save the API key of an AI provider there (Settings) and create a token (API).",
        ),
        section(
            spec(
                PROVIDER,
                "AI provider",
                "Default provider in the translation form; you need its key saved on svsub.net.",
                provider_kind(),
                json!("gemini"),
                false,
            ),
            "Defaults",
            "Preselected values of the \"Translate subtitles\" form on a title.",
        ),
        spec(
            TARGET,
            "Target language",
            "Language the subtitles are translated into.",
            target_kind(),
            json!("cs"),
            false,
        ),
        spec(
            PROMPT,
            "Translation instructions",
            "Optional, e.g. \"The characters use informal speech. Do not translate names.\" Empty = the general prompt from the svsub.net settings.",
            SettingKind::String {
                max_len: Some(MAX_PROMPT),
            },
            json!(""),
            false,
        ),
    ]
}
