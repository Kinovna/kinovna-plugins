//! Calls of the server REST API on behalf of the asking user (`host.system` ops `api_get` and
//! `api`). Reading runs right away; changes are grouped into one action the user confirms, and
//! one action deletes at most [`DELETE_MAX`] things.

use kinovna_extensions::system::{SystemHost, ops};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// Most things one confirmed action may delete.
pub const DELETE_MAX: u64 = 10;
/// Most requests in one action.
pub const REQUESTS_MAX: usize = 50;

/// One change request of an action.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApiRequest {
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

impl ApiRequest {
    pub fn summary(&self) -> String {
        format!("{} {}", self.method, self.path)
    }

    fn params(&self) -> Value {
        json!({ "method": self.method, "path": self.path, "body": self.body })
    }

    /// Could it delete something? Only then the server is asked for the impact.
    fn may_delete(&self) -> bool {
        self.method == "DELETE" || self.path.starts_with("/api/v1/plugin-pages/")
    }
}

/// How one request of a confirmed action ended.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Outcome {
    pub ok: bool,
    /// Error, or why the request was skipped.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// A REST API path of the server (not the assistant itself: that would call back into this run).
pub fn check_path(path: &str) -> ExtResult<String> {
    let path = path.trim();
    let path = if path.starts_with("/api/v1/") {
        path.to_owned()
    } else {
        format!("/api/v1/{}", path.trim_start_matches('/'))
    };
    let plain = path.split('?').next().unwrap_or_default();
    // an encoded path would hide what is called from the checks here
    if plain.contains("..") || plain.contains('%') || plain.contains("/plugin-ui/") {
        return Err(ExtError::Invalid("invalid path".into()));
    }
    let own = |w: &[&str]| w == ["plugins", crate::ID] || w == ["plugin-pages", crate::ID];
    if plain.split('/').collect::<Vec<_>>().windows(2).any(own) {
        return Err(ExtError::Invalid(
            "the assistant cannot call its own plugin API; the user changes it in Administration → Plugins".into(),
        ));
    }
    Ok(path)
}

/// Checks the requests of a proposed action.
pub fn check_requests(input: &Value) -> ExtResult<Vec<ApiRequest>> {
    let list: Vec<ApiRequest> = serde_json::from_value(input.clone())
        .map_err(|e| ExtError::Invalid(format!("requests: {e}")))?;
    if list.is_empty() || list.len() > REQUESTS_MAX {
        return Err(ExtError::Invalid(format!(
            "an action has 1 to {REQUESTS_MAX} requests; propose more actions for more"
        )));
    }
    let mut out = Vec::with_capacity(list.len());
    for mut request in list {
        request.method = request.method.trim().to_ascii_uppercase();
        if !["POST", "PUT", "PATCH", "DELETE"].contains(&request.method.as_str()) {
            return Err(ExtError::Invalid(format!(
                "{} is not a change; read with api_get",
                request.method
            )));
        }
        request.path = check_path(&request.path)?;
        out.push(request);
    }
    Ok(out)
}

/// GET as the user: `{ status, body }`.
pub async fn get(host: &Host, user: Uuid, path: &str) -> ExtResult<Value> {
    let path = check_path(path)?;
    SystemHost::call(host, user, ops::API_GET, json!({ "path": path })).await
}

fn error_of(body: &Value) -> String {
    ["detail", "title", "message", "error"]
        .iter()
        .find_map(|k| body.get(*k).and_then(Value::as_str))
        .map_or_else(
            || {
                let text = body.to_string();
                text.chars().take(300).collect()
            },
            str::to_owned,
        )
}

/// How many things the requests delete together, as counted by the server (a series counts with
/// its episodes, a storage root with its versions). `Err` = over the limit, or a request the
/// server would refuse. Checked when the action is proposed and again before it runs.
pub async fn check_impact(host: &Host, user: Uuid, requests: &[ApiRequest]) -> ExtResult<u64> {
    let mut deletes = 0;
    for request in requests.iter().filter(|r| r.may_delete()) {
        let impact = SystemHost::call(host, user, ops::API_IMPACT, request.params()).await?;
        deletes += impact["deletes"].as_u64().ok_or_else(|| {
            ExtError::Other("the server did not say what the request deletes".into())
        })?;
    }
    if deletes > DELETE_MAX {
        return Err(ExtError::Invalid(format!(
            "this action would delete {deletes} things (episodes and versions included); one action deletes at most {DELETE_MAX}. Delete only what is really needed; bigger deletions the user does in the web UI."
        )));
    }
    Ok(deletes)
}

/// Runs one confirmed request.
pub async fn run(host: &Host, user: Uuid, request: &ApiRequest) -> Outcome {
    let error = match SystemHost::call(host, user, ops::API, request.params()).await {
        Ok(reply) => match reply["status"].as_u64().unwrap_or(0) {
            200..300 => None,
            status => Some(format!("{status}: {}", error_of(&reply["body"]))),
        },
        Err(e) => Some(e.to_string()),
    };
    Outcome {
        ok: error.is_none(),
        error: error.map(|e| crate::redact::redact(&e)),
    }
}

/// Why `request` must not run after what failed before it. Independent fixes go on, but nothing
/// is deleted once another change failed: the deletion may have counted on it.
pub fn skip_reason(
    request: &ApiRequest,
    before: &[(&ApiRequest, &Outcome)],
    stop_on_error: bool,
) -> Option<&'static str> {
    let failed = |deleting: bool| {
        before
            .iter()
            .any(|(r, o)| !o.ok && (deleting || r.method != "DELETE"))
    };
    if stop_on_error && failed(true) {
        Some("skipped: an earlier step failed")
    } else if request.method == "DELETE" && failed(false) {
        Some("skipped: nothing is deleted after a failed change")
    } else {
        None
    }
}

/// Summary for the model: how many went through and every failure.
pub fn report(requests: &[ApiRequest], results: &[Outcome]) -> String {
    let done = results.iter().filter(|r| r.ok).count();
    let mut out = format!("{done} of {} requests succeeded", requests.len());
    for (request, result) in requests.iter().zip(results).filter(|(_, r)| !r.ok) {
        out.push_str(&format!(
            "; {} failed: {}",
            request.summary(),
            result.error.as_deref().unwrap_or("unknown error")
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(method: &str, path: &str, body: Value) -> Value {
        json!({ "method": method, "path": path, "body": body })
    }

    #[test]
    fn paths_get_the_prefix_and_never_reach_the_assistant() {
        assert_eq!(
            check_path("admin/items/1/lock").unwrap(),
            "/api/v1/admin/items/1/lock"
        );
        assert_eq!(check_path("/api/v1/items/1").unwrap(), "/api/v1/items/1");
        assert!(check_path("/api/v1/plugins/assistant/ui/send").is_err());
        assert!(check_path("/api/v1/../etc").is_err());
    }

    #[test]
    fn changes_only_and_normalized() {
        let ok = check_requests(&json!([req(
            "patch",
            "admin/items/1",
            json!({ "title": "x" })
        )]))
        .unwrap();
        assert_eq!(ok[0].summary(), "PATCH /api/v1/admin/items/1");
        assert!(check_requests(&json!([req("GET", "items", Value::Null)])).is_err());
        assert!(check_requests(&json!([])).is_err());
    }

    #[test]
    fn own_api_is_closed_in_every_form() {
        for path in [
            "/api/v1/plugin-pages/assistant/chat/call",
            "/api/v1/plugin-pages/%61ssistant/chat/call",
            "/api/v1/admin/plugins/assistant?purge=true",
            "/api/v1/admin/plugins/assistant/restart",
        ] {
            assert!(check_path(path).is_err(), "{path}");
        }
        assert!(check_path("/api/v1/admin/items?q=a%20b").is_ok());
        assert!(check_path("/api/v1/admin/plugins/trakt/restart").is_ok());
    }

    #[test]
    fn failures_do_not_stop_independent_requests() {
        let request = |method: &str| ApiRequest {
            method: method.into(),
            path: "/api/v1/x".into(),
            body: None,
        };
        let (put, delete) = (request("PUT"), request("DELETE"));
        let failed = Outcome {
            ok: false,
            error: Some("404: gone".into()),
        };
        assert_eq!(skip_reason(&put, &[(&put, &failed)], false), None);
        assert!(skip_reason(&put, &[(&put, &failed)], true).is_some());
        // a deletion may depend on the change before it, not on another deletion
        assert!(skip_reason(&delete, &[(&put, &failed)], false).is_some());
        assert_eq!(skip_reason(&delete, &[(&delete, &failed)], false), None);
        let ok = Outcome {
            ok: true,
            error: None,
        };
        assert_eq!(
            report(&[put.clone(), put], &[ok, failed]),
            "1 of 2 requests succeeded; PUT /api/v1/x failed: 404: gone"
        );
    }
}

/// Does an OpenAPI path template (`/api/v1/items/{id}`) match `path` (template or concrete)?
fn matches(template: &str, path: &str) -> bool {
    let path = path
        .split('?')
        .next()
        .unwrap_or_default()
        .trim_end_matches('/');
    let a: Vec<&str> = template.trim_end_matches('/').split('/').collect();
    let b: Vec<&str> = path.split('/').collect();
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(t, p)| t == p || (t.starts_with('{') && t.ends_with('}')))
}

/// `$ref`s replaced by their schemas down to `depth` levels.
fn resolve(spec: &Value, value: &Value, depth: u8) -> Value {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                let name = r.rsplit('/').next().unwrap_or_default();
                if depth == 0 {
                    return json!({ "$ref": name });
                }
                let target = spec
                    .pointer(&format!("/components/schemas/{name}"))
                    .cloned()
                    .unwrap_or(Value::Null);
                return resolve(spec, &target, depth - 1);
            }
            Value::Object(
                map.iter()
                    .filter(|(k, _)| !matches!(k.as_str(), "example" | "examples"))
                    .map(|(k, v)| (k.clone(), resolve(spec, v, depth)))
                    .collect(),
            )
        }
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| resolve(spec, v, depth)).collect())
        }
        other => other.clone(),
    }
}

/// Parameters, request body and response of the endpoints matching `path` (all methods, or
/// only `method`), from the server's OpenAPI specification.
pub fn describe(spec: &Value, method: Option<&str>, path: &str) -> Value {
    let path = check_path(path).unwrap_or_else(|_| path.to_owned());
    let method = method.map(str::to_ascii_lowercase);
    let mut found = Vec::new();
    for (template, ops) in spec["paths"].as_object().into_iter().flatten() {
        if !matches(template, &path) {
            continue;
        }
        for (m, op) in ops.as_object().into_iter().flatten() {
            if method.as_deref().is_some_and(|want| want != m) {
                continue;
            }
            let ok = op["responses"]
                .as_object()
                .and_then(|r| r.iter().find(|(code, _)| code.starts_with('2')))
                .map(|(code, r)| json!({ "status": code, "content": resolve(spec, &r["content"], 2) }));
            found.push(json!({
                "method": m.to_ascii_uppercase(),
                "path": template,
                "summary": op["summary"],
                "description": op["description"],
                "parameters": resolve(spec, &op["parameters"], 2),
                "body": resolve(spec, &op["requestBody"]["content"]["application/json"]["schema"], 4),
                "response": ok,
            }));
        }
    }
    if found.is_empty() {
        json!({ "error": format!("no endpoint matches {path}; search the HTTP API reference with search_docs") })
    } else {
        Value::Array(found)
    }
}

#[cfg(test)]
mod describe_tests {
    use super::*;

    #[test]
    fn finds_the_operation_and_resolves_its_body() {
        let spec = json!({
            "paths": { "/api/v1/admin/items/{id}": {
                "patch": { "summary": "Edit", "requestBody": { "content": { "application/json": {
                    "schema": { "$ref": "#/components/schemas/ItemPatch" } } } },
                    "responses": { "200": { "content": {} } } },
                "get": { "summary": "Detail", "responses": {} }
            } },
            "components": { "schemas": { "ItemPatch": { "type": "object",
                "properties": { "title": { "type": "string" } } } } }
        });
        let d = describe(&spec, Some("PATCH"), "/api/v1/admin/items/0193-abc");
        assert_eq!(d[0]["summary"], "Edit");
        assert_eq!(d[0]["body"]["properties"]["title"]["type"], "string");
        assert_eq!(
            describe(&spec, None, "admin/items/{id}")
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(describe(&spec, None, "/api/v1/nope")["error"].is_string());
    }
}
