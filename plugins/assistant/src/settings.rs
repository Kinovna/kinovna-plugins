//! Server settings: the AI provider, its key and model, what the assistant may see and do.

use kinovna_plugin_sdk::kit::{flag, section, spec};
use kinovna_plugin_sdk::{Host, SettingKind, SettingSpec};
use serde_json::json;

pub const PROVIDER: &str = "plugin.assistant.provider";
pub const ANTHROPIC_KEY: &str = "plugin.assistant.anthropic_key";
pub const ANTHROPIC_MODEL: &str = "plugin.assistant.anthropic_model";
pub const EFFORT: &str = "plugin.assistant.effort";
pub const OPENAI_URL: &str = "plugin.assistant.openai_url";
pub const OPENAI_KEY: &str = "plugin.assistant.openai_key";
pub const OPENAI_MODEL: &str = "plugin.assistant.openai_model";
pub const DEEPSEEK_KEY: &str = "plugin.assistant.deepseek_key";
pub const DEEPSEEK_MODEL: &str = "plugin.assistant.deepseek_model";
pub const SHARE_LOGS: &str = "plugin.assistant.share_logs";
pub const MAX_STEPS: &str = "plugin.assistant.max_steps";
pub const INSTRUCTIONS: &str = "plugin.assistant.instructions";

pub const DEFAULT_ANTHROPIC_MODEL: &str = "claude-opus-5-5";
pub const DEFAULT_OPENAI_URL: &str = "https://api.openai.com/v1";
pub const DEEPSEEK_URL: &str = "https://api.deepseek.com/v1";
pub const DEFAULT_DEEPSEEK_MODEL: &str = "deepseek-chat";
pub const DEFAULT_MAX_STEPS: u32 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Anthropic,
    /// Any server with the OpenAI chat completions API (OpenAI, Ollama, LM Studio, vLLM…).
    OpenAi,
    /// DeepSeek (its API is OpenAI-compatible).
    DeepSeek,
}

/// Settings for one run (read again for every run: changes apply without a restart).
#[derive(Debug, Clone)]
pub struct Settings {
    pub provider: Provider,
    pub anthropic_key: String,
    pub anthropic_model: String,
    pub effort: String,
    pub openai_url: String,
    pub openai_key: String,
    pub openai_model: String,
    pub deepseek_key: String,
    pub deepseek_model: String,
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
        let or = |value: String, default: &str| {
            if value.is_empty() {
                default.to_owned()
            } else {
                value
            }
        };
        Self {
            provider: match text(PROVIDER).await.as_str() {
                "openai" => Provider::OpenAi,
                "deepseek" => Provider::DeepSeek,
                _ => Provider::Anthropic,
            },
            anthropic_key: text(ANTHROPIC_KEY).await,
            anthropic_model: or(text(ANTHROPIC_MODEL).await, DEFAULT_ANTHROPIC_MODEL),
            effort: or(text(EFFORT).await, "medium"),
            openai_url: or(text(OPENAI_URL).await, DEFAULT_OPENAI_URL)
                .trim_end_matches('/')
                .to_owned(),
            openai_key: text(OPENAI_KEY).await,
            openai_model: text(OPENAI_MODEL).await,
            deepseek_key: text(DEEPSEEK_KEY).await,
            deepseek_model: or(text(DEEPSEEK_MODEL).await, DEFAULT_DEEPSEEK_MODEL),
            share_logs: get(SHARE_LOGS)
                .await
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            max_steps: get(MAX_STEPS)
                .await
                .and_then(|v| v.as_u64())
                .map_or(DEFAULT_MAX_STEPS, |v| v.clamp(1, 50) as u32),
            instructions: text(INSTRUCTIONS).await,
        }
    }

    /// What is missing before the assistant can answer (`None` = ready).
    pub fn missing(&self) -> Option<&'static str> {
        match self.provider {
            Provider::Anthropic if self.anthropic_key.is_empty() => Some("anthropic_key"),
            Provider::OpenAi if self.openai_model.is_empty() => Some("openai_model"),
            Provider::DeepSeek if self.deepseek_key.is_empty() => Some("deepseek_key"),
            _ => None,
        }
    }

    pub fn model(&self) -> &str {
        match self.provider {
            Provider::Anthropic => &self.anthropic_model,
            Provider::OpenAi => &self.openai_model,
            Provider::DeepSeek => &self.deepseek_model,
        }
    }

    pub fn provider_id(&self) -> &'static str {
        match self.provider {
            Provider::Anthropic => "anthropic",
            Provider::OpenAi => "openai",
            Provider::DeepSeek => "deepseek",
        }
    }
}

pub fn server() -> Vec<SettingSpec> {
    vec![
        section(
            spec(
                PROVIDER,
                "AI provider",
                "Claude (Anthropic API) gives the best answers. DeepSeek is much cheaper. \"OpenAI-compatible\" works with OpenAI and local servers such as Ollama or LM Studio; local models need tool calling support.",
                SettingKind::Enum {
                    values: vec!["anthropic".into(), "deepseek".into(), "openai".into()],
                    labels: vec![
                        "Claude (Anthropic)".into(),
                        "DeepSeek".into(),
                        "OpenAI-compatible".into(),
                    ],
                },
                json!("anthropic"),
                false,
            ),
            "Model",
            "Which AI answers. Questions, logs and server state you let the assistant read are sent to this provider.",
        ),
        spec(
            ANTHROPIC_KEY,
            "Anthropic API key",
            "Key from console.anthropic.com (sk-ant-…). Stored encrypted.",
            SettingKind::String { max_len: Some(300) },
            json!(""),
            true,
        ),
        spec(
            ANTHROPIC_MODEL,
            "Claude model",
            "Model ID, e.g. claude-opus-5-5 (default, best answers), claude-sonnet-5-5 or claude-haiku-5-5 (cheaper).",
            SettingKind::String { max_len: Some(100) },
            json!(DEFAULT_ANTHROPIC_MODEL),
            false,
        ),
        spec(
            EFFORT,
            "Thoroughness",
            "How hard Claude thinks before answering. Higher is slower and costs more.",
            SettingKind::Enum {
                values: vec!["low".into(), "medium".into(), "high".into()],
                labels: vec!["Low".into(), "Medium".into(), "High".into()],
            },
            json!("medium"),
            false,
        ),
        spec(
            DEEPSEEK_KEY,
            "DeepSeek API key",
            "Key from platform.deepseek.com (sk-…). Stored encrypted.",
            SettingKind::String { max_len: Some(300) },
            json!(""),
            true,
        ),
        spec(
            DEEPSEEK_MODEL,
            "DeepSeek model",
            "deepseek-chat (default, supports tools).",
            SettingKind::String { max_len: Some(100) },
            json!(DEFAULT_DEEPSEEK_MODEL),
            false,
        ),
        spec(
            OPENAI_URL,
            "OpenAI-compatible address",
            "Base address of the API with /v1, e.g. https://api.openai.com/v1 or http://localhost:11434/v1 (Ollama).",
            SettingKind::Url { allow_empty: true },
            json!(DEFAULT_OPENAI_URL),
            false,
        ),
        spec(
            OPENAI_KEY,
            "OpenAI-compatible API key",
            "Empty for local servers without a key. Stored encrypted.",
            SettingKind::String { max_len: Some(300) },
            json!(""),
            true,
        ),
        spec(
            OPENAI_MODEL,
            "OpenAI-compatible model",
            "Model name, e.g. gpt-5 or qwen3:32b.",
            SettingKind::String { max_len: Some(100) },
            json!(""),
            false,
        ),
        section(
            flag(
                SHARE_LOGS,
                "Let the assistant read server logs",
                "Logs help most with diagnosis. Tokens, passwords and keys are removed before they leave the server, but file paths, titles and user names stay.",
                true,
            ),
            "Access",
            "The assistant always acts with the permissions of the user who asks: it sees only what they can see. Changes (running a task, retrying a job, restarting a plugin) run only after the user confirms them.",
        ),
        spec(
            MAX_STEPS,
            "Most tool calls per answer",
            "Limit of lookups (logs, tasks, documentation…) the assistant may make for one question.",
            SettingKind::Integer { min: 1, max: 50 },
            json!(DEFAULT_MAX_STEPS),
            false,
        ),
        spec(
            INSTRUCTIONS,
            "Extra instructions",
            "Added to the assistant's instructions, e.g. facts about this server (hardware, storage, who the users are).",
            SettingKind::String { max_len: Some(4000) },
            json!(""),
            false,
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(provider: Provider) -> Settings {
        Settings {
            provider,
            anthropic_key: String::new(),
            anthropic_model: DEFAULT_ANTHROPIC_MODEL.into(),
            effort: "medium".into(),
            openai_url: DEFAULT_OPENAI_URL.into(),
            openai_key: String::new(),
            openai_model: String::new(),
            deepseek_key: String::new(),
            deepseek_model: DEFAULT_DEEPSEEK_MODEL.into(),
            share_logs: true,
            max_steps: DEFAULT_MAX_STEPS,
            instructions: String::new(),
        }
    }

    #[test]
    fn each_provider_needs_its_own_key_or_model() {
        assert_eq!(base(Provider::Anthropic).missing(), Some("anthropic_key"));
        assert_eq!(base(Provider::DeepSeek).missing(), Some("deepseek_key"));
        assert_eq!(base(Provider::OpenAi).missing(), Some("openai_model"));
        let mut s = base(Provider::DeepSeek);
        s.deepseek_key = "sk-x".into();
        assert_eq!(s.missing(), None);
        assert_eq!(s.model(), "deepseek-chat");
        assert_eq!(s.provider_id(), "deepseek");
    }

    #[test]
    fn settings_offer_all_providers() {
        let provider = server().into_iter().find(|s| s.key == PROVIDER).unwrap();
        let SettingKind::Enum { values, .. } = provider.kind else { panic!() };
        assert_eq!(values, ["anthropic", "deepseek", "openai"]);
    }
}
