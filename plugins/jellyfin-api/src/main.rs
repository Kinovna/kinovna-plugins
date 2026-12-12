//! Jellyfin API for Kinovna: Jellyfin apps (Infuse, Swiftfin, Findroid, Kodi with the Jellyfin
//! add-on…) connect to the plugin's own port and see the Kinovna library. The plugin only
//! translates: every call goes to the Kinovna REST API with the signed-in user's token, so
//! permissions, parental locks and watch state stay Kinovna's. Direct play only (no transcoding).

#![recursion_limit = "256"]

mod app;
mod auth;
mod dto;
mod error;
mod ids;
mod kinovna;
mod prefs;
mod server;
mod sessions;
mod throttle;

use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;

use kinovna_extensions::host::KvStore;
use kinovna_plugin_sdk::kit::{section, spec};
use kinovna_plugin_sdk::protocol::permissions;
use kinovna_plugin_sdk::{
    Capabilities, ExtError, ExtResult, Host, Plugin, PluginInfo, SettingKind, async_trait,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::app::App;
use crate::kinovna::Kinovna;
use crate::sessions::Sessions;

pub const ID: &str = "jellyfin-api";
const PORT: &str = "plugin.jellyfin-api.port";
const KINOVNA_URL: &str = "plugin.jellyfin-api.kinovna_url";
const SERVER_NAME: &str = "plugin.jellyfin-api.server_name";
const DEFAULT_PORT: u16 = 8098;
const DEFAULT_KINOVNA_URL: &str = "http://127.0.0.1:8096";

#[derive(Default)]
struct JellyfinApi;

/// Server ID for Jellyfin apps (generated once, kept in the plugin storage).
async fn server_id(host: &Host) -> String {
    if let Ok(Some(Value::String(id))) = KvStore::get(host, "server_id").await {
        return id;
    }
    let id = ids::jf(Uuid::now_v7());
    let _ = KvStore::set(host, "server_id", json!(id)).await;
    id
}

#[async_trait]
impl Plugin for JellyfinApi {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: ID.into(),
            name: "Jellyfin API".into(),
            version: env!("CARGO_PKG_VERSION").into(),
            description: "Lets Jellyfin apps (Infuse, Swiftfin, Findroid, Kodi with Jellyfin add-on…) connect to Kinovna: browse movies and series, play files directly and keep watch progress in sync. Users sign in with their Kinovna name and password. No transcoding.".into(),
            author: "Kinovna".into(),
            homepage: String::new(),
            protocol: kinovna_plugin_sdk::protocol::PROTOCOL_VERSION,
            permissions: vec![permissions::NETWORK.into()],
            user_permissions: Vec::new(),
            capabilities: Capabilities::default(),
            settings: vec![
                section(
                    spec(
                        PORT,
                        "Port",
                        "Port the Jellyfin apps connect to (server address http://<server>:<port>). Restart the plugin after a change.",
                        SettingKind::Integer { min: 1024, max: 65535 },
                        json!(DEFAULT_PORT),
                        false,
                    ),
                    "Jellyfin server",
                    "Users add the server in their Jellyfin app and sign in with their Kinovna name and password.",
                ),
                spec(
                    SERVER_NAME,
                    "Server name",
                    "Name the Jellyfin apps show.",
                    SettingKind::String { max_len: Some(64) },
                    json!("Kinovna"),
                    false,
                ),
                spec(
                    KINOVNA_URL,
                    "Kinovna address",
                    "Where the plugin reaches Kinovna (on the same server usually http://127.0.0.1:8096).",
                    SettingKind::Url { allow_empty: false },
                    json!(DEFAULT_KINOVNA_URL),
                    false,
                ),
            ],
            user_settings: Vec::new(),
        }
    }

    async fn started(&self, host: &Host) -> ExtResult<()> {
        let port = host
            .setting(PORT)
            .await?
            .and_then(|v| v.as_u64())
            .and_then(|p| u16::try_from(p).ok())
            .unwrap_or(DEFAULT_PORT);
        let base = host
            .setting_str(KINOVNA_URL)
            .await?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| DEFAULT_KINOVNA_URL.into());
        let name = host
            .setting_str(SERVER_NAME)
            .await?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Kinovna".into());
        let kinovna = Arc::new(Kinovna::new(&base));
        let sessions = Sessions::load(host.clone(), Arc::clone(&kinovna)).await;
        let app = Arc::new(App::new(
            host.clone(),
            kinovna,
            sessions,
            server_id(host).await,
            name,
        ));
        let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
        let listener = tokio::net::TcpListener::bind(addr)
            .await
            .map_err(|e| ExtError::Other(format!("cannot listen on port {port}: {e}")))?;
        host.log("info", &format!("Jellyfin API listening on port {port}"))
            .await;
        let router = server::router(app);
        let host = host.clone();
        tokio::spawn(async move {
            if let Err(e) = axum::serve(
                listener,
                router.into_make_service_with_connect_info::<SocketAddr>(),
            )
            .await
            {
                host.log("error", &format!("Jellyfin API stopped: {e}"))
                    .await;
            }
        });
        Ok(())
    }
}

fn main() {
    kinovna_plugin_sdk::run(JellyfinApi);
}
