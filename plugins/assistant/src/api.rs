//! Calls of the server REST API on behalf of the asking user (`host.system` ops `api_get` and
//! `api`). Reading runs right away; changes are grouped into one action the user confirms, and
//! one action deletes at most [`DELETE_MAX`] things.

use kinovna_extensions::system::{SystemHost, ops};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

/// Most things one confirmed action may delete.
pub const DELETE_MAX: usize = 10;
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

    fn deletes(&self) -> bool {
        let path = self.path.to_ascii_lowercase();
        self.method == "DELETE" || path.contains("delete") || path.contains("remove")
    }

    /// How many things the request deletes: the longest list in its body, at least one.
    fn deleted(&self) -> usize {
        if !self.deletes() {
            return 0;
        }
        fn longest(value: &Value) -> usize {
            match value {
                Value::Array(items) => items
                    .len()
                    .max(items.iter().map(longest).max().unwrap_or(0)),
                Value::Object(map) => map.values().map(longest).max().unwrap_or(0),
                _ => 0,
            }
        }
        self.body.as_ref().map_or(0, longest).max(1)
    }
}

/// A REST API path of the server (not the assistant itself: that would call back into this run).
pub fn check_path(path: &str) -> ExtResult<String> {
    let path = path.trim();
    let path = if path.starts_with("/api/v1/") {
        path.to_owned()
    } else {
        format!("/api/v1/{}", path.trim_start_matches('/'))
    };
    if path.contains("..") || path.contains("/plugin-ui/") {
        return Err(ExtError::Invalid("invalid path".into()));
    }
    if path.contains(&format!("/plugins/{}/", crate::ID))
        || path.ends_with(&format!("/plugins/{}", crate::ID))
    {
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
    let deleted: usize = out.iter().map(ApiRequest::deleted).sum();
    if deleted > DELETE_MAX {
        return Err(ExtError::Invalid(format!(
            "this action would delete {deleted} things; one action deletes at most {DELETE_MAX}. Delete only what is really needed, in smaller actions the user confirms one by one."
        )));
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

/// Runs the confirmed requests in order and stops at the first failure. `Ok` = what was done,
/// `Err` = what was done before the failure and the error.
pub async fn run(host: &Host, user: Uuid, requests: &[ApiRequest]) -> ExtResult<String> {
    let mut done = Vec::new();
    for (index, request) in requests.iter().enumerate() {
        let params =
            json!({ "method": request.method, "path": request.path, "body": request.body });
        let reply = SystemHost::call(host, user, ops::API, params).await;
        let failure = match reply {
            Ok(reply) => {
                let status = reply["status"].as_u64().unwrap_or(0);
                if (200..300).contains(&status) {
                    done.push(format!("{} → {status}", request.summary()));
                    continue;
                }
                format!(
                    "{} → {status}: {}",
                    request.summary(),
                    error_of(&reply["body"])
                )
            }
            Err(e) => format!("{}: {e}", request.summary()),
        };
        let before = if done.is_empty() {
            String::new()
        } else {
            format!(" (done before it: {})", done.join("; "))
        };
        return Err(ExtError::Other(format!(
            "request {} of {} failed: {failure}{before}",
            index + 1,
            requests.len()
        )));
    }
    Ok(done.join("; "))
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
    fn at_most_ten_deletions_per_action() {
        let ten: Vec<Value> = (0..10)
            .map(|i| req("DELETE", &format!("admin/files/{i}"), Value::Null))
            .collect();
        assert!(check_requests(&json!(ten)).is_ok());
        let mut eleven = ten.clone();
        eleven.push(req("DELETE", "admin/files/x", Value::Null));
        assert!(check_requests(&json!(eleven)).is_err());
        // a bulk delete counts its list
        let ids: Vec<u32> = (0..11).collect();
        assert!(
            check_requests(&json!([req(
                "POST",
                "admin/items/bulk-delete",
                json!({ "ids": ids })
            )]))
            .is_err()
        );
        // a list in a change that deletes nothing does not count
        assert!(
            check_requests(&json!([req(
                "PUT",
                "admin/items/1/genres",
                json!({ "ids": ids })
            )]))
            .is_ok()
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
