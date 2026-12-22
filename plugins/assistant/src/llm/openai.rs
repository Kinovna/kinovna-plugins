//! Servers with the OpenAI chat completions API (DeepSeek, Gemini, OpenAI, Ollama, LM Studio…).
//! The model's own tool calls are stored and sent back unchanged (with extra fields such as
//! Gemini's thought signatures, without which Gemini rejects the next request).

use std::time::Duration;

use kinovna_plugin_sdk::{ExtError, ExtResult, async_trait};
use serde_json::{Value, json};

use super::{Llm, Raw, Reply, Stop, ToolCall, ToolDef, Turn, notes_alone, with_notes};

pub struct OpenAi {
    http: reqwest::Client,
    /// Provider id stored with the replies (`deepseek`, `gemini`, `openai`).
    provider: &'static str,
    url: String,
    key: String,
    model: String,
}

impl OpenAi {
    /// `base_url` with `/v1`, e.g. `https://api.deepseek.com/v1`.
    pub fn new(provider: &'static str, base_url: &str, key: &str, model: &str) -> ExtResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| ExtError::Other(e.to_string()))?;
        Ok(Self {
            http,
            provider,
            url: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            key: key.to_owned(),
            model: model.to_owned(),
        })
    }
}

/// `provider` and `model` of the current run: stored tool calls of the same model are sent back as
/// they came.
fn messages(system: &str, turns: &[Turn], provider: &str, model: &str) -> Vec<Value> {
    let mut out = vec![json!({ "role": "system", "content": system })];
    let mut notes = Vec::new();
    for turn in turns {
        if let Turn::Assistant { .. } | Turn::Error { .. } = turn
            && let Some(text) = notes_alone(&mut notes)
        {
            out.push(json!({ "role": "user", "content": text }));
        }
        match turn {
            Turn::Note { text } => notes.push(text.clone()),
            Turn::Error { text } => {
                out.push(
                    json!({ "role": "assistant", "content": format!("[Unfinished: {text}]") }),
                );
            }
            Turn::User { text } => {
                out.push(json!({ "role": "user", "content": with_notes(&mut notes, text) }));
            }
            Turn::Assistant { text, calls, raw } => {
                let mut message = json!({ "role": "assistant", "content": text });
                let own = raw
                    .as_ref()
                    .filter(|r| r.provider == provider && r.model == model)
                    .and_then(|r| r.message.get("tool_calls"))
                    .filter(|c| c.as_array().is_some_and(|c| c.len() == calls.len()));
                if let Some(own) = own {
                    message["tool_calls"] = own.clone();
                } else if !calls.is_empty() {
                    message["tool_calls"] = calls
                        .iter()
                        .map(|c| {
                            json!({
                                "id": c.id,
                                "type": "function",
                                "function": { "name": c.name, "arguments": c.input.to_string() },
                            })
                        })
                        .collect();
                }
                out.push(message);
            }
            Turn::Tools { results } => {
                for r in results {
                    let content = if r.is_error {
                        format!("Error: {}", r.content)
                    } else {
                        r.content.clone()
                    };
                    out.push(json!({ "role": "tool", "tool_call_id": r.id, "content": content }));
                }
            }
        }
    }
    if let Some(text) = notes_alone(&mut notes) {
        out.push(json!({ "role": "user", "content": text }));
    }
    out
}

fn parse(body: &Value, provider: &str, model: &str) -> ExtResult<Reply> {
    let choice = body
        .pointer("/choices/0")
        .ok_or_else(|| ExtError::Other(format!("unexpected response: {body}")))?;
    let message = &choice["message"];
    let text = message["content"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .to_owned();
    let calls: Vec<ToolCall> = message["tool_calls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    let args = &c["function"]["arguments"];
                    let input = match args {
                        Value::String(s) => serde_json::from_str(s).unwrap_or(json!({})),
                        Value::Object(_) => args.clone(),
                        _ => json!({}),
                    };
                    ToolCall {
                        id: c["id"]
                            .as_str()
                            .map_or_else(|| format!("call_{i}"), str::to_owned),
                        name: c["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        input,
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let stop = match choice["finish_reason"].as_str() {
        _ if !calls.is_empty() => Stop::Tools,
        Some("stop") | None => Stop::End,
        Some(other) => Stop::Other(other.to_owned()),
    };
    let raw = (!calls.is_empty()).then(|| Raw {
        provider: provider.to_owned(),
        model: model.to_owned(),
        message: json!({ "tool_calls": message["tool_calls"] }),
    });
    Ok(Reply {
        text,
        calls,
        raw,
        stop,
    })
}

#[async_trait]
impl Llm for OpenAi {
    async fn complete(&self, system: &str, turns: &[Turn], tools: &[ToolDef]) -> ExtResult<Reply> {
        let tools: Vec<Value> = tools
            .iter()
            .map(|t| {
                json!({
                    "type": "function",
                    "function": { "name": t.name, "description": t.description, "parameters": t.schema },
                })
            })
            .collect();
        let mut request = self.http.post(&self.url).json(&json!({
            "model": self.model,
            "messages": messages(system, turns, self.provider, &self.model),
            "tools": tools,
        }));
        if !self.key.is_empty() {
            request = request.bearer_auth(&self.key);
        }
        let response = request
            .send()
            .await
            .map_err(|e| ExtError::Unavailable(format!("{}: {e}", self.url)))?;
        let status = response.status();
        let body: Value = response
            .json()
            .await
            .map_err(|e| ExtError::Unavailable(format!("invalid response: {e}")))?;
        if !status.is_success() {
            let detail = body
                .pointer("/error/message")
                .and_then(Value::as_str)
                .map_or_else(|| body.to_string(), str::to_owned);
            return Err(if status.as_u16() == 401 {
                ExtError::Unauthorized(detail)
            } else {
                ExtError::Unavailable(format!("{status}: {detail}"))
            });
        }
        parse(&body, self.provider, &self.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ToolOutput;

    #[test]
    fn conversation_with_tools_and_notes() {
        let turns = vec![
            Turn::User {
                text: "why?".into(),
            },
            Turn::Assistant {
                text: String::new(),
                calls: vec![ToolCall {
                    id: "c1".into(),
                    name: "get_logs".into(),
                    input: json!({ "level": "error" }),
                }],
                raw: None,
            },
            Turn::Tools {
                results: vec![ToolOutput {
                    id: "c1".into(),
                    name: "get_logs".into(),
                    content: "[]".into(),
                    is_error: false,
                }],
            },
            Turn::Assistant {
                text: "No errors.".into(),
                calls: vec![],
                raw: None,
            },
            Turn::Note {
                text: "task ran".into(),
            },
            Turn::User {
                text: "and now?".into(),
            },
        ];
        let m = messages("sys", &turns, "openai", "m");
        assert_eq!(m.len(), 6);
        assert_eq!(
            m[2]["tool_calls"][0]["function"]["arguments"],
            "{\"level\":\"error\"}"
        );
        assert_eq!(m[3]["role"], "tool");
        assert!(
            m[5]["content"]
                .as_str()
                .unwrap()
                .starts_with("[Note from Kinovna: task ran]")
        );
    }

    #[test]
    fn a_note_without_a_question_becomes_its_own_message() {
        let note = Turn::Note {
            text: "task ran".into(),
        };
        let reply = Turn::Assistant {
            text: "Checked.".into(),
            calls: vec![],
            raw: None,
        };
        let before = messages("sys", std::slice::from_ref(&note), "openai", "m");
        assert_eq!(before.len(), 2);
        assert!(before[1]["content"].as_str().unwrap().contains("Continue"));
        // the history only grows: the same message stays once the model answered
        let after = messages("sys", &[note, reply], "openai", "m");
        assert_eq!(after[..2], before[..]);
        assert_eq!(after[2]["role"], "assistant");
    }

    #[test]
    fn parses_tool_calls_with_string_arguments() {
        let body = json!({ "choices": [{ "finish_reason": "tool_calls", "message": {
            "content": null,
            "tool_calls": [{ "id": "x", "function": { "name": "search_docs", "arguments": "{\"query\":\"hls\"}" } }]
        }}]});
        let reply = parse(&body, "openai", "m").unwrap();
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls[0].input["query"], "hls");
    }

    #[test]
    fn gemini_thought_signatures_go_back_unchanged() {
        let body = json!({ "choices": [{ "finish_reason": "tool_calls", "message": {
            "content": "",
            "tool_calls": [{ "id": "g1", "type": "function",
                "function": { "name": "get_logs", "arguments": "{}" },
                "extra_content": { "google": { "thought_signature": "sig==" } } }]
        }}]});
        let reply = parse(&body, "gemini", "gemini-4-hydrogen").unwrap();
        let turn = Turn::Assistant {
            text: reply.text,
            calls: reply.calls,
            raw: reply.raw,
        };
        let same = messages(
            "s",
            std::slice::from_ref(&turn),
            "gemini",
            "gemini-4-hydrogen",
        );
        assert_eq!(
            same[1]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
            "sig=="
        );
        // another model gets the plain calls
        let other = messages("s", &[turn], "deepseek", "deepseek-chat");
        assert!(other[1]["tool_calls"][0].get("extra_content").is_none());
        assert_eq!(other[1]["tool_calls"][0]["id"], "g1");
    }
}
