//! Claude through the official Anthropic SDK (beta Messages API for server-side fallbacks).

use std::time::Duration;

use anthropic::Client;
use anthropic::types::beta::messages::{
    BetaContentBlock, BetaContentBlockParam, BetaEffortLevel, BetaFallbacksParam, BetaMessage,
    BetaMessageParam, BetaOutputConfig, BetaStopReason, BetaTextBlockParam,
    BetaThinkingConfigAdaptive, BetaTool, BetaToolInputSchema, BetaToolResultBlockParam,
    BetaToolUseBlockParam, MessageCreateParams,
};
use kinovna_plugin_sdk::{ExtError, ExtResult, async_trait};

use super::{Llm, Raw, Reply, Stop, ToolCall, ToolDef, Turn, notes_alone, with_notes};
use crate::settings::Settings;

const PROVIDER: &str = "anthropic";
/// Non-streaming request: the SDK keeps responses of this size within its HTTP timeout.
const MAX_TOKENS: i64 = 16_000;
/// Server-side fallback to another model when a safety classifier declines.
const FALLBACK_BETA: &str = "server-side-fallback-2026-07-01";

pub struct Claude {
    client: Client,
    model: String,
    effort: BetaEffortLevel,
}

impl Claude {
    pub fn new(settings: &Settings) -> ExtResult<Self> {
        Self::with_base_url(settings, None)
    }

    pub fn with_base_url(settings: &Settings, base_url: Option<&str>) -> ExtResult<Self> {
        let mut builder = Client::builder()
            .api_key(settings.key.clone())
            .timeout(Duration::from_secs(600));
        if let Some(url) = base_url {
            builder = builder.base_url(url).max_retries(0);
        }
        let client = builder
            .build()
            .map_err(|e| ExtError::NotConfigured(format!("Anthropic client: {e}")))?;
        let effort = match settings.effort.as_str() {
            "low" => BetaEffortLevel::Low,
            "high" => BetaEffortLevel::High,
            _ => BetaEffortLevel::Medium,
        };
        Ok(Self {
            client,
            model: settings.model.clone(),
            effort,
        })
    }

    /// Conversation in the API's form; Claude's own replies are replayed unchanged.
    fn messages(&self, turns: &[Turn]) -> ExtResult<Vec<BetaMessageParam>> {
        let mut out = Vec::with_capacity(turns.len());
        let mut notes = Vec::new();
        for turn in turns {
            if let Turn::Assistant { .. } | Turn::Error { .. } = turn
                && let Some(text) = notes_alone(&mut notes)
            {
                out.push(BetaMessageParam::user(text));
            }
            match turn {
                Turn::Note { text } => notes.push(text.clone()),
                Turn::Error { text } => {
                    out.push(BetaMessageParam::assistant(format!("[Unfinished: {text}]")));
                }
                Turn::User { text } => {
                    out.push(BetaMessageParam::user(with_notes(&mut notes, text)))
                }
                Turn::Assistant { text, calls, raw } => {
                    let own = raw
                        .as_ref()
                        .filter(|r| r.provider == PROVIDER && r.model == self.model)
                        .and_then(|r| {
                            serde_json::from_value::<BetaMessage>(r.message.clone()).ok()
                        });
                    out.push(match own {
                        Some(message) => message.into(),
                        None => {
                            let mut blocks: Vec<BetaContentBlockParam> = Vec::new();
                            if !text.is_empty() {
                                blocks.push(BetaTextBlockParam::new(text.clone()).into());
                            }
                            for call in calls {
                                blocks.push(
                                    BetaToolUseBlockParam::builder()
                                        .id(call.id.clone())
                                        .name(call.name.clone())
                                        .input(call.input.clone())
                                        .build()
                                        .into(),
                                );
                            }
                            BetaMessageParam::assistant(blocks)
                        }
                    });
                }
                Turn::Tools { results } => {
                    let blocks: Vec<BetaContentBlockParam> = results
                        .iter()
                        .map(|r| {
                            BetaToolResultBlockParam::new(r.id.clone())
                                .content(r.content.clone())
                                .is_error(r.is_error)
                                .into()
                        })
                        .collect();
                    out.push(BetaMessageParam::user(blocks));
                }
            }
        }
        if let Some(text) = notes_alone(&mut notes) {
            out.push(BetaMessageParam::user(text));
        }
        Ok(out)
    }
}

/// After a server-side fallback the thinking and tool calls before the `fallback` block came from
/// the model that declined: they must not run nor be sent back.
fn drop_before_fallback(message: &mut BetaMessage) {
    let Some(at) = message
        .content
        .iter()
        .position(|b| matches!(b, BetaContentBlock::Fallback(_)))
    else {
        return;
    };
    let mut index = 0;
    message.content.retain(|block| {
        let keep = index >= at
            || !matches!(
                block,
                BetaContentBlock::Thinking(_)
                    | BetaContentBlock::RedactedThinking(_)
                    | BetaContentBlock::ToolUse(_)
            );
        index += 1;
        keep
    });
}

#[async_trait]
impl Llm for Claude {
    async fn complete(&self, system: &str, turns: &[Turn], tools: &[ToolDef]) -> ExtResult<Reply> {
        let mut params =
            MessageCreateParams::new(self.model.clone(), self.messages(turns)?, MAX_TOKENS)
                .system(system.to_owned())
                .thinking(BetaThinkingConfigAdaptive::new())
                .output_config(BetaOutputConfig::new().effort(self.effort.clone()))
                .add_beta(FALLBACK_BETA)
                .fallbacks(BetaFallbacksParam::Default);
        for tool in tools {
            let schema = BetaToolInputSchema::try_from(tool.schema.clone())
                .map_err(|e| ExtError::Other(format!("tool {} schema: {e}", tool.name)))?;
            params =
                params.add_tool(BetaTool::new(tool.name, schema).description(tool.description));
        }
        let mut message = self
            .client
            .beta()
            .messages()
            .create(params)
            .await
            .map_err(|e| ExtError::Unavailable(format!("Claude: {e}")))?;
        drop_before_fallback(&mut message);
        // the API rejects empty text blocks in a request
        message
            .content
            .retain(|b| !matches!(b, BetaContentBlock::Text(t) if t.text.is_empty()));

        let text = message
            .content
            .iter()
            .filter_map(|b| match b {
                BetaContentBlock::Text(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n\n");
        let calls: Vec<ToolCall> = message
            .content
            .iter()
            .filter_map(|b| match b {
                BetaContentBlock::ToolUse(t) => Some(ToolCall {
                    id: t.id.clone(),
                    name: t.name.clone(),
                    input: t.input.clone(),
                }),
                _ => None,
            })
            .collect();
        let stop = match &message.stop_reason {
            Some(BetaStopReason::ToolUse) if !calls.is_empty() => Stop::Tools,
            Some(BetaStopReason::EndTurn) | Some(BetaStopReason::StopSequence) => Stop::End,
            Some(BetaStopReason::Refusal) => Stop::Other("refusal".into()),
            Some(BetaStopReason::MaxTokens) => Stop::Other("max_tokens".into()),
            other => Stop::Other(format!("{other:?}")),
        };
        // a cut-off reply can hold an unfinished tool call: never run it
        let calls = if stop == Stop::Tools {
            calls
        } else {
            Vec::new()
        };
        let raw = serde_json::to_value(&message).ok().map(|message| Raw {
            provider: PROVIDER.into(),
            model: self.model.clone(),
            message,
        });
        Ok(Reply {
            text,
            calls,
            raw: if stop == Stop::Other("refusal".into()) {
                None
            } else {
                raw
            },
            stop,
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use wiremock::matchers::method;
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::llm::ToolOutput;
    use crate::settings::{Provider, Settings};

    fn settings() -> Settings {
        Settings::new(
            Provider::Anthropic,
            "sk-ant-test".into(),
            String::new(),
            String::new(),
        )
    }

    fn reply(content: serde_json::Value, stop: &str) -> serde_json::Value {
        json!({
            "id": "msg_1", "type": "message", "role": "assistant", "model": "claude-opus-5-5",
            "content": content, "stop_reason": stop, "stop_sequence": null,
            "usage": { "input_tokens": 10, "output_tokens": 5 }
        })
    }

    #[tokio::test]
    async fn tool_call_round_trip_replays_thinking() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(200).set_body_json(reply(
                json!([
                    { "type": "thinking", "thinking": "", "signature": "sig123" },
                    { "type": "text", "text": "Checking the logs." },
                    { "type": "tool_use", "id": "toolu_1", "name": "get_logs", "input": { "level": "warn" } }
                ]),
                "tool_use",
            )))
            .mount(&server)
            .await;
        let claude = Claude::with_base_url(&settings(), Some(&server.uri())).unwrap();
        let tools = [ToolDef {
            name: "get_logs",
            description: "logs",
            schema: json!({ "type": "object", "properties": { "level": { "type": "string" } } }),
        }];
        let first = claude
            .complete(
                "sys",
                &[Turn::User {
                    text: "why?".into(),
                }],
                &tools,
            )
            .await
            .unwrap();
        assert_eq!(first.stop, Stop::Tools);
        assert_eq!(first.text, "Checking the logs.");
        assert_eq!(first.calls[0].input["level"], "warn");

        // the request: adaptive thinking, effort, fallbacks with the beta header, tools
        let request = &server.received_requests().await.unwrap()[0];
        assert!(
            request.url.path().ends_with("/v1/messages"),
            "{}",
            request.url
        );
        let headers = format!("{:?}", request.headers);
        assert!(headers.contains("sk-ant-test"), "{headers}");
        assert!(
            headers.contains("server-side-fallback-2026-07-01"),
            "{headers}"
        );
        let sent: serde_json::Value = request.body_json().unwrap();
        assert_eq!(sent["thinking"]["type"], "adaptive");
        assert_eq!(sent["output_config"]["effort"], "medium");
        assert_eq!(sent["fallbacks"], "default");
        assert_eq!(sent["tools"][0]["name"], "get_logs");

        // the second request replays Claude's reply unchanged, thinking signature included
        let turns = vec![
            Turn::User {
                text: "why?".into(),
            },
            Turn::Assistant {
                text: first.text,
                calls: first.calls,
                raw: first.raw,
            },
            Turn::Tools {
                results: vec![ToolOutput {
                    id: "toolu_1".into(),
                    name: "get_logs".into(),
                    content: "none".into(),
                    is_error: false,
                }],
            },
        ];
        let messages = serde_json::to_value(claude.messages(&turns).unwrap()).unwrap();
        assert_eq!(messages[1]["content"][0]["signature"], "sig123");
        assert_eq!(messages[2]["content"][0]["tool_use_id"], "toolu_1");
    }

    #[test]
    fn fallback_drops_calls_of_the_declining_model() {
        let mut message: BetaMessage = serde_json::from_value(reply(
            json!([
                { "type": "tool_use", "id": "a", "name": "x", "input": {} },
                { "type": "fallback", "from": { "model": "claude-opus-5-5" }, "to": { "model": "claude-opus-4-8" },
                  "trigger": { "type": "refusal", "category": "cyber" } },
                { "type": "text", "text": "ok" }
            ]),
            "end_turn",
        ))
        .unwrap();
        drop_before_fallback(&mut message);
        assert_eq!(message.content.len(), 2);
        assert!(matches!(message.content[0], BetaContentBlock::Fallback(_)));
    }
}
