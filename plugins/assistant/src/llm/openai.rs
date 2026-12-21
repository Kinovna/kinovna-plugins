//! Servers with the OpenAI chat completions API (DeepSeek, OpenAI, Ollama, LM Studio, vLLM…).

use std::time::Duration;

use kinovna_plugin_sdk::{ExtError, ExtResult, async_trait};
use serde_json::{Value, json};

use super::{Llm, Reply, Stop, ToolCall, ToolDef, Turn, with_notes};

pub struct OpenAi {
    http: reqwest::Client,
    url: String,
    key: String,
    model: String,
}

impl OpenAi {
    /// `base_url` with `/v1`, e.g. `https://api.deepseek.com/v1`.
    pub fn new(base_url: &str, key: &str, model: &str) -> ExtResult<Self> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(600))
            .build()
            .map_err(|e| ExtError::Other(e.to_string()))?;
        Ok(Self {
            http,
            url: format!("{}/chat/completions", base_url.trim_end_matches('/')),
            key: key.to_owned(),
            model: model.to_owned(),
        })
    }
}

fn messages(system: &str, turns: &[Turn]) -> Vec<Value> {
    let mut out = vec![json!({ "role": "system", "content": system })];
    let mut notes = Vec::new();
    for turn in turns {
        match turn {
            Turn::Note { text } => notes.push(text.clone()),
            Turn::Error { text } => {
                out.push(json!({ "role": "assistant", "content": format!("[Unfinished: {text}]") }));
            }
            Turn::User { text } => {
                out.push(json!({ "role": "user", "content": with_notes(&mut notes, text) }));
            }
            Turn::Assistant { text, calls, .. } => {
                let mut message = json!({ "role": "assistant", "content": text });
                if !calls.is_empty() {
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
    out
}

fn parse(body: &Value) -> ExtResult<Reply> {
    let choice = body
        .pointer("/choices/0")
        .ok_or_else(|| ExtError::Other(format!("unexpected response: {body}")))?;
    let message = &choice["message"];
    let text = message["content"].as_str().unwrap_or_default().trim().to_owned();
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
                        name: c["function"]["name"].as_str().unwrap_or_default().to_owned(),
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
    Ok(Reply {
        text,
        calls,
        raw: None,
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
            "messages": messages(system, turns),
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
        parse(&body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::ToolOutput;

    #[test]
    fn conversation_with_tools_and_notes() {
        let turns = vec![
            Turn::User { text: "why?".into() },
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
            Turn::Assistant { text: "No errors.".into(), calls: vec![], raw: None },
            Turn::Note { text: "task ran".into() },
            Turn::User { text: "and now?".into() },
        ];
        let m = messages("sys", &turns);
        assert_eq!(m.len(), 6);
        assert_eq!(m[2]["tool_calls"][0]["function"]["arguments"], "{\"level\":\"error\"}");
        assert_eq!(m[3]["role"], "tool");
        assert!(m[5]["content"].as_str().unwrap().starts_with("[Note from Kinovna: task ran]"));
    }

    #[test]
    fn parses_tool_calls_with_string_arguments() {
        let body = json!({ "choices": [{ "finish_reason": "tool_calls", "message": {
            "content": null,
            "tool_calls": [{ "id": "x", "function": { "name": "search_docs", "arguments": "{\"query\":\"hls\"}" } }]
        }}]});
        let reply = parse(&body).unwrap();
        assert_eq!(reply.stop, Stop::Tools);
        assert_eq!(reply.calls[0].input["query"], "hls");
    }
}
