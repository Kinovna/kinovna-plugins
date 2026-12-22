//! Tools the model may call. Everything runs with the asking user's own permissions (the server
//! checks them again for `host.system.*`); changes are only proposed and wait for confirmation.

use kinovna_extensions::host::LibraryHost;
use kinovna_extensions::system::{SystemHost, ops};
use kinovna_extensions::types::{Role, UserCtx};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::api::{self, ApiRequest, Outcome};
use crate::knowledge;
use crate::llm::{ToolCall, ToolDef, ToolOutput};
use crate::redact::redact;
use crate::settings::Settings;

/// Longest tool result sent to the model.
const RESULT_MAX: usize = 16_000;

/// Change proposed by the model, run only after the user confirms it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Action {
    pub id: Uuid,
    /// `ops::MANAGE` operation.
    pub op: String,
    /// Task ID, job UUID or plugin ID; for `api` a summary of the requests.
    pub target: String,
    /// The requests of an `api` action, run in order after the user confirms.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub requests: Vec<ApiRequest>,
    /// Results of the requests so far, in the same order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<Outcome>,
    /// The requests build on each other: the first failure ends the action.
    #[serde(default)]
    pub stop_on_error: bool,
    /// How many things the action deletes, counted by the server.
    #[serde(default)]
    pub deletes: u64,
    /// What it does, in the user's language.
    pub label: String,
    #[serde(default)]
    pub reason: String,
    pub status: ActionStatus,
    #[serde(default)]
    pub result: Option<String>,
    /// Index of the conversation turn that proposed it.
    pub turn: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActionStatus {
    Pending,
    Running,
    Done,
    /// Some requests went through and some did not.
    Partial,
    Failed,
    Dismissed,
}

/// Can the user see server state at all (logs, tasks, plugins…)? The server decides each
/// operation; this only keeps the tools away from users who would get "forbidden" every time.
pub fn is_operator(ctx: &UserCtx) -> bool {
    ctx.role == Role::Admin
        || ctx.permissions.iter().any(|p| {
            ["system.", "tasks.", "plugins.", "settings."]
                .iter()
                .any(|prefix| p.starts_with(prefix))
        })
}

fn schema(properties: Value, required: &[&str]) -> Value {
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

pub fn definitions(operator: bool, settings: &Settings) -> Vec<ToolDef> {
    let mut tools = vec![
        ToolDef {
            name: "search_docs",
            description: "Search the Kinovna documentation (features, settings, plugins, plugin protocol, HTTP API, design decisions, web UI pages). Use it before answering how-to and why questions; cite the section you used.",
            schema: schema(
                json!({ "query": { "type": "string", "description": "Keywords, best in English (e.g. \"HLS remux audio transcoding\")." } }),
                &["query"],
            ),
        },
        ToolDef {
            name: "my_activity",
            description: "What the asking user is watching: partially watched (in_progress) or watched titles in the last days.",
            schema: schema(
                json!({
                    "kind": { "type": "string", "enum": ["in_progress", "watched"] },
                    "days": { "type": "integer", "minimum": 1, "maximum": 365, "description": "Default 30." }
                }),
                &["kind"],
            ),
        },
        ToolDef {
            name: "api_get",
            description: "Read anything from the Kinovna REST API as the asking user (their permissions apply): titles and their metadata, versions and files, libraries, users, roles, storage, settings… Find endpoints with search_docs (\"HTTP API reference\", e.g. query \"admin items lock\"). Returns { status, body }. Use it freely before proposing a change.",
            schema: schema(
                json!({ "path": { "type": "string", "description": "Path with query, e.g. /api/v1/admin/items?search=Singapur&limit=20" } }),
                &["path"],
            ),
        },
        ToolDef {
            name: "api_schema",
            description: "Exact parameters, JSON body and response of a Kinovna REST API endpoint, from the server's OpenAPI specification. Call it before api_request so the body is right.",
            schema: schema(
                json!({
                    "path": { "type": "string", "description": "Template or concrete path, e.g. /api/v1/admin/items/{id}/rematch" },
                    "method": { "type": "string", "enum": ["GET", "POST", "PUT", "PATCH", "DELETE"] }
                }),
                &["path"],
            ),
        },
        ToolDef {
            name: "api_request",
            description: "Propose changes through the Kinovna REST API (POST, PUT, PATCH, DELETE) as the asking user: anything they can do in the apps, e.g. fix a title's match, edit or lock metadata, relink files, edit libraries, users or settings. Group the requests of one fix (up to 50) into one action; the user sees them and confirms with one button, then all of them run in order even if one fails, and you get the result of each. Set stop_on_error when later requests build on earlier ones. One action deletes at most 10 things, episodes of a series and versions included; delete only what is really needed. Deleting through plugin pages is refused. Check the endpoint with search_docs, its body with api_schema and the current state with api_get first.",
            schema: schema(
                json!({
                    "requests": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": api::REQUESTS_MAX,
                        "items": {
                            "type": "object",
                            "properties": {
                                "method": { "type": "string", "enum": ["POST", "PUT", "PATCH", "DELETE"] },
                                "path": { "type": "string", "description": "e.g. /api/v1/admin/items/{id}/lock" },
                                "body": { "description": "JSON body, if the endpoint takes one." }
                            },
                            "required": ["method", "path"]
                        }
                    },
                    "stop_on_error": { "type": "boolean", "description": "true = the first failure ends the action (steps that depend on each other). Default false." },
                    "label": { "type": "string", "description": "Short button text in the user's language, e.g. \"Lock metadata of 3 titles\"." },
                    "reason": { "type": "string", "description": "One sentence why." }
                }),
                &["requests", "label"],
            ),
        },
    ];
    if !operator {
        return tools;
    }
    if settings.share_logs {
        tools.push(ToolDef {
            name: "get_logs",
            description: "Latest server log records (in-memory buffer of the last 2000), newest first, one line each: time, level, target, plugin and message with fields. Filter by minimum level, plugin ID or text. Start with level=warn to find problems.",
            schema: schema(
                json!({
                    "level": { "type": "string", "enum": ["error", "warn", "info", "debug"], "description": "Minimum level." },
                    "plugin": { "type": "string", "description": "Only records of this plugin ID." },
                    "contains": { "type": "string", "description": "Only records containing this text (case-insensitive)." },
                    "limit": { "type": "integer", "minimum": 1, "maximum": 300, "description": "Default 100." }
                }),
                &[],
            ),
        });
    }
    tools.extend([
        ToolDef {
            name: "server_status",
            description: "Server state. part=info: version, database, ffmpeg/MediaInfo tools, data and media paths. part=overview: now playing, HLS sessions, library in numbers, users, failed and running jobs, recently added. part=attention: details of failed jobs in 24 h and missing files.",
            schema: schema(
                json!({ "part": { "type": "string", "enum": ["info", "overview", "attention"] } }),
                &["part"],
            ),
        },
        ToolDef {
            name: "tasks",
            description: "Scheduled tasks (scan, metadata, cleanup, plugin tasks) with schedule, last run and state; with task_id the run history of that task.",
            schema: schema(json!({ "task_id": { "type": "string" } }), &[]),
        },
        ToolDef {
            name: "jobs",
            description: "Last 200 background jobs (analysis, import, audio generation…) with status and error.",
            schema: schema(
                json!({ "status": { "type": "string", "enum": ["queued", "running", "done", "failed", "cancelled"] } }),
                &[],
            ),
        },
        ToolDef {
            name: "plugins",
            description: "Installed plugins: version, enabled, running, last error, permissions, available update.",
            schema: schema(json!({}), &[]),
        },
        ToolDef {
            name: "settings",
            description: "Server settings. Without group: the list of groups with changed keys. With group: its values, descriptions and which keys differ from defaults (secret values only as set/not set). With audit=true: recent changes (who, when, old and new value).",
            schema: schema(
                json!({
                    "group": { "type": "string", "description": "Group ID from the list." },
                    "audit": { "type": "boolean" }
                }),
                &[],
            ),
        },
        ToolDef {
            name: "propose_action",
            description: "Propose a change for the user to confirm with a button: run a task now (task_run, target = task ID), retry a failed job (job_retry, target = job UUID), cancel a job (job_cancel), restart a plugin (plugin_restart, target = plugin ID). Nothing runs until the user confirms; never say it already ran.",
            schema: schema(
                json!({
                    "op": { "type": "string", "enum": ["task_run", "job_retry", "job_cancel", "plugin_restart"] },
                    "target": { "type": "string" },
                    "label": { "type": "string", "description": "Short button text in the user's language, e.g. \"Restart the Trakt plugin\"." },
                    "reason": { "type": "string", "description": "One sentence why." }
                }),
                &["op", "target", "label"],
            ),
        },
    ]);
    tools
}

/// Context of one run.
pub struct ToolCtx<'a> {
    pub host: &'a Host,
    pub user: &'a UserCtx,
    pub settings: &'a Settings,
    pub operator: bool,
    /// Actions proposed in this run (with the turn index set by the caller).
    pub proposed: Vec<Action>,
    pub turn: usize,
}

fn str_arg(input: &Value, name: &str) -> Option<String> {
    input
        .get(name)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn truncate(mut text: String) -> String {
    if text.len() > RESULT_MAX {
        let mut cut = RESULT_MAX;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n…[truncated: narrow the query for more]");
    }
    text
}

/// One log record as a compact line: `2026-12-21T10:00:00Z WARN target [plugin] message k=v`.
fn log_line(record: &Value) -> String {
    let Some(obj) = record.as_object() else {
        return record.as_str().unwrap_or_default().to_owned();
    };
    let s = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or_default();
    let fields = obj.get("fields").and_then(Value::as_object);
    let message = fields
        .and_then(|f| f.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default();
    let mut line = format!("{} {} {}", s("timestamp"), s("level"), s("target"));
    if let Some(plugin) = fields.and_then(|f| f.get("plugin")).and_then(Value::as_str) {
        line.push_str(&format!(" [{plugin}]"));
    }
    line.push(' ');
    line.push_str(message);
    if let Some(fields) = fields {
        for (k, v) in fields {
            if k != "message" && k != "plugin" {
                let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                line.push_str(&format!(" {k}={v}"));
            }
        }
    }
    if let Some(span) = obj.get("span").and_then(Value::as_object) {
        for (k, v) in span {
            if k != "name" {
                let v = v.as_str().map_or_else(|| v.to_string(), str::to_owned);
                line.push_str(&format!(" {k}={v}"));
            }
        }
    }
    line
}

/// Settings: list of groups, or one group without the form layout noise.
fn shape_settings(all: Value, group: Option<&str>) -> Value {
    let groups = all["groups"].as_array().cloned().unwrap_or_default();
    match group {
        None => Value::Array(
            groups
                .iter()
                .map(|g| {
                    json!({
                        "id": g["id"], "title": g["title"], "description": g["description"],
                        "customized": g["customized"],
                    })
                })
                .collect(),
        ),
        Some(id) => groups
            .into_iter()
            .find(|g| g["id"] == id)
            .map(|mut g| {
                // keep titles and descriptions of the fields, drop the rest of the form schema
                let fields: serde_json::Map<String, Value> = g["schema"]["properties"]
                    .as_object()
                    .map(|p| {
                        p.iter()
                            .map(|(k, v)| {
                                (
                                    k.clone(),
                                    json!({ "title": v["title"], "description": v["description"] }),
                                )
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Some(obj) = g.as_object_mut() {
                    obj.remove("schema");
                    obj.insert("fields".into(), Value::Object(fields));
                }
                g
            })
            .unwrap_or_else(|| json!({ "error": format!("no settings group {id}") })),
    }
}

impl ToolCtx<'_> {
    async fn system(&self, op: &str, params: Value) -> ExtResult<Value> {
        SystemHost::call(self.host, self.user.user_id, op, params).await
    }

    async fn dispatch(&mut self, call: &ToolCall) -> ExtResult<String> {
        let input = &call.input;
        let operator_only = !matches!(call.name.as_str(), "search_docs" | "my_activity");
        if operator_only && !self.operator {
            return Err(ExtError::Unauthorized(
                "this tool is for administrators".into(),
            ));
        }
        let json = |v: Value| Ok(v.to_string());
        match call.name.as_str() {
            "search_docs" => {
                let query = str_arg(input, "query").unwrap_or_default();
                let hits = knowledge::index().search(&query, 5);
                if hits.is_empty() {
                    return Ok("No matching documentation. Try other (English) keywords.".into());
                }
                Ok(hits
                    .iter()
                    .map(|c| format!("### [{}] {}\n{}", c.doc, c.heading, c.text))
                    .collect::<Vec<_>>()
                    .join("\n\n---\n\n"))
            }
            "my_activity" => {
                let days = input
                    .get("days")
                    .and_then(Value::as_i64)
                    .unwrap_or(30)
                    .clamp(1, 365);
                let since = OffsetDateTime::now_utc() - time::Duration::days(days);
                let items = if str_arg(input, "kind").as_deref() == Some("watched") {
                    self.host.watched(self.user.user_id, Some(since)).await?
                } else {
                    self.host
                        .in_progress(self.user.user_id, Some(since))
                        .await?
                };
                json(Value::Array(
                    items
                        .iter()
                        .take(100)
                        .map(|w| {
                            let i = &w.info.item;
                            json!({
                                "title": i.title, "year": i.year, "kind": i.kind,
                                "series": w.info.series.as_ref().map(|s| s.title.clone()),
                                "season": i.season_number, "episode": i.episode_number,
                                "at": w.watched_at.to_string(),
                            })
                        })
                        .collect(),
                ))
            }
            "get_logs" => {
                if !self.settings.share_logs {
                    return Err(ExtError::NotConfigured("reading logs is turned off".into()));
                }
                let limit = input
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(100)
                    .clamp(1, 300);
                let logs = self
                    .system(
                        ops::LOGS,
                        json!({
                            "limit": limit,
                            "level": str_arg(input, "level"),
                            "plugin": str_arg(input, "plugin"),
                            "contains": str_arg(input, "contains"),
                        }),
                    )
                    .await?;
                let lines: Vec<String> = logs
                    .as_array()
                    .map(|a| a.iter().map(log_line).collect())
                    .unwrap_or_default();
                if lines.is_empty() {
                    return Ok("No matching log records.".into());
                }
                Ok(lines.join("\n"))
            }
            "server_status" => {
                let op = match str_arg(input, "part").as_deref() {
                    Some("info") => ops::INFO,
                    Some("attention") => ops::ATTENTION,
                    _ => ops::OVERVIEW,
                };
                json(self.system(op, json!({})).await?)
            }
            "tasks" => match str_arg(input, "task_id") {
                Some(id) => json(self.system(ops::TASK_HISTORY, json!({ "id": id })).await?),
                None => json(self.system(ops::TASKS, json!({})).await?),
            },
            "jobs" => json(
                self.system(ops::JOBS, json!({ "status": str_arg(input, "status") }))
                    .await?,
            ),
            "plugins" => json(self.system(ops::PLUGINS, json!({})).await?),
            "settings" => {
                if input.get("audit").and_then(Value::as_bool) == Some(true) {
                    return json(
                        self.system(ops::SETTINGS_AUDIT, json!({ "limit": 50 }))
                            .await?,
                    );
                }
                let all = self.system(ops::SETTINGS, json!({})).await?;
                json(shape_settings(all, str_arg(input, "group").as_deref()))
            }
            "api_get" => {
                let path = str_arg(input, "path")
                    .ok_or_else(|| ExtError::Invalid("path is required".into()))?;
                json(api::get(self.host, self.user.user_id, &path).await?)
            }
            "api_schema" => {
                let path = str_arg(input, "path")
                    .ok_or_else(|| ExtError::Invalid("path is required".into()))?;
                let spec = api::get(self.host, self.user.user_id, "/api/v1/openapi.json").await?;
                json(api::describe(
                    &spec["body"],
                    str_arg(input, "method").as_deref(),
                    &path,
                ))
            }
            "api_request" => {
                let requests = api::check_requests(&input["requests"])?;
                let deletes = api::check_impact(self.host, self.user.user_id, &requests).await?;
                let target = match requests.as_slice() {
                    [one] => one.summary(),
                    [first, rest @ ..] => format!("{} (+{} more)", first.summary(), rest.len()),
                    [] => unreachable!("checked"),
                };
                let action = Action {
                    id: Uuid::now_v7(),
                    op: ops::API.into(),
                    target,
                    requests,
                    results: Vec::new(),
                    stop_on_error: input["stop_on_error"].as_bool().unwrap_or(false),
                    deletes,
                    label: str_arg(input, "label").unwrap_or_else(|| "Confirm".into()),
                    reason: str_arg(input, "reason").unwrap_or_default(),
                    status: ActionStatus::Pending,
                    result: None,
                    turn: self.turn,
                };
                let id = action.id;
                self.proposed.push(action);
                Ok(format!(
                    "Shown to the user with its requests and a button (action {id}). Nothing ran yet: it runs only when they confirm; then you get a note with the result and continue."
                ))
            }
            "propose_action" => {
                let op = str_arg(input, "op").unwrap_or_default();
                if !ops::MANAGE.contains(&op.as_str()) || op == ops::API {
                    return Err(ExtError::Invalid(format!("unknown op {op}")));
                }
                let target = str_arg(input, "target")
                    .ok_or_else(|| ExtError::Invalid("target is required".into()))?;
                if op == ops::PLUGIN_RESTART && target == crate::ID {
                    // the restart would end this very process in the middle of the confirmation
                    return Err(ExtError::Invalid(
                        "the assistant cannot restart itself; tell the user to restart it in Administration → Plugins".into(),
                    ));
                }
                let action = Action {
                    id: Uuid::now_v7(),
                    op,
                    target,
                    requests: Vec::new(),
                    results: Vec::new(),
                    stop_on_error: false,
                    deletes: 0,
                    label: str_arg(input, "label").unwrap_or_else(|| "Confirm".into()),
                    reason: str_arg(input, "reason").unwrap_or_default(),
                    status: ActionStatus::Pending,
                    result: None,
                    turn: self.turn,
                };
                let id = action.id;
                self.proposed.push(action);
                Ok(format!(
                    "Shown to the user as a button (action {id}). It runs only when they confirm; then you get a note with the result and continue. Tell them what the button does."
                ))
            }
            other => Err(ExtError::Invalid(format!("unknown tool {other}"))),
        }
    }

    pub async fn run(&mut self, call: &ToolCall) -> ToolOutput {
        let (content, is_error) = match self.dispatch(call).await {
            Ok(text) => (text, false),
            Err(e) => (format!("{e}"), true),
        };
        ToolOutput {
            id: call.id.clone(),
            name: call.name.clone(),
            content: truncate(redact(&content)),
            is_error,
        }
    }
}

/// Runs a confirmed `propose_action` with the user's own permissions; `Ok` = what was done.
pub async fn execute(host: &Host, user: Uuid, action: &Action) -> ExtResult<String> {
    let params = if action.op == ops::JOB_RETRY || action.op == ops::JOB_CANCEL {
        let id: Uuid = action
            .target
            .parse()
            .map_err(|_| ExtError::Invalid(format!("{} is not a job ID", action.target)))?;
        json!({ "id": id })
    } else {
        json!({ "id": action.target })
    };
    SystemHost::call(host, user, &action.op, params)
        .await
        .map(|_| "ok".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_record_becomes_one_line() {
        let r = json!({
            "timestamp": "2026-12-21T10:00:00Z", "level": "WARN", "target": "kinovna_plugins",
            "fields": { "message": "plugin crashed", "plugin": "trakt", "code": 1 },
            "span": { "name": "http", "user": "jan" }
        });
        assert_eq!(
            log_line(&r),
            "2026-12-21T10:00:00Z WARN kinovna_plugins [trakt] plugin crashed code=1 user=jan"
        );
    }

    #[test]
    fn settings_list_and_group() {
        let all = json!({ "groups": [{
            "id": "playback", "title": "Playback", "description": "d", "customized": ["a"],
            "values": { "a": 1 }, "secrets": {},
            "schema": { "properties": { "a": { "title": "A", "description": "aa", "type": "integer" } } }
        }]});
        assert_eq!(shape_settings(all.clone(), None)[0]["customized"][0], "a");
        let g = shape_settings(all, Some("playback"));
        assert_eq!(g["fields"]["a"]["title"], "A");
        assert!(g.get("schema").is_none());
    }

    #[test]
    fn long_results_are_cut_on_char_boundary() {
        let t = truncate("ž".repeat(RESULT_MAX));
        assert!(t.ends_with("narrow the query for more]"));
    }
}
