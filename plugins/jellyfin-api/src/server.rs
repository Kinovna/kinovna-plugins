//! HTTP server with the Jellyfin API. Jellyfin paths and query names are case-insensitive, so
//! routing is a `match` on lowercased path segments instead of an axum router.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::{App, ListQuery};
use crate::auth::ClientInfo;
use crate::dto::{self, Parent};
use crate::error::{ApiError, ApiResult};
use crate::ids::{self, MOVIES_VIEW, SERIES_VIEW, jf};
use crate::sessions::Session;

/// Jellyfin version the API corresponds to (clients check the minimum: the Android TV app
/// 0.20 with jellyfin-sdk-kotlin 1.8 refuses anything below 10.11.0).
pub const JELLYFIN_VERSION: &str = "10.11.11";
/// Thumbnail widths Kinovna serves by default (`images.widths`).
const WIDTHS: &[u32] = &[200, 400, 800, 1280, 1920];

pub fn router(app: Arc<App>) -> Router {
    Router::new().fallback(dispatch).with_state(app)
}

/// One request: lowercased path segments and query names.
struct Req {
    method: Method,
    query: HashMap<String, String>,
    headers: HeaderMap,
    body: Value,
    client: ClientInfo,
    /// Address of the app (behind a proxy on the local network the forwarded one).
    ip: String,
}

impl Req {
    fn param(&self, name: &str) -> Option<&str> {
        self.query
            .get(name)
            .map(String::as_str)
            .filter(|s| !s.is_empty())
    }

    /// Query parameter or body field (Jellyfin accepts both, case-insensitively).
    fn value(&self, name: &str) -> Option<String> {
        if let Some(v) = self.param(&name.to_lowercase()) {
            return Some(v.to_owned());
        }
        let obj = self.body.as_object()?;
        obj.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .and_then(|(_, v)| match v {
                Value::String(s) => Some(s.clone()),
                Value::Number(n) => Some(n.to_string()),
                Value::Bool(b) => Some(b.to_string()),
                _ => None,
            })
    }

    fn flag(&self, name: &str) -> Option<bool> {
        self.value(name).map(|v| v.eq_ignore_ascii_case("true"))
    }

    fn list(&self, name: &str) -> Vec<String> {
        self.param(name)
            .map(|v| {
                v.split([',', '|'])
                    .map(|s| s.trim().to_lowercase())
                    .filter(|s| !s.is_empty())
                    .collect()
            })
            .unwrap_or_default()
    }

    fn usize(&self, name: &str) -> Option<usize> {
        self.param(name).and_then(|v| v.parse().ok())
    }
}

fn parse_query(uri: &Uri) -> HashMap<String, String> {
    uri.query()
        .unwrap_or("")
        .split('&')
        .filter_map(|pair| {
            let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
            Some((decode(k)?.to_lowercase(), decode(v)?))
        })
        .collect()
}

/// Client address: `X-Forwarded-For` / `X-Real-IP` only from a proxy on the local network
/// (a public address could make them up), otherwise the connection address.
fn client_ip(peer: IpAddr, headers: &HeaderMap) -> String {
    let peer = peer.to_canonical();
    let trusted_proxy = match peer {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local(),
    };
    let forwarded = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
    };
    trusted_proxy
        .then(|| forwarded("x-forwarded-for").or_else(|| forwarded("x-real-ip")))
        .flatten()
        .unwrap_or(peer)
        .to_canonical()
        .to_string()
}

fn decode(s: &str) -> Option<String> {
    let s = s.replace('+', " ");
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Some(b) = std::str::from_utf8(&bytes[i + 1..i + 3])
                .ok()
                .and_then(|h| u8::from_str_radix(h, 16).ok())
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).ok()
}

async fn dispatch(
    State(app): State<Arc<App>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let query = parse_query(&uri);
    let client = ClientInfo::from_request(&headers, &query);
    let ip = client_ip(peer.ip(), &headers);
    let body = if body.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&body).unwrap_or(Value::Null)
    };
    let segments: Vec<String> = uri
        .path()
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_lowercase)
        .collect();
    let mut path: Vec<&str> = segments.iter().map(String::as_str).collect();
    // clients with a base URL `/jellyfin` or the older `/emby`
    if matches!(path.first(), Some(&"jellyfin" | &"emby")) {
        path.remove(0);
    }
    let req = Req {
        method,
        query,
        headers,
        body,
        client,
        ip,
    };
    match route(&app, &req, &path).await {
        Ok(res) => res,
        Err(e) => {
            if e.status.is_server_error() {
                app.log(
                    "warn",
                    &format!("{} {}: {}", req.method, uri.path(), e.message),
                )
                .await;
            }
            e.into_response()
        }
    }
}

fn no_content() -> Response {
    StatusCode::NO_CONTENT.into_response()
}

fn page(items: Vec<Value>, total: usize, start: usize) -> Response {
    Json(json!({ "Items": items, "TotalRecordCount": total, "StartIndex": start })).into_response()
}

fn empty_page() -> Response {
    page(Vec::new(), 0, 0)
}

async fn route(app: &App, req: &Req, path: &[&str]) -> ApiResult<Response> {
    let get = req.method == Method::GET || req.method == Method::HEAD;
    let post = req.method == Method::POST;
    let delete = req.method == Method::DELETE;
    // without sign-in
    match path {
        ["system", "info", "public"] if get => {
            return Ok(Json(info_public(app, req)).into_response());
        }
        ["system", "ping"] => return Ok(Json(json!("Jellyfin Server")).into_response()),
        ["branding", "configuration"] if get => {
            return Ok(Json(json!({
                "LoginDisclaimer": "",
                "CustomCss": "",
                "SplashscreenEnabled": false,
            }))
            .into_response());
        }
        ["branding", "css" | "css.css"] if get => return Ok(String::new().into_response()),
        ["users", "public"] if get => return Ok(Json(json!([])).into_response()),
        ["quickconnect", "enabled"] if get => return Ok(Json(json!(false)).into_response()),
        ["users", "authenticatebyname"] if post => return sign_in(app, req).await,
        ["items", id, "images", kind, ..] if get => return image(app, req, id, kind).await,
        _ => {}
    }
    let session = session(app, req).await?;
    let s = &session;
    let res = match path {
        ["system", "info"] if get => Json(info(app, req)).into_response(),
        ["system", "endpoint"] if get => {
            Json(json!({ "IsLocal": false, "IsInNetwork": true })).into_response()
        }
        ["users", "me"] if get => Json(user(app, s).await).into_response(),
        ["users"] if get => Json(json!([user(app, s).await])).into_response(),
        ["users", id] if get => {
            if ids::parse(id) != Some(s.user_id) {
                return Err(ApiError::not_found());
            }
            Json(user(app, s).await).into_response()
        }
        ["sessions", "logout"] if post => {
            app.sessions.sign_out(&s.token).await;
            no_content()
        }
        ["sessions", "capabilities"] | ["sessions", "capabilities", "full"] => no_content(),
        ["sessions"] if get => Json(json!([session_info(app, s)])).into_response(),
        ["displaypreferences", id] if get => {
            let client = req.param("client").unwrap_or("emby");
            Json(app.prefs.display_preferences(s.user_id, id, client).await).into_response()
        }
        ["displaypreferences", id] if post => {
            let client = req.param("client").unwrap_or("emby");
            app.prefs
                .set_display_preferences(s.user_id, id, client, &req.body)
                .await?;
            no_content()
        }
        ["users", _, "configuration"] | ["users", "configuration"] if post => {
            app.prefs.set_configuration(s.user_id, &req.body).await?;
            no_content()
        }
        ["userviews"] | ["users", _, "views"] if get => views(app, s),
        ["userviews", "groupingoptions"] | ["users", _, "groupingoptions"] => {
            Json(json!([])).into_response()
        }
        ["items", "latest"] | ["users", _, "items", "latest"] if get => latest(app, req, s).await?,
        ["useritems", "resume"] | ["users", _, "items", "resume"] if get => {
            resume(app, req, s).await?
        }
        ["items", "filters"] if get => filters(app, req, s, false).await?,
        ["items", "filters2"] if get => filters(app, req, s, true).await?,
        ["items"] | ["users", _, "items"] if get => items(app, req, s).await?,
        ["items", id] | ["users", _, "items", id] if get => item(app, s, id).await?,
        ["items", id, "playbackinfo"] if get || post => playback_info(app, req, s, id).await?,
        ["items", _, "intros"] | ["users", _, "items", _, "intros"] => empty_page(),
        [
            "items",
            _,
            "similar" | "specialfeatures" | "localtrailers" | "thememedia",
        ]
        | ["users", _, "items", _, "specialfeatures" | "localtrailers"]
        | ["shows", _, "similar" | "specialfeatures"]
        | ["movies", _, "similar"] => {
            if path.contains(&"similar") {
                empty_page()
            } else {
                Json(json!([])).into_response()
            }
        }
        ["videos", id, file] if get && file.starts_with("stream") => {
            stream(app, req, s, id).await?
        }
        ["videos", _, "additionalparts"] if get => empty_page(),
        ["items", id, "download"] if get => stream(app, req, s, id).await?,
        ["shows", id, "seasons"] if get => seasons(app, s, id).await?,
        ["shows", id, "episodes"] if get => episodes(app, req, s, id).await?,
        ["shows", "nextup"] if get => next_up(app, req, s).await?,
        ["sessions", "playing"] if post => report(app, req, s, None, "start").await?,
        ["sessions", "playing", "progress"] if post => {
            let event = if req.flag("IsPaused") == Some(true) {
                "pause"
            } else {
                "progress"
            };
            report(app, req, s, None, event).await?
        }
        ["sessions", "playing", "stopped"] if post => report(app, req, s, None, "stop").await?,
        ["sessions", "playing", "ping"] => no_content(),
        ["users", _, "playingitems", id] if post => report(app, req, s, Some(id), "start").await?,
        ["users", _, "playingitems", id, "progress"] if post => {
            report(app, req, s, Some(id), "progress").await?
        }
        ["users", _, "playingitems", id] if delete => report(app, req, s, Some(id), "stop").await?,
        ["users", _, "playeditems", id] | ["userplayeditems", id] if post || delete => {
            played(app, s, id, post).await?
        }
        ["users", _, "favoriteitems", id] | ["userfavoriteitems", id] if post || delete => {
            favorite(app, s, id, post).await?
        }
        ["users", _, "items", id, "userdata"] | ["useritems", id, "userdata"] if get => {
            let id = parse(id)?;
            let detail = app.detail(s, id).await?;
            Json(dto::user_data(id, detail.get("user_data"))).into_response()
        }
        ["genres"] if get => genres(app, req, s).await?,
        ["studios" | "persons" | "artists" | "musicgenres" | "years" | "playlists"]
        | ["livetv", ..]
        | ["channels", ..]
        | ["mediasegments", _] => empty_page(),
        ["localization", ..] | ["plugins"] | ["scheduledtasks"] => Json(json!([])).into_response(),
        _ => {
            app.log(
                "info",
                &format!("unsupported: {} /{}", req.method, path.join("/")),
            )
            .await;
            return Err(ApiError::not_found());
        }
    };
    Ok(res)
}

fn parse(id: &str) -> ApiResult<Uuid> {
    ids::parse(id).ok_or_else(ApiError::not_found)
}

async fn session(app: &App, req: &Req) -> ApiResult<Session> {
    let token = req
        .client
        .token
        .as_deref()
        .ok_or_else(ApiError::unauthorized)?;
    let session = app.sessions.get(token).await?;
    app.sessions.seen_from(&req.ip, token).await;
    Ok(session)
}

// ---------------------------------------------------------------------------------- system & user

/// Address the app reached the server at; behind a TLS-terminating proxy the scheme comes
/// from `X-Forwarded-Proto`, so apps that reuse it stay on HTTPS.
fn local_address(req: &Req) -> String {
    let scheme = req
        .headers
        .get("x-forwarded-proto")
        .and_then(|h| h.to_str().ok())
        .and_then(|h| h.split(',').next())
        .map(str::trim)
        .filter(|s| *s == "https" || *s == "http")
        .unwrap_or("http");
    req.headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .map(|h| format!("{scheme}://{h}"))
        .unwrap_or_default()
}

fn info_public(app: &App, req: &Req) -> Value {
    json!({
        "LocalAddress": local_address(req),
        "ServerName": app.server_name,
        "Version": JELLYFIN_VERSION,
        "ProductName": "Jellyfin Server",
        "OperatingSystem": "",
        "Id": app.server_id,
        "StartupWizardCompleted": true,
    })
}

fn info(app: &App, req: &Req) -> Value {
    let mut v = info_public(app, req);
    let extra = json!({
        "OperatingSystemDisplayName": "",
        "PackageName": "",
        "HasPendingRestart": false,
        "IsShuttingDown": false,
        "SupportsLibraryMonitor": false,
        "WebSocketPortNumber": 0,
        "CompletedInstallations": [],
        "CanSelfRestart": false,
        "CanLaunchWebBrowser": false,
        "ProgramDataPath": "",
        "WebPath": "",
        "ItemsByNamePath": "",
        "CachePath": "",
        "LogPath": "",
        "InternalMetadataPath": "",
        "TranscodingTempPath": "",
        "CastReceiverApplications": [],
        "HasUpdateAvailable": false,
        "EncoderLocation": "NotFound",
        "SystemArchitecture": "X64",
    });
    if let (Some(obj), Value::Object(extra)) = (v.as_object_mut(), extra) {
        obj.extend(extra);
    }
    v
}

async fn user(app: &App, s: &Session) -> Value {
    let configuration = app.prefs.configuration(s.user_id).await;
    json!({
        "Name": s.user_name,
        "ServerId": app.server_id,
        "Id": jf(s.user_id),
        "HasPassword": true,
        "HasConfiguredPassword": true,
        "HasConfiguredEasyPassword": false,
        "EnableAutoLogin": false,
        "Configuration": configuration,
        "Policy": {
            "IsAdministrator": false,
            "IsHidden": false,
            "EnableCollectionManagement": false,
            "EnableSubtitleManagement": false,
            "EnableLyricManagement": false,
            "IsDisabled": false,
            "BlockedTags": [],
            "AllowedTags": [],
            "EnableUserPreferenceAccess": true,
            "AccessSchedules": [],
            "BlockUnratedItems": [],
            "EnableRemoteControlOfOtherUsers": false,
            "EnableSharedDeviceControl": false,
            "EnableRemoteAccess": true,
            "EnableLiveTvManagement": false,
            "EnableLiveTvAccess": false,
            "EnableMediaPlayback": true,
            "EnableAudioPlaybackTranscoding": false,
            "EnableVideoPlaybackTranscoding": false,
            "EnablePlaybackRemuxing": false,
            "ForceRemoteSourceTranscoding": false,
            "EnableContentDeletion": false,
            "EnableContentDeletionFromFolders": [],
            "EnableContentDownloading": true,
            "EnableSyncTranscoding": false,
            "EnableMediaConversion": false,
            "EnabledDevices": [],
            "EnableAllDevices": true,
            "EnabledChannels": [],
            "EnableAllChannels": true,
            "EnabledFolders": [],
            "EnableAllFolders": true,
            "InvalidLoginAttemptCount": 0,
            "LoginAttemptsBeforeLockout": -1,
            "MaxActiveSessions": 0,
            "EnablePublicSharing": false,
            "BlockedMediaFolders": [],
            "BlockedChannels": [],
            "RemoteClientBitrateLimit": 0,
            "AuthenticationProviderId": "Jellyfin.Server.Implementations.Users.DefaultAuthenticationProvider",
            "PasswordResetProviderId": "Jellyfin.Server.Implementations.Users.DefaultPasswordResetProvider",
            "SyncPlayAccess": "None",
        },
    })
}

fn session_info(app: &App, s: &Session) -> Value {
    json!({
        "Id": s.token.get(..32).unwrap_or(&s.token),
        "UserId": jf(s.user_id),
        "UserName": s.user_name,
        "Client": s.client,
        "DeviceName": s.device,
        "DeviceId": s.device_id,
        "ApplicationVersion": s.version,
        "ServerId": app.server_id,
        "IsActive": true,
        "SupportsMediaControl": false,
        "SupportsRemoteControl": false,
        "HasCustomDeviceName": false,
        "PlayableMediaTypes": ["Video"],
        "SupportedCommands": [],
        "AdditionalUsers": [],
        "NowPlayingQueue": [],
        "NowPlayingQueueFullItems": [],
    })
}

async fn sign_in(app: &App, req: &Req) -> ApiResult<Response> {
    let username = req
        .value("Username")
        .ok_or_else(|| ApiError::bad_request("Username is required"))?;
    let password = req
        .value("Pw")
        .or_else(|| req.value("Password"))
        .unwrap_or_default();
    if let Some(wait) = app.sign_in_throttle.blocked(&req.ip).await {
        app.log(
            "warn",
            &format!("sign-in from {} blocked after repeated failures", req.ip),
        )
        .await;
        let mut res = ApiError::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many failed sign-ins, try again later",
        )
        .into_response();
        if let Ok(v) = HeaderValue::from_str(&wait.to_string()) {
            res.headers_mut().insert(header::RETRY_AFTER, v);
        }
        return Ok(res);
    }
    let s = match app
        .sessions
        .sign_in(&req.client, &username, &password, Some(&req.ip))
        .await
    {
        Ok(s) => s,
        Err(e) => {
            if e.status == StatusCode::UNAUTHORIZED {
                app.sign_in_throttle.failed(&req.ip).await;
                app.log(
                    "info",
                    &format!("failed sign-in of {username} from {}", req.ip),
                )
                .await;
            }
            return Err(e);
        }
    };
    app.sign_in_throttle.succeeded(&req.ip).await;
    app.log(
        "info",
        &format!(
            "{} signed in from {} ({})",
            s.user_name,
            req.client.device_name(),
            req.ip
        ),
    )
    .await;
    Ok(Json(json!({
        "User": user(app, &s).await,
        "SessionInfo": session_info(app, &s),
        "AccessToken": s.token,
        "ServerId": app.server_id,
    }))
    .into_response())
}

// ---------------------------------------------------------------------------------- library

/// Names of the views in the user's language.
fn view_names(language: &str) -> (&'static str, &'static str) {
    match language {
        "cs" | "sk" => ("Filmy", "Seriály"),
        _ => ("Movies", "Shows"),
    }
}

fn view_item(app: &App, s: &Session, id: Uuid) -> Option<Value> {
    let (movies, series) = view_names(&s.language);
    match id {
        MOVIES_VIEW => Some(dto::view(id, movies, "movies", &app.server_id)),
        SERIES_VIEW => Some(dto::view(id, series, "tvshows", &app.server_id)),
        _ => None,
    }
}

fn views(app: &App, s: &Session) -> Response {
    let items: Vec<Value> = [MOVIES_VIEW, SERIES_VIEW]
        .into_iter()
        .filter_map(|id| view_item(app, s, id))
        .collect();
    page(items, 2, 0)
}

fn map(app: &App, items: &[Value], parent: Option<Uuid>) -> Vec<Value> {
    items
        .iter()
        .map(|v| dto::item(v, &app.server_id, Parent { id: parent }))
        .collect()
}

async fn item(app: &App, s: &Session, id: &str) -> ApiResult<Response> {
    let id = parse(id)?;
    if let Some(view) = view_item(app, s, id) {
        return Ok(Json(view).into_response());
    }
    let detail = app.detail(s, id).await?;
    let mut out = dto::item(&detail, &app.server_id, Parent::default());
    if matches!(detail["kind"].as_str(), Some("movie" | "episode")) {
        let mut sources = dto::media_sources(&detail, &s.token);
        // asked for a version (media source ID): it goes first with its streams
        let version = jf(id);
        if let Some(pos) = sources.iter().position(|src| src["Id"] == version.as_str()) {
            let chosen = sources.remove(pos);
            sources.insert(0, chosen);
        }
        out["MediaSources"] = json!(sources);
        if let Some(first) = out["MediaSources"].get(0).cloned() {
            out["MediaStreams"] = first["MediaStreams"].clone();
            out["Container"] = first["Container"].clone();
        }
    }
    if detail["kind"] == "episode"
        && let Some(series) = detail["series_id"].as_str().and_then(ids::parse)
        && let Some(known) = app.known_images(series).await
        && let Some(url) = dto::image_for("series", &known.images, "Primary")
    {
        out["SeriesPrimaryImageTag"] = json!(dto::image_tag(url));
    }
    Ok(Json(out).into_response())
}

/// Kinovna sorting from Jellyfin `SortBy` / `SortOrder`.
fn sorting(req: &Req) -> (&'static str, Option<&'static str>) {
    let by = req.list("sortby");
    let sort = match by.first().map(String::as_str) {
        Some("productionyear" | "premieredate") => "year",
        Some("datecreated" | "datelastcontentadded" | "dateplayed") => "added",
        Some("communityrating" | "criticrating") => "rating",
        _ => "title",
    };
    let order = match req.param("sortorder").map(str::to_lowercase).as_deref() {
        Some(o) if o.starts_with("desc") => Some("desc"),
        Some(o) if o.starts_with("asc") => Some("asc"),
        _ => None,
    };
    (sort, order)
}

/// `IsFavorite=true` or `Filters=IsFavorite`.
fn favorite_filter(req: &Req) -> Option<bool> {
    req.flag("IsFavorite").or_else(|| {
        req.list("filters")
            .iter()
            .any(|f| f == "isfavorite" || f == "isfavoriteorlikes")
            .then_some(true)
    })
}

/// Filters on the user's watch state (`Filters=IsPlayed,IsFavorite`, `IsPlayed=true`).
fn watch_filter(req: &Req, items: Vec<Value>) -> Vec<Value> {
    let filters = req.list("filters");
    let played = req
        .flag("IsPlayed")
        .or_else(|| filters.iter().any(|f| f == "isplayed").then_some(true))
        .or_else(|| filters.iter().any(|f| f == "isunplayed").then_some(false));
    let favorite = favorite_filter(req);
    items
        .into_iter()
        .filter(|v| {
            let data = &v["user_data"];
            played.is_none_or(|p| data["watched"].as_bool().unwrap_or(false) == p)
                && favorite.is_none_or(|f| data["favorite"].as_bool().unwrap_or(false) == f)
        })
        .collect()
}

/// Page of the items by `StartIndex` and `Limit`.
fn slice(req: &Req, items: Vec<Value>) -> (Vec<Value>, usize, usize) {
    let total = items.len();
    let start = req.usize("startindex").unwrap_or(0).min(total);
    let limit = req.usize("limit").unwrap_or(total);
    let page = items.into_iter().skip(start).take(limit).collect();
    (page, total, start)
}

/// Kinovna kind of the requested Jellyfin types (`None` = both, `Some(None)` = nothing Kinovna has).
fn kind_of(types: &[String]) -> Option<Option<&'static str>> {
    let movie = types.iter().any(|t| t == "movie");
    let series = types.iter().any(|t| t == "series");
    match (types.is_empty(), movie, series) {
        (true, _, _) | (false, true, true) => None,
        (false, true, false) => Some(Some("movie")),
        (false, false, true) => Some(Some("series")),
        (false, false, false) => Some(None),
    }
}

async fn genre_names(app: &App, req: &Req, s: &Session) -> ApiResult<Vec<String>> {
    let mut names: Vec<String> = req
        .param("genres")
        .map(|g| g.split('|').map(str::to_owned).collect())
        .unwrap_or_default();
    let wanted: Vec<Uuid> = req
        .param("genreids")
        .map(|g| g.split([',', '|']).filter_map(ids::parse).collect())
        .unwrap_or_default();
    if !wanted.is_empty() {
        let all = app.kinovna.get(&s.access, "/genres", &[]).await?;
        for g in all.as_array().into_iter().flatten() {
            if let Some(name) = g["name"].as_str()
                && wanted.contains(&dto::name_id(name))
            {
                names.push(name.to_owned());
            }
        }
    }
    Ok(names)
}

async fn items(app: &App, req: &Req, s: &Session) -> ApiResult<Response> {
    // specific items
    let wanted: Vec<Uuid> = req
        .param("ids")
        .map(|v| v.split(',').filter_map(ids::parse).collect())
        .unwrap_or_default();
    if !wanted.is_empty() {
        let mut out = Vec::new();
        for id in wanted.into_iter().take(200) {
            if let Some(view) = view_item(app, s, id) {
                out.push(view);
            } else if let Ok(detail) = app.detail(s, id).await {
                out.push(dto::item(&detail, &app.server_id, Parent::default()));
            }
        }
        let total = out.len();
        return Ok(page(out, total, 0));
    }
    let types = req.list("includeitemtypes");
    if req.list("filters").iter().any(|f| f == "isresumable") {
        return resume(app, req, s).await;
    }
    let parent = req.param("parentid").and_then(ids::parse);
    // favorites across the library (also episodes): the user's favorites list
    if favorite_filter(req) == Some(true) && parent.is_none_or(|p| ids::view_kind(p).is_some()) {
        let mut list = app.favorites(s).await?;
        if let Some(kind) = parent.and_then(ids::view_kind) {
            list.retain(|v| v["kind"] == kind);
        }
        let list = watch_filter(req, by_type(req, list));
        let (page_items, total, start) = slice(req, list);
        return Ok(page(map(app, &page_items, None), total, start));
    }
    let (list, parent_for_map) = match parent {
        Some(p) if p == MOVIES_VIEW || p == SERIES_VIEW => {
            (library_list(app, req, s, ids::view_kind(p)).await?, None)
        }
        Some(p) => {
            let mut children = app.children(s, p).await?;
            let seasons = children.iter().all(|c| c["kind"] == "season");
            if seasons && !children.is_empty() && types.iter().any(|t| t == "episode") {
                let mut episodes = Vec::new();
                for season in &children {
                    if let Some(id) = season["id"].as_str().and_then(ids::parse) {
                        episodes.extend(app.children(s, id).await?);
                    }
                }
                children = episodes;
                (children, None)
            } else {
                (children, Some(p))
            }
        }
        None => match kind_of(&types) {
            Some(None) => (Vec::new(), None),
            Some(kind) => (library_list(app, req, s, kind).await?, None),
            None => (library_list(app, req, s, None).await?, None),
        },
    };
    let list = watch_filter(req, list);
    let (page_items, total, start) = slice(req, list);
    Ok(page(map(app, &page_items, parent_for_map), total, start))
}

async fn library_list(
    app: &App,
    req: &Req,
    s: &Session,
    kind: Option<&'static str>,
) -> ApiResult<Vec<Value>> {
    let (sort, order) = sorting(req);
    let genres = genre_names(app, req, s).await?;
    let query = ListQuery {
        kind,
        q: req.param("searchterm").map(str::to_owned),
        genre: genres.into_iter().next(),
        year: req
            .param("years")
            .and_then(|y| y.split(',').next())
            .and_then(|y| y.parse().ok()),
        sort,
        order,
    };
    Ok(app.list(s, &query).await?.as_ref().clone())
}

/// Item types of a home row by `IncludeItemTypes`.
fn by_type(req: &Req, items: Vec<Value>) -> Vec<Value> {
    let types = req.list("includeitemtypes");
    if types.is_empty() {
        return items;
    }
    items
        .into_iter()
        .filter(|v| {
            let t = dto::item_type(v["kind"].as_str().unwrap_or("")).to_lowercase();
            types.contains(&t)
        })
        .collect()
}

async fn resume(app: &App, req: &Req, s: &Session) -> ApiResult<Response> {
    let list = by_type(req, app.home_row(s, "core.continue").await?);
    let (items, total, start) = slice(req, list);
    Ok(page(map(app, &items, None), total, start))
}

async fn next_up(app: &App, req: &Req, s: &Session) -> ApiResult<Response> {
    let mut list = app.home_row(s, "core.next_up").await?;
    if let Some(series) = req.param("seriesid").and_then(ids::parse) {
        list.retain(|v| v["series_id"].as_str().and_then(ids::parse) == Some(series));
    }
    let (items, total, start) = slice(req, list);
    Ok(page(map(app, &items, None), total, start))
}

/// `/Items/Latest`: an array (not a page).
async fn latest(app: &App, req: &Req, s: &Session) -> ApiResult<Response> {
    let parent = req.param("parentid").and_then(ids::parse);
    let mut list = Vec::new();
    if parent.is_none() || parent == Some(MOVIES_VIEW) {
        list.extend(app.home_row(s, "core.latest_movies").await?);
    }
    if parent.is_none() || parent == Some(SERIES_VIEW) {
        list.extend(app.home_row(s, "core.latest_series").await?);
    }
    let list = watch_filter(req, by_type(req, list));
    let limit = req.usize("limit").unwrap_or(20);
    let items: Vec<Value> = list.into_iter().take(limit).collect();
    Ok(Json(map(app, &items, None)).into_response())
}

async fn seasons(app: &App, s: &Session, id: &str) -> ApiResult<Response> {
    let series = parse(id)?;
    let list: Vec<Value> = app
        .children(s, series)
        .await?
        .into_iter()
        .filter(|v| v["kind"] == "season")
        .collect();
    let total = list.len();
    let mut items = map(app, &list, Some(series));
    for item in &mut items {
        item["SeriesId"] = json!(jf(series));
    }
    Ok(page(items, total, 0))
}

async fn episodes(app: &App, req: &Req, s: &Session, id: &str) -> ApiResult<Response> {
    let series = parse(id)?;
    let seasons: Vec<(Uuid, Option<i64>)> = match req.param("seasonid").and_then(ids::parse) {
        Some(season) => vec![(season, None)],
        None => app
            .children(s, series)
            .await?
            .iter()
            .filter(|v| v["kind"] == "season")
            .filter_map(|v| {
                Some((
                    v["id"].as_str().and_then(ids::parse)?,
                    v["season_number"].as_i64(),
                ))
            })
            .collect(),
    };
    let wanted_season = req.param("season").and_then(|n| n.parse::<i64>().ok());
    let mut items = Vec::new();
    for (season, number) in seasons {
        if wanted_season.is_some() && number.is_some() && number != wanted_season {
            continue;
        }
        let episodes = app.children(s, season).await?;
        let mut mapped = map(app, &episodes, Some(season));
        for item in &mut mapped {
            item["SeriesId"] = json!(jf(series));
        }
        items.extend(mapped);
    }
    if let Some(start) = req.param("startitemid").and_then(ids::parse) {
        let start = jf(start);
        if let Some(pos) = items.iter().position(|v| v["Id"] == start.as_str()) {
            items.drain(..pos);
        }
    }
    let (items, total, start) = slice(req, items);
    Ok(page(items, total, start))
}

async fn genres(app: &App, req: &Req, s: &Session) -> ApiResult<Response> {
    let mut params = Vec::new();
    if let Some(kind) = req
        .param("parentid")
        .and_then(ids::parse)
        .and_then(ids::view_kind)
    {
        params.push(("kind", kind.to_owned()));
    }
    let all = app.kinovna.get(&s.access, "/genres", &params).await?;
    let list: Vec<Value> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| {
            let name = g["name"].as_str()?;
            Some(json!({
                "Name": name,
                "Id": jf(dto::name_id(name)),
                "ServerId": app.server_id,
                "Type": "Genre",
                "IsFolder": true,
                "ImageTags": {},
                "BackdropImageTags": [],
                "ChildCount": g["count"],
            }))
        })
        .collect();
    let (items, total, start) = slice(req, list);
    Ok(page(items, total, start))
}

async fn filters(app: &App, req: &Req, s: &Session, v2: bool) -> ApiResult<Response> {
    let mut params = Vec::new();
    if let Some(kind) = req
        .param("parentid")
        .and_then(ids::parse)
        .and_then(ids::view_kind)
    {
        params.push(("kind", kind.to_owned()));
    }
    let all = app.kinovna.get(&s.access, "/genres", &params).await?;
    let names: Vec<&str> = all
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|g| g["name"].as_str())
        .collect();
    let out = if v2 {
        let genres: Vec<Value> = names
            .iter()
            .map(|n| json!({ "Name": n, "Id": jf(dto::name_id(n)) }))
            .collect();
        json!({ "Genres": genres, "Tags": [] })
    } else {
        json!({ "Genres": names, "Tags": [], "OfficialRatings": [], "Years": [] })
    };
    Ok(Json(out).into_response())
}

// ---------------------------------------------------------------------------------- playback

async fn playback_info(app: &App, req: &Req, s: &Session, id: &str) -> ApiResult<Response> {
    let id = parse(id)?;
    let detail = app.detail(s, id).await?;
    let mut sources = dto::media_sources(&detail, &s.token);
    if let Some(wanted) = req.value("MediaSourceId").as_deref().and_then(ids::parse) {
        let wanted = jf(wanted);
        sources.retain(|src| src["Id"] == wanted.as_str());
    }
    if sources.is_empty() {
        return Ok(Json(json!({
            "MediaSources": [],
            "ErrorCode": "NoCompatibleStream",
        }))
        .into_response());
    }
    Ok(Json(json!({
        "MediaSources": sources,
        "PlaySessionId": jf(Uuid::now_v7()),
    }))
    .into_response())
}

/// Version to play: `MediaSourceId`, otherwise the first playable one.
async fn file_of(app: &App, req: &Req, s: &Session, item: Uuid) -> ApiResult<Uuid> {
    if let Some(id) = req.value("MediaSourceId").as_deref().and_then(ids::parse) {
        return Ok(id);
    }
    let detail = app.detail(s, item).await?;
    dto::media_sources(&detail, &s.token)
        .first()
        .and_then(|src| src["Id"].as_str())
        .and_then(ids::parse)
        .ok_or_else(ApiError::not_found)
}

async fn stream(app: &App, req: &Req, s: &Session, id: &str) -> ApiResult<Response> {
    let item = parse(id)?;
    let file = file_of(app, req, s, item).await?;
    let head = req.method == Method::HEAD;
    let upstream = app
        .kinovna
        .stream(&s.access, file, head, &req.headers)
        .await?;
    let status = StatusCode::from_u16(upstream.status().as_u16()).unwrap_or(StatusCode::OK);
    let mut builder = Response::builder().status(status);
    for name in [
        header::CONTENT_TYPE,
        header::CONTENT_LENGTH,
        header::CONTENT_RANGE,
        header::ACCEPT_RANGES,
        header::LAST_MODIFIED,
        header::ETAG,
        header::CONTENT_DISPOSITION,
    ] {
        if let Some(value) = upstream.headers().get(name.as_str())
            && let Ok(value) = HeaderValue::from_bytes(value.as_bytes())
        {
            builder = builder.header(name, value);
        }
    }
    let body = if head {
        Body::empty()
    } else {
        Body::from_stream(upstream.bytes_stream())
    };
    builder
        .body(body)
        .map_err(|e| ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
}

/// Playback report → Kinovna `PUT /playback/progress`.
async fn report(
    app: &App,
    req: &Req,
    s: &Session,
    item: Option<&str>,
    event: &str,
) -> ApiResult<Response> {
    let item = item
        .map(str::to_owned)
        .or_else(|| req.value("ItemId"))
        .as_deref()
        .and_then(ids::parse)
        .ok_or_else(|| ApiError::bad_request("ItemId is required"))?;
    let Some(ticks) = req
        .value("PositionTicks")
        .and_then(|t| t.parse::<i64>().ok())
    else {
        // start without a position (some clients): nothing to save
        return Ok(no_content());
    };
    let mut body = json!({
        "media_item_id": item,
        "position_ms": ids::ms(ticks).max(0),
        "event": event,
    });
    if let Some(file) = req.value("MediaSourceId").as_deref().and_then(ids::parse) {
        body["media_file_id"] = json!(file);
    }
    if let Some(session) = req.value("PlaySessionId").as_deref().and_then(ids::parse) {
        body["session_id"] = json!(session);
    }
    app.kinovna
        .send(
            reqwest::Method::PUT,
            &s.access,
            "/playback/progress",
            Some(body),
        )
        .await?;
    if event == "stop" {
        app.forget_lists(s.user_id).await;
    }
    Ok(no_content())
}

async fn favorite(app: &App, s: &Session, id: &str, add: bool) -> ApiResult<Response> {
    let id = app.title_of(parse(id)?).await;
    let method = if add {
        reqwest::Method::PUT
    } else {
        reqwest::Method::DELETE
    };
    app.kinovna
        .send(method, &s.access, &format!("/items/{id}/favorite"), None)
        .await?;
    app.forget_lists(s.user_id).await;
    let detail = app.detail(s, id).await?;
    Ok(Json(dto::user_data(id, detail.get("user_data"))).into_response())
}

async fn played(app: &App, s: &Session, id: &str, watched: bool) -> ApiResult<Response> {
    let id = parse(id)?;
    let method = if watched {
        reqwest::Method::POST
    } else {
        reqwest::Method::DELETE
    };
    app.kinovna
        .send(method, &s.access, &format!("/items/{id}/watched"), None)
        .await?;
    app.forget_lists(s.user_id).await;
    let detail = app.detail(s, id).await?;
    Ok(Json(dto::user_data(id, detail.get("user_data"))).into_response())
}

// ---------------------------------------------------------------------------------- images

/// Kinovna thumbnail width for the requested size (`None` = original).
fn thumbnail_width(req: &Req) -> Option<u32> {
    let wanted = ["maxwidth", "fillwidth", "width"]
        .iter()
        .find_map(|k| req.param(k).and_then(|v| v.parse::<f64>().ok()))?;
    WIDTHS.iter().copied().find(|w| f64::from(*w) >= wanted)
}

async fn image(app: &App, req: &Req, id: &str, kind: &str) -> ApiResult<Response> {
    let id = parse(id)?;
    // the request token, otherwise the session signed in from the same address (clients load
    // images without the token); an address without a signed-in app gets no images
    let own = match req.client.token.as_deref() {
        Some(t) => app.sessions.get(t).await.ok(),
        None => app.sessions.last_from(&req.ip).await,
    }
    .ok_or_else(ApiError::unauthorized)?;
    let mut known = app.known_images(id).await;
    if known.is_none() {
        let _ = app.detail(&own, id).await;
        known = app.known_images(id).await;
    }
    let known = known.ok_or_else(ApiError::not_found)?;
    let url = dto::image_for(&known.kind, &known.images, kind)
        .ok_or_else(ApiError::not_found)?
        .to_owned();
    let width = thumbnail_width(req);
    let upstream = match app.kinovna.image(&url, width).await {
        Ok(res) => res,
        Err(e) if e.status == StatusCode::BAD_REQUEST && width.is_some() => {
            app.kinovna.image(&url, None).await?
        }
        Err(e) if matches!(e.status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) => {
            // signature expired: fresh addresses from the detail
            app.detail(&own, id).await?;
            let fresh = app.known_images(id).await.ok_or_else(ApiError::not_found)?;
            let url =
                dto::image_for(&fresh.kind, &fresh.images, kind).ok_or_else(ApiError::not_found)?;
            app.kinovna.image(url, width).await?
        }
        Err(e) => return Err(e),
    };
    let content_type = upstream
        .headers()
        .get(header::CONTENT_TYPE.as_str())
        .and_then(|v| HeaderValue::from_bytes(v.as_bytes()).ok())
        .unwrap_or(HeaderValue::from_static("image/jpeg"));
    let bytes = upstream
        .bytes()
        .await
        .map_err(|e| ApiError::new(StatusCode::BAD_GATEWAY, e.to_string()))?;
    Ok((
        [
            (header::CONTENT_TYPE, content_type),
            (
                header::CACHE_CONTROL,
                HeaderValue::from_static("public, max-age=86400"),
            ),
        ],
        bytes,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn req(query: &str) -> Req {
        let uri: Uri = format!("/Items?{query}").parse().unwrap();
        Req {
            method: Method::GET,
            query: parse_query(&uri),
            headers: HeaderMap::new(),
            body: Value::Null,
            client: ClientInfo::default(),
            ip: "127.0.0.1".into(),
        }
    }

    #[test]
    fn forwarded_address_only_from_local_proxy() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "203.0.113.7, 10.0.0.1".parse().unwrap());
        let local: IpAddr = "172.25.60.60".parse().unwrap();
        let public: IpAddr = "198.51.100.1".parse().unwrap();
        assert_eq!(client_ip(local, &headers), "203.0.113.7");
        assert_eq!(client_ip(public, &headers), "198.51.100.1");
        assert_eq!(client_ip(local, &HeaderMap::new()), "172.25.60.60");
    }

    #[test]
    fn query_names_are_case_insensitive() {
        let r = req(
            "SortBy=PremiereDate,SortName&SortOrder=Descending&StartIndex=2&SearchTerm=Pán%20prstenů",
        );
        assert_eq!(sorting(&r), ("year", Some("desc")));
        assert_eq!(r.usize("startindex"), Some(2));
        assert_eq!(r.param("searchterm"), Some("Pán prstenů"));
    }

    #[test]
    fn kinds_of_requested_types() {
        assert_eq!(kind_of(&[]), None);
        assert_eq!(kind_of(&["movie".into()]), Some(Some("movie")));
        assert_eq!(kind_of(&["movie".into(), "series".into()]), None);
        assert_eq!(kind_of(&["boxset".into()]), Some(None));
    }

    #[test]
    fn paging_and_watch_filters() {
        let items: Vec<Value> = (0..5)
            .map(|n| json!({ "id": n, "user_data": { "watched": n % 2 == 0 } }))
            .collect();
        let r = req("Filters=IsUnplayed&StartIndex=1&Limit=1");
        let filtered = watch_filter(&r, items);
        assert_eq!(filtered.len(), 2);
        let (page, total, start) = slice(&r, filtered);
        assert_eq!((page.len(), total, start), (1, 2, 1));
        assert_eq!(page[0]["id"], 3);
    }

    #[test]
    fn thumbnail_width_rounds_up() {
        assert_eq!(thumbnail_width(&req("maxWidth=300")), Some(400));
        assert_eq!(thumbnail_width(&req("fillWidth=1920")), Some(1920));
        assert_eq!(thumbnail_width(&req("maxWidth=4000")), None);
        assert_eq!(thumbnail_width(&req("")), None);
    }
}
