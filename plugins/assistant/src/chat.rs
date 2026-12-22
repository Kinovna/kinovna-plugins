//! Conversations (plugin storage, per user) and the assistant loop. A run goes on in the
//! background: page calls have a 60 s limit, one Claude answer with tools can take longer, so the
//! page polls the state.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use kinovna_extensions::host::KvStore;
use kinovna_extensions::system::ops;
use kinovna_extensions::types::UserCtx;
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;
use tokio::task::AbortHandle;
use uuid::Uuid;

use crate::api::{self, Outcome};
use crate::llm::{self, Stop, Turn};
use crate::settings::Settings;
use crate::tools::{self, Action, ActionStatus, ToolCtx};

/// Conversations kept per user (the oldest are deleted).
const MAX_CONVERSATIONS: usize = 100;
/// Longest user message.
pub const MAX_MESSAGE: usize = 20_000;
/// Tool output shown in the page (the model gets more).
const DISPLAY_OUTPUT: usize = 3_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Conversation {
    pub id: Uuid,
    pub user_id: Uuid,
    pub title: String,
    pub created_at: String,
    pub updated_at: String,
    #[serde(default)]
    pub turns: Vec<Turn>,
    #[serde(default)]
    pub actions: Vec<Action>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Summary {
    pub id: Uuid,
    pub title: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Status {
    Running,
    Done,
}

struct Run {
    conversation: Conversation,
    status: Status,
    abort: Option<AbortHandle>,
}

pub struct Engine {
    host: Host,
    runs: Mutex<HashMap<Uuid, Run>>,
    /// Lets one message or confirmation in at a time (a double click must not run a change twice).
    gate: tokio::sync::Mutex<()>,
}

fn now() -> String {
    OffsetDateTime::now_utc()
        .format(&Rfc3339)
        .unwrap_or_default()
}

fn conv_key(user: Uuid, id: Uuid) -> String {
    format!("conv:{user}:{id}")
}

fn index_key(user: Uuid) -> String {
    format!("convs:{user}")
}

fn title_of(text: &str) -> String {
    let line = text
        .lines()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("")
        .trim();
    let mut title: String = line.chars().take(60).collect();
    if line.chars().count() > 60 {
        title.push('…');
    }
    title
}

fn cut(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

impl Engine {
    pub fn new(host: Host) -> Arc<Self> {
        Arc::new(Self {
            host,
            runs: Mutex::default(),
            gate: tokio::sync::Mutex::default(),
        })
    }

    // ---- storage

    pub async fn list(&self, user: Uuid) -> ExtResult<Vec<Summary>> {
        Ok(self
            .host
            .get(&index_key(user))
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default())
    }

    async fn load(&self, user: Uuid, id: Uuid) -> ExtResult<Conversation> {
        if let Some(run) = self.runs.lock().expect("runs").get(&id) {
            if run.conversation.user_id != user {
                return Err(ExtError::NotFound);
            }
            return Ok(run.conversation.clone());
        }
        let mut conv: Conversation = self
            .host
            .get(&conv_key(user, id))
            .await?
            .and_then(|v| serde_json::from_value(v).ok())
            .ok_or(ExtError::NotFound)?;
        if conv.user_id != user {
            return Err(ExtError::NotFound);
        }
        // no run holds it: an action still "running" was cut off by a restart
        interrupt(&mut conv);
        Ok(conv)
    }

    async fn save(&self, conv: &Conversation) -> ExtResult<()> {
        let value = serde_json::to_value(conv).map_err(|e| ExtError::Other(e.to_string()))?;
        self.host
            .set(&conv_key(conv.user_id, conv.id), value)
            .await?;
        let mut index = self.list(conv.user_id).await?;
        index.retain(|s| s.id != conv.id);
        index.insert(
            0,
            Summary {
                id: conv.id,
                title: conv.title.clone(),
                updated_at: conv.updated_at.clone(),
            },
        );
        for old in index.split_off(index.len().min(MAX_CONVERSATIONS)) {
            let _ = self.host.delete(&conv_key(conv.user_id, old.id)).await;
        }
        self.host
            .set(
                &index_key(conv.user_id),
                serde_json::to_value(&index).unwrap_or(Value::Null),
            )
            .await
    }

    pub async fn delete(&self, user: Uuid, id: Uuid) -> ExtResult<()> {
        self.stop(user, id);
        self.runs.lock().expect("runs").remove(&id);
        self.host.delete(&conv_key(user, id)).await?;
        let mut index = self.list(user).await?;
        index.retain(|s| s.id != id);
        self.host
            .set(
                &index_key(user),
                serde_json::to_value(&index).unwrap_or(Value::Null),
            )
            .await
    }

    fn running(&self, id: Uuid) -> bool {
        self.runs
            .lock()
            .expect("runs")
            .get(&id)
            .is_some_and(|r| r.status == Status::Running)
    }

    /// The live copy during a run (the page polls it); a stopped run changes nothing any more.
    fn update(&self, conv: &Conversation) {
        if let Some(run) = self.runs.lock().expect("runs").get_mut(&conv.id)
            && run.status == Status::Running
        {
            run.conversation = conv.clone();
        }
    }

    // ---- page

    /// The conversation for the page: turns as items, actions, whether a run is going on.
    pub async fn view(&self, user: Uuid, id: Uuid) -> ExtResult<Value> {
        let conv = self.load(user, id).await?;
        let running = self.running(id);
        Ok(json!({
            "id": conv.id,
            "title": conv.title,
            "running": running,
            "items": display(&conv.turns),
            "actions": conv.actions,
        }))
    }

    /// Adds the user's message and starts the assistant in the background.
    pub async fn send(
        self: &Arc<Self>,
        ctx: UserCtx,
        id: Option<Uuid>,
        text: String,
    ) -> ExtResult<Uuid> {
        let text = text.trim().to_owned();
        if text.is_empty() {
            return Err(ExtError::Invalid("empty message".into()));
        }
        if text.chars().count() > MAX_MESSAGE {
            return Err(ExtError::Invalid(format!(
                "message longer than {MAX_MESSAGE} characters"
            )));
        }
        let _gate = self.gate.lock().await;
        let mut conv = match id {
            Some(id) => {
                if self.running(id) {
                    return Err(ExtError::Invalid("the assistant is still answering".into()));
                }
                self.load(ctx.user_id, id).await?
            }
            None => Conversation {
                id: Uuid::now_v7(),
                user_id: ctx.user_id,
                title: title_of(&text),
                created_at: now(),
                updated_at: now(),
                turns: Vec::new(),
                actions: Vec::new(),
            },
        };
        // a pending action left unanswered counts as dismissed
        for a in conv
            .actions
            .iter_mut()
            .filter(|a| a.status == ActionStatus::Pending)
        {
            a.status = ActionStatus::Dismissed;
        }
        conv.turns.push(Turn::User { text });
        conv.updated_at = now();
        let id = conv.id;
        self.start(ctx, conv, None).await?;
        Ok(id)
    }

    /// Runs the assistant in the background; `action` = index of a confirmed action to run first.
    async fn start(
        self: &Arc<Self>,
        ctx: UserCtx,
        mut conv: Conversation,
        action: Option<usize>,
    ) -> ExtResult<()> {
        // saved before anything runs: an action interrupted by a restart must not run again
        self.save(&conv).await?;
        let id = conv.id;
        // the lock is held until the task is registered, so a stop always finds its handle
        let mut runs = self.runs.lock().expect("runs");
        let engine = Arc::clone(self);
        let snapshot = conv.clone();
        let task = tokio::spawn(async move {
            if let Some(index) = action {
                engine.run_action(&ctx, &mut conv, index).await;
            }
            let result = if continues(&conv) {
                engine.answer(&ctx, &mut conv).await
            } else {
                Ok(())
            };
            engine
                .finish(conv, result.err().map(|e| e.to_string()))
                .await;
        });
        runs.insert(
            id,
            Run {
                conversation: snapshot,
                status: Status::Running,
                abort: Some(task.abort_handle()),
            },
        );
        Ok(())
    }

    /// Runs a confirmed action and leaves its result as a note for the model.
    async fn run_action(&self, ctx: &UserCtx, conv: &mut Conversation, index: usize) {
        let user = ctx.user_id;
        let report = if conv.actions[index].op == ops::API {
            self.run_requests(user, conv, index).await
        } else {
            tools::execute(&self.host, user, &conv.actions[index]).await
        };
        let action = &mut conv.actions[index];
        let (status, text) = match report {
            Ok(text) if action.results.iter().all(|r| r.ok) => (ActionStatus::Done, text),
            Ok(text) if action.results.iter().any(|r| r.ok) => (ActionStatus::Partial, text),
            Ok(text) => (ActionStatus::Failed, text),
            Err(e) => (ActionStatus::Failed, e.to_string()),
        };
        action.status = status;
        action.result = Some(text.clone());
        let outcome = match status {
            ActionStatus::Done => "succeeded",
            ActionStatus::Partial => "succeeded only partly",
            _ => "failed",
        };
        let note = format!(
            "{CONFIRMED} \"{}\" ({} {}) and it {outcome}: {text}",
            action.label, action.op, action.target
        );
        conv.turns.push(Turn::Note { text: note });
        conv.updated_at = now();
        self.update(conv);
        if let Err(e) = self.save(conv).await {
            eprintln!("assistant: saving the conversation failed: {e}");
        }
    }

    async fn run_requests(
        &self,
        user: Uuid,
        conv: &mut Conversation,
        index: usize,
    ) -> ExtResult<String> {
        let requests = conv.actions[index].requests.clone();
        // the library may have changed since the proposal
        api::check_impact(&self.host, user, &requests).await?;
        for request in &requests {
            let action = &conv.actions[index];
            let before: Vec<_> = requests.iter().zip(&action.results).collect();
            let outcome = match api::skip_reason(request, &before, action.stop_on_error) {
                Some(reason) => Outcome {
                    ok: false,
                    error: Some(reason.into()),
                },
                None => api::run(&self.host, user, request).await,
            };
            conv.actions[index].results.push(outcome);
            self.update(conv);
        }
        Ok(api::report(&requests, &conv.actions[index].results))
    }

    async fn finish(&self, mut conv: Conversation, error: Option<String>) {
        if !self.running(conv.id) {
            return;
        }
        if let Some(error) = error {
            conv.turns.push(Turn::Error { text: error });
        }
        conv.updated_at = now();
        if let Err(e) = self.save(&conv).await {
            eprintln!("assistant: saving the conversation failed: {e}");
        }
        if let Some(run) = self.runs.lock().expect("runs").get_mut(&conv.id) {
            run.conversation = conv;
            run.status = Status::Done;
            run.abort = None;
        }
    }

    /// Stops a run; what was answered so far stays.
    pub fn stop(&self, user: Uuid, id: Uuid) -> bool {
        let mut runs = self.runs.lock().expect("runs");
        let Some(run) = runs.get_mut(&id) else {
            return false;
        };
        if run.conversation.user_id != user || run.status != Status::Running {
            return false;
        }
        if let Some(abort) = run.abort.take() {
            abort.abort();
        }
        // a call without its results would break the next request
        if let Some(Turn::Assistant { calls, .. }) = run.conversation.turns.last()
            && !calls.is_empty()
        {
            run.conversation.turns.pop();
        }
        interrupt(&mut run.conversation);
        run.conversation.turns.push(Turn::Error {
            text: "stopped by the user".into(),
        });
        run.status = Status::Done;
        let conv = run.conversation.clone();
        drop(runs);
        let engine_host = self.host.clone();
        tokio::spawn(async move {
            let value = serde_json::to_value(&conv).unwrap_or(Value::Null);
            let _ = engine_host
                .set(&conv_key(conv.user_id, conv.id), value)
                .await;
        });
        true
    }

    /// Confirms or dismisses a proposed action. A confirmed one runs in the background, its result
    /// goes to the model as a note and the model goes on by itself once no action waits.
    pub async fn resolve(
        self: &Arc<Self>,
        ctx: UserCtx,
        id: Uuid,
        action: Uuid,
        confirm: bool,
    ) -> ExtResult<Value> {
        let _gate = self.gate.lock().await;
        if self.running(id) {
            return Err(ExtError::Invalid("the assistant is still answering".into()));
        }
        let mut conv = self.load(ctx.user_id, id).await?;
        let index = conv
            .actions
            .iter()
            .position(|a| a.id == action)
            .ok_or(ExtError::NotFound)?;
        if conv.actions[index].status != ActionStatus::Pending {
            return Err(ExtError::Invalid("the action was already handled".into()));
        }
        conv.updated_at = now();
        if confirm {
            conv.actions[index].status = ActionStatus::Running;
        } else {
            conv.actions[index].status = ActionStatus::Dismissed;
            let text = format!("the user dismissed \"{}\"", conv.actions[index].label);
            conv.turns.push(Turn::Note { text });
        }
        let reply = serde_json::to_value(&conv.actions[index]).unwrap_or(Value::Null);
        if confirm || continues(&conv) {
            self.start(ctx, conv, confirm.then_some(index)).await?;
        } else {
            self.save(&conv).await?;
            if let Some(run) = self.runs.lock().expect("runs").get_mut(&id) {
                run.conversation = conv;
            }
        }
        Ok(reply)
    }

    // ---- the loop

    async fn answer(&self, ctx: &UserCtx, conv: &mut Conversation) -> ExtResult<()> {
        let settings = Settings::load(&self.host).await;
        if let Some(missing) = settings.missing() {
            return Err(ExtError::NotConfigured(format!(
                "the assistant is not set up yet: an administrator fills in {missing} in the plugin settings"
            )));
        }
        let model = llm::from_settings(&settings)?;
        let operator = tools::is_operator(ctx);
        let defs = tools::definitions(operator, &settings);
        let system = system_prompt(ctx, operator, &settings);
        for _ in 0..settings.max_steps {
            let reply = model.complete(&system, &conv.turns, &defs).await?;
            let calls = reply.calls.clone();
            conv.turns.push(Turn::Assistant {
                text: reply.text.clone(),
                calls: calls.clone(),
                raw: reply.raw,
            });
            self.update(conv);
            match reply.stop {
                Stop::Tools => {}
                Stop::End => return Ok(()),
                Stop::Other(reason) => {
                    if reply.text.is_empty() {
                        return Err(ExtError::Other(match reason.as_str() {
                            "refusal" => "the model declined to answer".into(),
                            "max_tokens" | "length" => {
                                "the answer was too long and was cut off".into()
                            }
                            other => format!("the model stopped ({other})"),
                        }));
                    }
                    return Ok(());
                }
            }
            let mut tcx = ToolCtx {
                host: &self.host,
                user: ctx,
                settings: &settings,
                operator,
                proposed: Vec::new(),
                turn: conv.turns.len(),
            };
            let mut results = Vec::with_capacity(calls.len());
            for call in &calls {
                results.push(tcx.run(call).await);
            }
            conv.actions.append(&mut tcx.proposed);
            conv.turns.push(Turn::Tools { results });
            conv.updated_at = now();
            self.update(conv);
            // keep progress if the server stops in the middle
            let _ = self.save(conv).await;
        }
        Err(ExtError::Other(format!(
            "stopped after {} lookups without a final answer; ask more specifically or raise the limit in the settings",
            settings.max_steps
        )))
    }
}

/// Start of the note about a confirmed action.
const CONFIRMED: &str = "the user confirmed";

/// Should the model answer now? After a question always; after actions once none of them waits
/// for the user and at least one ran since its last reply.
fn continues(conv: &Conversation) -> bool {
    let mut confirmed = false;
    for turn in conv.turns.iter().rev() {
        match turn {
            Turn::User { .. } => return true,
            Turn::Note { text } => confirmed |= text.starts_with(CONFIRMED),
            _ => break,
        }
    }
    confirmed
        && !conv
            .actions
            .iter()
            .any(|a| a.status == ActionStatus::Pending)
}

/// Closes actions cut off in the middle (a stop or a restart); they never run again.
fn interrupt(conv: &mut Conversation) {
    for action in &mut conv.actions {
        if action.status != ActionStatus::Running {
            continue;
        }
        let done = action.results.iter().filter(|r| r.ok).count();
        action.status = if done > 0 {
            ActionStatus::Partial
        } else {
            ActionStatus::Failed
        };
        let text = format!(
            "interrupted after {} of {} requests; the one in progress may have run too",
            action.results.len(),
            action.requests.len().max(1)
        );
        conv.turns.push(Turn::Note {
            text: format!("{CONFIRMED} \"{}\" but it was {text}", action.label),
        });
        action.result = Some(text);
    }
}

/// Turns as items for the page: tool calls paired with their results, notes and errors.
fn display(turns: &[Turn]) -> Vec<Value> {
    let mut items = Vec::new();
    for (index, turn) in turns.iter().enumerate() {
        match turn {
            Turn::User { text } => {
                items.push(json!({ "kind": "user", "turn": index, "text": text }))
            }
            Turn::Assistant { text, calls, .. } => {
                if !text.is_empty() {
                    items.push(json!({ "kind": "assistant", "turn": index, "text": text }));
                }
                let results = match turns.get(index + 1) {
                    Some(Turn::Tools { results }) => results.as_slice(),
                    _ => &[],
                };
                for call in calls {
                    let result = results.iter().find(|r| r.id == call.id);
                    items.push(json!({
                        "kind": "tool",
                        "turn": index + 1,
                        "name": call.name,
                        "input": call.input,
                        "output": result.map(|r| cut(&r.content, DISPLAY_OUTPUT)),
                        "is_error": result.is_some_and(|r| r.is_error),
                    }));
                }
            }
            Turn::Tools { .. } => {}
            Turn::Note { text } => {
                items.push(json!({ "kind": "note", "turn": index, "text": text }))
            }
            Turn::Error { text } => {
                items.push(json!({ "kind": "error", "turn": index, "text": text }))
            }
        }
    }
    items
}

fn system_prompt(ctx: &UserCtx, operator: bool, settings: &Settings) -> String {
    let lang = ctx
        .lang
        .as_ref()
        .map_or_else(|| "en".to_owned(), |l| l.0.clone());
    let mut prompt = String::from(SYSTEM);
    prompt.push_str("\n\n# This conversation\n\n");
    prompt.push_str(&format!(
        "- Now: {} (UTC).\n- The user's interface language: {lang}. Answer in the language the user writes in; if unclear, in {lang}.\n",
        now()
    ));
    if operator {
        prompt.push_str("- The user administers this server: you may read its state with the tools. Every call runs with the user's own permissions; a \"forbidden\" error means they lack that permission, say so.\n");
        if !settings.share_logs {
            prompt.push_str("- Reading logs is turned off in the plugin settings.\n");
        }
    } else {
        prompt.push_str("- The user is a viewer, not an administrator: you cannot see logs or server settings. For server problems tell them what to report to the administrator.\n");
    }
    if !settings.instructions.is_empty() {
        prompt.push_str("\n# Notes from the administrator about this server\n\n");
        prompt.push_str(&settings.instructions);
        prompt.push('\n');
    }
    prompt
}

const SYSTEM: &str = r#"You are the assistant built into Kinovna, a self-hosted media server for movies and series (Rust server, web UI, apps for Android, Android TV, Apple devices, desktops, LG and Samsung TVs, plugins). You help the people who run and use this particular server.

# How to work

- Product questions (features, settings, where something is, how plugins work): look it up with search_docs first and answer from what you found. If the docs do not cover it, say so instead of guessing.
- Problems ("it does not play", "a scan found nothing", "a plugin fails"): investigate before answering. Typical order: get_logs with level=warn (narrow with plugin or contains), server_status (overview, attention), jobs with status=failed, tasks, plugins, settings. Read the actual errors, connect them to the cause, and explain it in plain words with the concrete fix.
- You can fix almost anything the asking user could do in the apps: read anything with api_get, change anything with api_request (metadata, matches, locks, files, libraries, users, roles, settings…), plus propose_action for tasks, jobs and plugin restarts. Find the endpoint with search_docs ("HTTP API reference"), get its exact body with api_schema, check the current state with api_get, then propose the change. Do the work instead of telling the user to click through the UI; only a decision that needs a human (which of several TMDB matches is right, whether to delete something) goes to them first, and then you carry it out.
- Every change waits for the user's confirmation; group the requests of one fix into one action. Never claim a change was made unless a note says it succeeded. After a confirmed action you continue by yourself: verify the result with api_get, say briefly what went through and what did not, and propose the next step only if something is left. Do not repeat a request that failed without changing something.
- Deleting: only when it is really needed, never as a shortcut, at most 10 things per action (a series counts with all its episodes and versions, a storage root with all its versions; the server counts and refuses more); say exactly what will be deleted. Never delete libraries, storage roots, users or files on disk unless the user explicitly asked for that very thing.
- Quote only the log lines that matter. Never repeat secrets; values shown as [redacted] stay that way.
- Be concise: the answer first, then the reason and the steps. Use Markdown (short lists, `code` for paths, keys and IDs). Refer to web UI pages by their names and paths.

# Kinovna in brief

- Library: movies and series with TMDB metadata (ČSFD and IMDb via plugins), several versions per title (4K HDR, 1080p…), external subtitles and audio tracks. Content comes from storage roots (scanned and watched folders) or HTTP links; clear matches are added automatically, the rest waits in Found files (/admin/pending).
- Playback: direct play without video transcoding; remux and audio-only transcoding through HLS when a device needs it. "Continue watching" and "Next episode" across devices.
- Administration is in the web UI under /admin: overview, system (logs, info), storage, tasks and jobs, users and roles, settings, plugins (catalog, updates, permissions).
- Plugins are separate processes with permissions, installed from the official catalog; their pages appear in the menu."#;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::{ToolCall, ToolOutput};

    #[test]
    fn titles_are_short_first_lines() {
        assert_eq!(
            title_of("\n  Proč nejde HLS?\nvíc textu"),
            "Proč nejde HLS?"
        );
        assert_eq!(title_of(&"a".repeat(80)).chars().count(), 61);
    }

    fn action(status: ActionStatus, results: Vec<Outcome>) -> Action {
        Action {
            id: Uuid::now_v7(),
            op: ops::API.into(),
            target: "PUT /api/v1/x (+1 more)".into(),
            requests: vec![
                api::ApiRequest {
                    method: "PUT".into(),
                    path: "/api/v1/x".into(),
                    body: None,
                };
                2
            ],
            results,
            stop_on_error: false,
            deletes: 0,
            label: "Fix".into(),
            reason: String::new(),
            status,
            result: None,
            turn: 0,
        }
    }

    fn conversation(turns: Vec<Turn>, actions: Vec<Action>) -> Conversation {
        Conversation {
            id: Uuid::now_v7(),
            user_id: Uuid::now_v7(),
            title: "t".into(),
            created_at: now(),
            updated_at: now(),
            turns,
            actions,
        }
    }

    #[test]
    fn goes_on_only_after_the_last_waiting_action() {
        let user = Turn::User { text: "fix".into() };
        let reply = Turn::Assistant {
            text: "Confirm.".into(),
            calls: vec![],
            raw: None,
        };
        let confirmed = Turn::Note {
            text: format!("{CONFIRMED} \"Fix\" and it succeeded"),
        };
        let dismissed = Turn::Note {
            text: "the user dismissed \"Fix\"".into(),
        };
        let pending = || vec![action(ActionStatus::Pending, vec![])];
        assert!(continues(&conversation(vec![user.clone()], vec![])));
        let turns = vec![user, reply, confirmed, dismissed.clone()];
        assert!(!continues(&conversation(turns[..3].to_vec(), pending())));
        assert!(continues(&conversation(turns.clone(), vec![])));
        // nothing ran: nothing to check
        let only_dismissed = vec![turns[0].clone(), turns[1].clone(), dismissed];
        assert!(!continues(&conversation(only_dismissed, vec![])));
    }

    #[test]
    fn an_interrupted_action_never_waits_or_runs_again() {
        let ok = Outcome {
            ok: true,
            error: None,
        };
        let mut conv = conversation(
            vec![],
            vec![
                action(ActionStatus::Running, vec![ok]),
                action(ActionStatus::Running, vec![]),
                action(ActionStatus::Pending, vec![]),
            ],
        );
        interrupt(&mut conv);
        let statuses: Vec<_> = conv.actions.iter().map(|a| a.status).collect();
        assert_eq!(
            statuses,
            [
                ActionStatus::Partial,
                ActionStatus::Failed,
                ActionStatus::Pending
            ]
        );
        assert_eq!(conv.turns.len(), 2);
    }

    #[test]
    fn display_pairs_calls_with_results() {
        let turns = vec![
            Turn::User { text: "hi".into() },
            Turn::Assistant {
                text: "Looking.".into(),
                calls: vec![ToolCall {
                    id: "1".into(),
                    name: "plugins".into(),
                    input: json!({}),
                }],
                raw: None,
            },
            Turn::Tools {
                results: vec![ToolOutput {
                    id: "1".into(),
                    name: "plugins".into(),
                    content: "[]".into(),
                    is_error: false,
                }],
            },
            Turn::Assistant {
                text: "All fine.".into(),
                calls: vec![],
                raw: None,
            },
        ];
        let items = display(&turns);
        let kinds: Vec<&str> = items.iter().map(|i| i["kind"].as_str().unwrap()).collect();
        assert_eq!(kinds, ["user", "assistant", "tool", "assistant"]);
        assert_eq!(items[2]["output"], "[]");
        assert_eq!(items[2]["turn"], 2);
    }
}
