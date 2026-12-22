//! Assistant: an AI assistant inside Kinovna that knows the product and, for administrators,
//! reads the server's state (logs, overview, tasks, jobs, plugins, settings) to find out what is
//! wrong and propose fixes.
//!
//! - **Knowledge:** the product documentation embedded in the binary (`knowledge/`, BM25 search).
//! - **Server state:** `host.system.read` on behalf of the asking user, so they never see more
//!   than their own permissions allow; tool results are cleaned of secrets before they leave.
//! - **Changes** (`host.system.manage`): only proposed by the model, run after the user confirms.
//! - **Models:** Claude through the official Anthropic SDK, DeepSeek, Gemini, or any OpenAI-compatible server.

mod api;
mod chat;
mod knowledge;
mod llm;
mod redact;
mod settings;
mod tools;

use std::sync::{Arc, OnceLock};

use kinovna_extensions::pages::PageArea;
use kinovna_plugin_sdk::protocol::{PageSpec, permissions};
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, PermissionSpec, Plugin, PluginInfo, UiCallParams,
    async_trait,
};
use serde::Deserialize;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::chat::Engine;
use crate::settings::Settings;

pub const ID: &str = "assistant";
/// Using the assistant (administrators always can).
const USE: &str = "plugin.assistant.use";
const DESCRIPTION: &str = "AI assistant that knows Kinovna inside out: ask how anything works, where a setting is or why something does not play. For administrators it reads the server logs, overview, tasks, jobs, plugins and settings – always with the asking user's own permissions – finds the cause and fixes it: anything you could do in the apps (titles and their matches, metadata, files, libraries, users, settings, tasks, plugins), through the server API and always only after you confirm; one action deletes at most 10 things, episodes and versions included. Works with Claude (Anthropic API), DeepSeek, Google Gemini or any OpenAI-compatible server (OpenAI, Ollama, LM Studio). Secrets are removed from everything sent to the AI.";

#[derive(Default)]
struct Assistant {
    engine: OnceLock<Arc<Engine>>,
}

impl Assistant {
    fn engine(&self) -> ExtResult<&Arc<Engine>> {
        self.engine
            .get()
            .ok_or_else(|| ExtError::Unavailable("the assistant is starting".into()))
    }
}

#[derive(Deserialize)]
struct IdParams {
    id: Uuid,
}

#[derive(Deserialize)]
struct SendParams {
    #[serde(default)]
    id: Option<Uuid>,
    text: String,
}

#[derive(Deserialize)]
struct ResolveParams {
    id: Uuid,
    action: Uuid,
    confirm: bool,
}

fn params<T: for<'de> Deserialize<'de>>(value: Value) -> ExtResult<T> {
    serde_json::from_value(value).map_err(|e| ExtError::Invalid(format!("invalid parameters: {e}")))
}

#[async_trait]
impl Plugin for Assistant {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Assistant".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: DESCRIPTION.into(),
            author: "Kinovna".into(),
            homepage: "https://github.com/Kinovna/kinovna-plugins".into(),
            permissions: vec![
                permissions::NETWORK.into(),
                permissions::LIBRARY_READ.into(),
                permissions::SYSTEM_READ.into(),
                permissions::SYSTEM_MANAGE.into(),
            ],
            user_permissions: vec![PermissionSpec {
                key: "use".into(),
                title: "Use the assistant".into(),
                description: "Ask the AI assistant about Kinovna. What it can look at follows the user's own permissions (logs and server state only for those who may see them).".into(),
            }],
            capabilities: Capabilities {
                pages: vec![PageSpec {
                    id: "chat".into(),
                    title: "Assistant".into(),
                    icon: "sparkles".into(),
                    area: PageArea::User,
                    order: 90,
                    permission: Some(USE.into()),
                    entry: "index.html".into(),
                }],
                ..Default::default()
            },
            settings: settings::server(),
            ..Default::default()
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let _ = self.engine.set(Engine::new(host.clone()));
        // build the documentation index before the first question
        tokio::task::spawn_blocking(|| knowledge::index().len());
        Ok(())
    }

    async fn ui_call(&self, host: &Host, call: UiCallParams) -> ExtResult<Value> {
        let ctx = call.ctx;
        if !ctx.can(USE) {
            return Err(ExtError::Unauthorized("forbidden".into()));
        }
        let engine = self.engine()?;
        let user = ctx.user_id;
        match call.method.as_str() {
            "status" => {
                let s = Settings::load(host).await;
                Ok(json!({
                    "configured": s.missing().is_none(),
                    "provider": s.provider_id(),
                    "model": s.model(),
                    "operator": tools::is_operator(&ctx),
                    "admin": ctx.role == kinovna_extensions::types::Role::Admin,
                    "max_message": chat::MAX_MESSAGE,
                }))
            }
            "conversations" => {
                Ok(serde_json::to_value(engine.list(user).await?).unwrap_or_default())
            }
            "conversation" => {
                let p: IdParams = params(call.params)?;
                engine.view(user, p.id).await
            }
            "delete" => {
                let p: IdParams = params(call.params)?;
                engine.delete(user, p.id).await?;
                Ok(Value::Null)
            }
            "send" => {
                let p: SendParams = params(call.params)?;
                let id = engine.send(ctx, p.id, p.text).await?;
                Ok(json!({ "id": id }))
            }
            "stop" => {
                let p: IdParams = params(call.params)?;
                Ok(json!({ "stopped": engine.stop(user, p.id) }))
            }
            "resolve" => {
                let p: ResolveParams = params(call.params)?;
                engine.resolve(ctx, p.id, p.action, p.confirm).await
            }
            other => Err(ExtError::Invalid(format!("unknown method {other}"))),
        }
    }
}

fn main() {
    kinovna_plugin_sdk::run(Assistant::default());
}
