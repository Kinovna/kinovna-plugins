//! Language models behind one interface: Claude through the official Anthropic SDK and any
//! server with the OpenAI chat completions API (DeepSeek, Gemini, OpenAI, Ollama, LM Studio…).

mod anthropic;
mod openai;

use kinovna_plugin_sdk::{ExtResult, async_trait};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::settings::{Provider, Settings};

/// Tool offered to the model.
#[derive(Debug, Clone)]
pub struct ToolDef {
    pub name: &'static str,
    pub description: &'static str,
    /// JSON Schema of the input (object).
    pub schema: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub input: Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolOutput {
    pub id: String,
    pub name: String,
    pub content: String,
    #[serde(default)]
    pub is_error: bool,
}

/// The provider's own form of an assistant reply, replayed unchanged to the same provider and
/// model (Claude needs its thinking blocks back exactly as it wrote them).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Raw {
    pub provider: String,
    pub model: String,
    pub message: Value,
}

/// One entry of a conversation, independent of the provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum Turn {
    User {
        text: String,
    },
    Assistant {
        #[serde(default)]
        text: String,
        #[serde(default)]
        calls: Vec<ToolCall>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        raw: Option<Raw>,
    },
    Tools {
        results: Vec<ToolOutput>,
    },
    /// What happened outside the model (a confirmed action); the model reads it with the next
    /// user message, or in a message of its own when it continues by itself.
    Note {
        text: String,
    },
    /// The run failed or was stopped; sent to the model as its own (unfinished) reply so the
    /// conversation keeps alternating.
    Error {
        text: String,
    },
}

/// Why the model stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stop {
    /// Final answer.
    End,
    /// Wants the results of `calls`.
    Tools,
    /// Cut off (output limit) or declined: the text is what there is.
    Other(String),
}

#[derive(Debug, Clone)]
pub struct Reply {
    pub text: String,
    pub calls: Vec<ToolCall>,
    pub raw: Option<Raw>,
    pub stop: Stop,
}

#[async_trait]
pub trait Llm: Send + Sync {
    async fn complete(&self, system: &str, turns: &[Turn], tools: &[ToolDef]) -> ExtResult<Reply>;
}

pub fn from_settings(settings: &Settings) -> ExtResult<Box<dyn Llm>> {
    Ok(match settings.provider {
        Provider::Anthropic => Box::new(anthropic::Claude::new(settings)?),
        Provider::DeepSeek | Provider::Gemini | Provider::OpenAi => Box::new(openai::OpenAi::new(
            settings.provider_id(),
            &settings.url,
            &settings.key,
            &settings.model,
        )?),
    })
}

/// Notes are read together with the next user message: both APIs want user and assistant
/// turns to alternate. Returns the user text with the notes before it.
/// Asks the model to go on after a confirmed action. Part of the replayed history: changing it
/// changes earlier messages, which models with bound thinking blocks may reject.
const CONTINUE: &str = "Continue: check the result, then finish or propose the next step.";

/// Notes no user message followed, as a message of their own (`None` = there are none).
pub(crate) fn notes_alone(notes: &mut Vec<String>) -> Option<String> {
    (!notes.is_empty()).then(|| with_notes(notes, CONTINUE))
}

pub(crate) fn with_notes(notes: &mut Vec<String>, text: &str) -> String {
    if notes.is_empty() {
        return text.to_owned();
    }
    let mut out: String = notes
        .drain(..)
        .map(|n| format!("[Note from Kinovna: {n}]\n"))
        .collect();
    out.push_str(text);
    out
}
