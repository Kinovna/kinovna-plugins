//! Signed-in Jellyfin clients: our own token for the client, the Kinovna tokens behind it
//! (renewed before they expire). Kept in the plugin storage, so a plugin restart does not sign
//! anyone out.

use std::collections::HashMap;
use std::sync::Arc;

use kinovna_extensions::host::KvStore;
use kinovna_plugin_sdk::Host;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use tokio::sync::{Mutex, RwLock};
use uuid::Uuid;

use crate::auth::ClientInfo;
use crate::error::{ApiError, ApiResult};
use crate::kinovna::{Kinovna, Tokens};

const KV_KEY: &str = "sessions";
/// The Kinovna access token is renewed this many seconds before it expires.
const REFRESH_MARGIN: i64 = 120;
/// A session unused this long is dropped (its Kinovna refresh token has expired by then).
const STALE_AFTER: i64 = 180 * 24 * 3600;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    /// Token the Jellyfin client sends.
    pub token: String,
    pub user_id: Uuid,
    pub user_name: String,
    /// Interface language of the user (`cs`, `sk`, `en`).
    pub language: String,
    pub access: String,
    pub refresh: String,
    /// Unix time the access token expires.
    pub expires_at: i64,
    pub client: String,
    pub device: String,
    pub device_id: String,
    pub version: String,
    pub created_at: i64,
}

pub struct Sessions {
    host: Host,
    kinovna: Arc<Kinovna>,
    map: RwLock<HashMap<String, Session>>,
    /// Client address → token of the session last used from it (images are loaded without the
    /// token, only an address with a signed-in app gets them).
    addresses: RwLock<HashMap<String, String>>,
    /// One renewal at a time (the refresh token changes on every use).
    refreshing: Mutex<()>,
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

impl Sessions {
    pub async fn load(host: Host, kinovna: Arc<Kinovna>) -> Self {
        let map = match KvStore::get(&host, KV_KEY).await {
            Ok(Some(value)) => serde_json::from_value::<Vec<Session>>(value)
                .unwrap_or_default()
                .into_iter()
                .map(|s| (s.token.clone(), s))
                .collect(),
            _ => HashMap::new(),
        };
        let sessions = Self {
            host,
            kinovna,
            map: RwLock::new(map),
            addresses: RwLock::new(HashMap::new()),
            refreshing: Mutex::new(()),
        };
        if sessions.prune().await {
            sessions.save().await;
        }
        sessions
    }

    /// Drops sessions unused for `STALE_AFTER` (`expires_at` follows every renewal).
    async fn prune(&self) -> bool {
        let cutoff = now() - STALE_AFTER;
        let mut map = self.map.write().await;
        let before = map.len();
        map.retain(|_, s| s.expires_at.max(s.created_at) > cutoff);
        map.len() != before
    }

    /// Remembers the client address of an authenticated request.
    pub async fn seen_from(&self, ip: &str, token: &str) {
        let known = self
            .addresses
            .read()
            .await
            .get(ip)
            .is_some_and(|t| t == token);
        if !known {
            self.addresses
                .write()
                .await
                .insert(ip.to_owned(), token.to_owned());
        }
    }

    /// Session last used from the address.
    pub async fn last_from(&self, ip: &str) -> Option<Session> {
        let token = self.addresses.read().await.get(ip).cloned()?;
        self.get(&token).await.ok()
    }

    async fn save(&self) {
        let list: Vec<Session> = self.map.read().await.values().cloned().collect();
        let value = serde_json::to_value(list).unwrap_or(Value::Null);
        if let Err(e) = KvStore::set(&self.host, KV_KEY, value).await {
            self.host
                .log("warn", &format!("cannot save sessions: {e}"))
                .await;
        }
    }

    /// Signs in to Kinovna and creates a session (an earlier one of the same device and user
    /// is replaced).
    pub async fn sign_in(
        &self,
        client: &ClientInfo,
        username: &str,
        password: &str,
        client_ip: Option<&str>,
    ) -> ApiResult<Session> {
        let tokens = self
            .kinovna
            .login(
                username,
                password,
                &client.device_name(),
                client.platform(),
                &client.version,
                client_ip,
            )
            .await
            .map_err(|e| {
                if e.status.is_client_error() {
                    ApiError::unauthorized()
                } else {
                    e
                }
            })?;
        // language in effect (the user's own or the server default)
        let language = self
            .kinovna
            .get(&tokens.access_token, "/me", &[])
            .await
            .ok()
            .and_then(|me| me.get("language")?.as_str().map(str::to_owned))
            .or_else(|| tokens.user.language.clone())
            .unwrap_or_else(|| "en".into());
        let session = Session {
            token: hex::encode(rand::random::<[u8; 32]>()),
            user_id: tokens.user.id,
            user_name: tokens.user.display_name.clone(),
            language,
            access: tokens.access_token.clone(),
            refresh: tokens.refresh_token.clone(),
            expires_at: now() + tokens.expires_in,
            client: client.client.clone(),
            device: client.device.clone(),
            device_id: client.device_id.clone(),
            version: client.version.clone(),
            created_at: now(),
        };
        let replaced: Vec<Session> = {
            let mut map = self.map.write().await;
            let old: Vec<String> = map
                .values()
                .filter(|s| {
                    !client.device_id.is_empty()
                        && s.device_id == client.device_id
                        && s.user_id == session.user_id
                })
                .map(|s| s.token.clone())
                .collect();
            let replaced = old.iter().filter_map(|t| map.remove(t)).collect();
            map.insert(session.token.clone(), session.clone());
            replaced
        };
        for old in replaced {
            self.kinovna.logout(&old.access).await;
        }
        self.prune().await;
        self.save().await;
        Ok(session)
    }

    /// Session of the token with a valid Kinovna access token.
    pub async fn get(&self, token: &str) -> ApiResult<Session> {
        let session = self
            .map
            .read()
            .await
            .get(token)
            .cloned()
            .ok_or_else(ApiError::unauthorized)?;
        if session.expires_at - REFRESH_MARGIN > now() {
            return Ok(session);
        }
        let _guard = self.refreshing.lock().await;
        // renewed meanwhile by another request?
        let session = self
            .map
            .read()
            .await
            .get(token)
            .cloned()
            .ok_or_else(ApiError::unauthorized)?;
        if session.expires_at - REFRESH_MARGIN > now() {
            return Ok(session);
        }
        match self.kinovna.refresh(&session.refresh).await {
            Ok(tokens) => Ok(self.renewed(session, tokens).await),
            Err(e) if e.status.is_client_error() => {
                self.map.write().await.remove(token);
                self.save().await;
                Err(ApiError::unauthorized())
            }
            Err(e) => Err(e),
        }
    }

    async fn renewed(&self, mut session: Session, tokens: Tokens) -> Session {
        session.access = tokens.access_token;
        session.refresh = tokens.refresh_token;
        session.expires_at = now() + tokens.expires_in;
        session.user_name = tokens.user.display_name;
        if let Some(lang) = tokens.user.language {
            session.language = lang;
        }
        self.map
            .write()
            .await
            .insert(session.token.clone(), session.clone());
        self.save().await;
        session
    }

    pub async fn sign_out(&self, token: &str) {
        self.addresses.write().await.retain(|_, t| t != token);
        let removed = self.map.write().await.remove(token);
        if let Some(session) = removed {
            self.kinovna.logout(&session.access).await;
            self.save().await;
        }
    }
}
