//! Server settings: a provider select and, under it, only the fields of the chosen provider
//! (key, model, address); then what the assistant may see and do.

use kinovna_plugin_sdk::kit::{flag, section, spec, visible_if};
use kinovna_plugin_sdk::{Host, SettingKind, SettingSpec};
use serde_json::json;

pub const PROVIDER: &str = "plugin.assistant.provider";
pub const ANTHROPIC_KEY: &str = "plugin.assistant.anthropic_key";
pub const ANTHROPIC_MODEL: &str = "plugin.assistant.anthropic_model";
pub const EFFORT: &str = "plugin.assistant.effort";
pub const DEEPSEEK_KEY: &str = "plugin.assistant.deepseek_key";
pub const DEEPSEEK_MODEL: &str = "plugin.assistant.deepseek_model";
pub const GEMINI_KEY: &str = "plugin.assistant.gemini_key";
pub const GEMINI_MODEL: &str = "plugin.assistant.gemini_model";
pub const OPENAI_URL: &str = "plugin.assistant.openai_url";
pub const OPENAI_KEY: &str = "plugin.assistant.openai_key";
pub const OPENAI_MODEL: &str = "plugin.assistant.openai_model";
pub const SHARE_LOGS: &str = "plugin.assistant.share_logs";
pub const MAX_STEPS: &str = "plugin.assistant.max_steps";
pub const INSTRUCTIONS: &str = "plugin.assistant.instructions";

pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-opus-5-5";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-chat";
pub const DEEPSEEK_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_GEMINI_MODEL: &str = "gemini-4-hydrogen";
pub const GEMINI_URL: &str = "https://generativelanguage.googleapis.com/v1beta/openai";
pub const DEFAULT_OPENAI_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MAX_STEPS: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    /// DeepSeek (its API is OpenAI-compatible).
    DeepSeek,
    /// Google Gemini through its OpenAI-compatible endpoint.
    Gemini,
    /// Any server with the OpenAI chat completions API (OpenAI, Ollama, LM Studio, vLLM…).
    OpenAi,
}

impl Provider {
    fn parse(value: &str) -> Self {
        match value {
            "deepseek" => Self::DeepSeek,
            "gemini" => Self::Gemini,
            "openai" => Self::OpenAi,
            _ => Self::Anthropic,
        }
    }
}

/// Settings for one run (read again for every run: changes apply without a restart).
/// `key`, `model` and `url` are those of the chosen provider.
#[derive(Debug, Clone)]
pub struct Settings {
    pub provider: Provider,
    pub key: String,
    pub model: String,
    /// Address of the OpenAI-compatible API (DeepSeek, Gemini, OpenAI-compatible).
    pub url: String,
    pub effort: String,
    pub share_logs: bool,
    pub max_steps: u32,
    pub instructions: String,
}

impl Settings {
    pub async fn load(host: &Host) -> Self {
        let get = async |key: &str| host.setting(key).await.ok().flatten();
        let text = async |key: &str| {
            get(key)
                .await
                .and_then(|v| v.as_str().map(|s| s.trim().to_owned()))
                .unwrap_or_default()
        };
        let provider = Provider::parse(&text(PROVIDER).await);
        let (key, model, url) = match provider {
            Provider::Anthropic => (
                text(ANTHROPIC_KEY).await,
                text(ANTHROPIC_MODEL).await,
                String::new(),
            ),
            Provider::DeepSeek => (
                text(DEEPSEEK_KEY).await,
                text(DEEPSEEK_MODEL).await,
                String::new(),
            ),
            Provider::Gemini => (
                text(GEMINI_KEY).await,
                text(GEMINI_MODEL).await,
                String::new(),
            ),
            Provider::OpenAi => (
                text(OPENAI_KEY).await,
                text(OPENAI_MODEL).await,
                text(OPENAI_URL).await,
            ),
        };
        Self::new(provider, key, model, url)
            .effort(text(EFFORT).await)
            .limits(
                get(SHARE_LOGS)
                    .await
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true),
                get(MAX_STEPS).await.and_then(|v| v.as_u64()),
                text(INSTRUCTIONS).await,
            )
    }

    /// Provider settings with defaults filled in (empty model or address = the provider's default).
    pub fn new(provider: Provider, key: String, model: String, url: String) -> Self {
        let model = match (provider, model.is_empty()) {
            (Provider::Anthropic, true) => DEFAULT_ANTHROPIC_MODEL.to_owned(),
            (Provider::DeepSeek, true) => DEFAULT_DEEPSEEK_MODEL.to_owned(),
            (Provider::Gemini, true) => DEFAULT_GEMINI_MODEL.to_owned(),
            _ => model,
        };
        let url = match provider {
            Provider::Anthropic => String::new(),
            Provider::DeepSeek => DEEPSEEK_URL.to_owned(),
            Provider::Gemini => GEMINI_URL.to_owned(),
            Provider::OpenAi if url.is_empty() => DEFAULT_OPENAI_URL.to_owned(),
            Provider::OpenAi => url.trim_end_matches('/').to_owned(),
        };
        Self {
            provider,
            key,
            model,
            url,
            effort: "medium".into(),
            share_logs: true,
            max_steps: DEFAULT_MAX_STEPS,
            instructions: String::new(),
        }
    }

    fn effort(mut self, effort: String) -> Self {
        if !effort.is_empty() {
            self.effort = effort;
        }
        self
    }

    fn limits(mut self, share_logs: bool, max_steps: Option<u64>, instructions: String) -> Self {
        self.share_logs = share_logs;
        self.max_steps = max_steps.map_or(DEFAULT_MAX_STEPS, |v| v.clamp(1, 50) as u32);
        self.instructions = instructions;
        self
    }

    /// What is missing before the assistant can answer (`None` = ready). A local
    /// OpenAI-compatible server (Ollama…) needs no key, but always a model.
    pub fn missing(&self) -> Option<&'static str> {
        match self.provider {
            Provider::OpenAi if self.model.is_empty() => Some("model"),
            Provider::Anthropic | Provider::DeepSeek | Provider::Gemini if self.key.is_empty() => {
                Some("API key")
            }
            _ => None,
        }
    }

    pub fn model(&self) -> &str {
        &self.model
    }

    pub fn provider_id(&self) -> &'static str {
        match self.provider {
            Provider::Anthropic => "anthropic",
            Provider::DeepSeek => "deepseek",
            Provider::Gemini => "gemini",
            Provider::OpenAi => "openai",
        }
    }
}

/// The field is shown only for the given provider.
fn only(provider: &str, field: SettingSpec) -> SettingSpec {
    visible_if(field, PROVIDER, &[provider])
}

fn text(key: &str, title: &str, description: &str, default: &str, secret: bool) -> SettingSpec {
    spec(
        key,
        title,
        description,
        SettingKind::String { max_len: Some(300) },
        json!(default),
        secret,
    )
}

pub fn server() -> Vec<SettingSpec> {
    vec![
        section(
            spec(
                PROVIDER,
                "Provider",
                "Claude gives the best answers, DeepSeek is much cheaper, Gemini is Google's model, OpenAI-compatible = OpenAI or a local server (Ollama, LM Studio).",
                SettingKind::Enum {
                    values: vec![
                        "anthropic".into(),
                        "deepseek".into(),
                        "gemini".into(),
                        "openai".into(),
                    ],
                    labels: vec![
                        "Claude (Anthropic)".into(),
                        "DeepSeek".into(),
                        "Google Gemini".into(),
                        "OpenAI-compatible".into(),
                    ],
                },
                json!("anthropic"),
                false,
            ),
            "AI model",
            "Questions and what the assistant looks up go to this provider.",
        ),
        // Claude
        only(
            "anthropic",
            text(
                ANTHROPIC_KEY,
                "API key",
                "From console.anthropic.com (sk-ant-…). Stored encrypted.",
                "",
                true,
            ),
        ),
        only(
            "anthropic",
            text(
                ANTHROPIC_MODEL,
                "Model",
                "claude-opus-5-5 (best), claude-sonnet-5-5 or claude-haiku-5-5 (cheaper, faster).",
                DEFAULT_ANTHROPIC_MODEL,
                false,
            ),
        ),
        only(
            "anthropic",
            spec(
                EFFORT,
                "Thoroughness",
                "Higher thinks longer and costs more.",
                SettingKind::Enum {
                    values: vec!["low".into(), "medium".into(), "high".into()],
                    labels: vec!["Low".into(), "Medium".into(), "High".into()],
                },
                json!("medium"),
                false,
            ),
        ),
        // DeepSeek
        only(
            "deepseek",
            text(
                DEEPSEEK_KEY,
                "API key",
                "From platform.deepseek.com (sk-…). Stored encrypted.",
                "",
                true,
            ),
        ),
        only(
            "deepseek",
            text(
                DEEPSEEK_MODEL,
                "Model",
                "deepseek-chat (default).",
                DEFAULT_DEEPSEEK_MODEL,
                false,
            ),
        ),
        // Gemini
        only(
            "gemini",
            text(
                GEMINI_KEY,
                "API key",
                "From aistudio.google.com (Get API key). Stored encrypted.",
                "",
                true,
            ),
        ),
        only(
            "gemini",
            text(
                GEMINI_MODEL,
                "Model",
                "gemini-4-hydrogen (default, best) or gemini-3.8-flash (cheaper, faster).",
                DEFAULT_GEMINI_MODEL,
                false,
            ),
        ),
        // OpenAI-compatible
        only(
            "openai",
            spec(
                OPENAI_URL,
                "Server address",
                "With /v1, e.g. http://localhost:11434/v1 for Ollama. Empty = OpenAI.",
                SettingKind::Url { allow_empty: true },
                json!(""),
                false,
            ),
        ),
        only(
            "openai",
            text(
                OPENAI_KEY,
                "API key",
                "Not needed for a local server. Stored encrypted.",
                "",
                true,
            ),
        ),
        only(
            "openai",
            text(
                OPENAI_MODEL,
                "Model",
                "e.g. gpt-5 or qwen3:32b; the model must support tool calling.",
                "",
                false,
            ),
        ),
        section(
            flag(
                SHARE_LOGS,
                "Read server logs",
                "Helps most with diagnosis. Tokens, passwords and keys are removed first; file paths, titles and user names stay.",
                true,
            ),
            "What the assistant may do",
            "It always acts with the permissions of the user who asks. Changes (run a task, retry a job, restart a plugin) run only after the user confirms them.",
        ),
        spec(
            MAX_STEPS,
            "Lookups per answer",
            "Most logs, tasks or documentation lookups for one question.",
            SettingKind::Integer { min: 1, max: 50 },
            json!(DEFAULT_MAX_STEPS),
            false,
        ),
        spec(
            INSTRUCTIONS,
            "Notes about this server",
            "Optional, added to the assistant's instructions: hardware, storage, who the users are…",
            SettingKind::String {
                max_len: Some(4000),
            },
            json!(""),
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(provider: Provider, key: &str, model: &str, url: &str) -> Settings {
        Settings::new(provider, key.into(), model.into(), url.into())
    }

    #[test]
    fn defaults_follow_the_provider() {
        let s = of(Provider::DeepSeek, "sk-x", "", "");
        assert_eq!((s.model(), s.url.as_str()), ("deepseek-chat", DEEPSEEK_URL));
        assert_eq!(
            of(Provider::Anthropic, "k", "", "").model(),
            "claude-opus-5-5"
        );
        let s = of(
            Provider::OpenAi,
            "",
            "qwen3:32b",
            "http://localhost:11434/v1/",
        );
        assert_eq!(
            (s.model(), s.url.as_str()),
            ("qwen3:32b", "http://localhost:11434/v1")
        );
        assert_eq!(of(Provider::OpenAi, "", "m", "").url, DEFAULT_OPENAI_URL);
        let s = of(Provider::Gemini, "k", "", "");
        assert_eq!(
            (s.model(), s.url.as_str()),
            ("gemini-4-hydrogen", GEMINI_URL)
        );
        assert_eq!(of(Provider::Gemini, "", "", "").missing(), Some("API key"));
    }

    #[test]
    fn what_each_provider_needs() {
        assert_eq!(
            of(Provider::Anthropic, "", "", "").missing(),
            Some("API key")
        );
        assert_eq!(
            of(Provider::DeepSeek, "", "", "").missing(),
            Some("API key")
        );
        assert_eq!(of(Provider::OpenAi, "", "", "").missing(), Some("model"));
        assert_eq!(of(Provider::OpenAi, "", "llama", "").missing(), None);
        assert_eq!(of(Provider::DeepSeek, "sk", "", "").missing(), None);
    }

    #[test]
    fn provider_fields_show_only_for_their_provider() {
        let specs = server();
        let shown = |provider: &str| {
            specs
                .iter()
                .filter(|s| {
                    s.visible_if
                        .as_ref()
                        .is_none_or(|c| c.key == PROVIDER && c.values == [provider])
                })
                .count()
        };
        // provider + 3 shared fields + its own fields
        assert_eq!(shown("anthropic"), 4 + 3);
        assert_eq!(shown("deepseek"), 4 + 2);
        assert_eq!(shown("gemini"), 4 + 2);
        assert_eq!(shown("openai"), 4 + 3);
    }
}
