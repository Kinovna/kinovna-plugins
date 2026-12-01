//! A plugin's local API for other plugins: `127.0.0.1` only (random port), random token
//! (new on every start) in `api.json` with owner-only permissions, and the bus services the
//! plugin offers.

use std::net::{Ipv4Addr, SocketAddr};
use std::path::Path;

use axum::Json;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use serde_json::json;

use crate::{API_FILE, ApiInfo, BUS_VERSION};

/// API error: HTTP status and `{"error": "..."}` (`404` unknown item, `400` invalid
/// request, `503` plugin still starting).
pub struct ApiError(pub ExtError);

impl From<ExtError> for ApiError {
    fn from(e: ExtError) -> Self {
        Self(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match &self.0 {
            ExtError::NotFound => StatusCode::NOT_FOUND,
            ExtError::Invalid(_) => StatusCode::BAD_REQUEST,
            ExtError::Unauthorized(_) => StatusCode::FORBIDDEN,
            ExtError::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        let message = match self.0 {
            ExtError::NotFound => "not found".to_owned(),
            other => other.to_string(),
        };
        (status, Json(json!({ "error": message }))).into_response()
    }
}

/// Result of handling an API call.
pub type ApiResult<T> = Result<Json<T>, ApiError>;

/// Token comparison without early exit.
pub fn same_token(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

async fn auth(State(token): State<String>, request: Request, next: Next) -> Response {
    let ok = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| same_token(t, &token));
    if !ok {
        return (
            StatusCode::UNAUTHORIZED,
            Json(json!({ "error": "invalid token" })),
        )
            .into_response();
    }
    next.run(request).await
}

/// `api.json` for the owner only (the token must not reach other users of the server).
pub fn write_info(data_dir: &Path, info: &ApiInfo) -> std::io::Result<()> {
    let file = data_dir.join(API_FILE);
    let tmp = data_dir.join(format!("{API_FILE}.tmp"));
    let text = serde_json::to_string_pretty(info).map_err(std::io::Error::other)?;
    let _ = std::fs::remove_file(&tmp);
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&tmp)?;
        f.write_all(text.as_bytes())?;
    }
    #[cfg(not(unix))]
    std::fs::write(&tmp, text)?;
    std::fs::rename(&tmp, &file)
}

/// What the plugin announces about itself in `api.json`.
pub struct Announce<'a> {
    /// Version of the plugin's own interface (`/v1/...`).
    pub version: u32,
    /// Human-readable name.
    pub name: &'a str,
    /// Bus services whose paths `router` contains (see [`crate::routes`]).
    pub services: &'a [&'a str],
}

/// Runs `router` on `127.0.0.1` with token verification and writes `api.json`; runs as long as
/// the plugin runs.
pub async fn serve(
    router: Router,
    data_dir: &Path,
    announce: Announce<'_>,
    host: &Host,
) -> ExtResult<()> {
    serve_with_public(router, Router::new(), data_dir, announce, host)
        .await
        .map(|_| ())
}

/// Like [`serve`], plus routes without a token (`public`: e.g. a file download via a random
/// link given to another plugin). Returns what was written to `api.json`.
pub async fn serve_with_public(
    router: Router,
    public: Router,
    data_dir: &Path,
    announce: Announce<'_>,
    host: &Host,
) -> ExtResult<ApiInfo> {
    let listener = tokio::net::TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
        .await
        .map_err(|e| ExtError::Other(format!("cannot start the local API: {e}")))?;
    let addr = listener
        .local_addr()
        .map_err(|e| ExtError::Other(e.to_string()))?;
    let token = hex::encode(rand::random::<[u8; 32]>());
    let info = ApiInfo {
        url: format!("http://{addr}"),
        token: token.clone(),
        version: announce.version,
        name: announce.name.into(),
        services: announce.services.iter().map(|s| (*s).to_owned()).collect(),
        bus: BUS_VERSION,
    };
    write_info(data_dir, &info)
        .map_err(|e| ExtError::Other(format!("cannot write {API_FILE}: {e}")))?;
    host.log("info", &format!("local API for other plugins on {addr}"))
        .await;
    let app = router
        .layer(middleware::from_fn_with_state(token, auth))
        .merge(public);
    let host = host.clone();
    tokio::spawn(async move {
        if let Err(e) = axum::serve(listener, app).await {
            host.log("error", &format!("local API stopped: {e}")).await;
        }
    });
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_tokens() {
        assert!(same_token("abc", "abc"));
        assert!(!same_token("abc", "abd"));
        assert!(!same_token("abc", "abcd"));
    }

    #[test]
    fn writes_a_private_api_file() {
        let dir = std::env::temp_dir().join(format!("kinovna-bus-api-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let info = ApiInfo {
            url: "http://127.0.0.1:1".into(),
            token: "t".into(),
            version: 1,
            name: "Test".into(),
            services: vec![crate::download::SERVICE.into()],
            bus: BUS_VERSION,
        };
        write_info(&dir, &info).unwrap();
        write_info(&dir, &info).unwrap();
        let read: ApiInfo =
            serde_json::from_str(&std::fs::read_to_string(dir.join(API_FILE)).unwrap()).unwrap();
        assert_eq!(read.token, "t");
        assert!(read.offers(crate::download::SERVICE));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(dir.join(API_FILE))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
