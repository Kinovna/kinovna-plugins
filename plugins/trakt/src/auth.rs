//! Signing in to Trakt (OAuth device flow): the user gets a code in Kinovna, enters it at
//! trakt.tv/activate and the plugin picks up the tokens. Tokens are in the plugin storage (per user),
//! refreshed before expiry. The list of linked users = who is synchronized.

use kinovna_extensions::host::{AccountLinkStart, AccountState, AccountStatus, KvStore};
use kinovna_extensions::{ExtError, ExtResult};
use reqwest::{Method, StatusCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::Trakt;

const ACCOUNTS: &str = "accounts";
/// The token is refreshed when less than this remains until expiry (seconds).
const REFRESH_BEFORE: i64 = 24 * 3600;
const REDIRECT_URI: &str = "urn:ietf:wg:oauth:2.0:oob";

fn account_key(user_id: Uuid) -> String {
    format!("account.{user_id}")
}

fn pending_key(user_id: Uuid) -> String {
    format!("link.{user_id}")
}

fn now() -> i64 {
    OffsetDateTime::now_utc().unix_timestamp()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub access_token: String,
    pub refresh_token: String,
    /// Unix time of access token expiry.
    pub expires_at: i64,
    pub username: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Pending {
    device_code: String,
    expires_at: i64,
}

#[derive(Deserialize)]
struct DeviceCode {
    device_code: String,
    user_code: String,
    verification_url: String,
    expires_in: u64,
    interval: u64,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    refresh_token: String,
    expires_in: i64,
    #[serde(default)]
    created_at: Option<i64>,
}

impl Tokens {
    fn into_account(self, username: Option<String>) -> Account {
        Account {
            expires_at: self.created_at.unwrap_or_else(now) + self.expires_in,
            access_token: self.access_token,
            refresh_token: self.refresh_token,
            username,
        }
    }
}

impl Trakt {
    async fn kv_get<T: for<'de> Deserialize<'de>>(&self, key: &str) -> ExtResult<Option<T>> {
        Ok(KvStore::get(&self.host, key)
            .await?
            .and_then(|v| serde_json::from_value(v).ok()))
    }

    /// Linked users (synchronized).
    pub async fn users(&self) -> ExtResult<Vec<Uuid>> {
        Ok(self.kv_get(ACCOUNTS).await?.unwrap_or_default())
    }

    async fn set_users(&self, users: &[Uuid]) -> ExtResult<()> {
        KvStore::set(&self.host, ACCOUNTS, json!(users)).await
    }

    pub async fn account(&self, user_id: Uuid) -> ExtResult<Option<Account>> {
        self.kv_get(&account_key(user_id)).await
    }

    async fn save_account(&self, user_id: Uuid, account: &Account) -> ExtResult<()> {
        KvStore::set(
            &self.host,
            &account_key(user_id),
            serde_json::to_value(account).map_err(|e| ExtError::Other(e.to_string()))?,
        )
        .await?;
        let mut users = self.users().await?;
        if !users.contains(&user_id) {
            users.push(user_id);
            self.set_users(&users).await?;
        }
        Ok(())
    }

    async fn forget(&self, user_id: Uuid) -> ExtResult<()> {
        KvStore::delete(&self.host, &account_key(user_id)).await?;
        KvStore::delete(&self.host, &pending_key(user_id)).await?;
        let users: Vec<Uuid> = self
            .users()
            .await?
            .into_iter()
            .filter(|u| *u != user_id)
            .collect();
        self.set_users(&users).await
    }

    /// Valid access token of the user (refreshed before expiry), `None` = not linked.
    pub async fn token(&self, user_id: Uuid) -> ExtResult<Option<String>> {
        let Some(account) = self.account(user_id).await? else {
            return Ok(None);
        };
        if account.expires_at - now() > REFRESH_BEFORE {
            return Ok(Some(account.access_token));
        }
        let body = json!({
            "refresh_token": account.refresh_token,
            "client_id": self.client.client_id().await?,
            "client_secret": self.client.client_secret().await?,
            "redirect_uri": REDIRECT_URI,
            "grant_type": "refresh_token",
        });
        let res = self
            .client
            .raw(None, Method::POST, "/oauth/token", Some(&body))
            .await?;
        if !res.status.is_success() {
            tracing::warn!(%user_id, status = %res.status, "trakt token refresh failed");
            if res.status.is_client_error() {
                // the refresh token is invalid (revoked at Trakt) → the account must be linked again
                self.forget(user_id).await?;
                return Err(ExtError::Unauthorized(
                    "Trakt sign-in expired, connect the account again in My plugins".into(),
                ));
            }
            return Ok(Some(account.access_token));
        }
        let tokens: Tokens = serde_json::from_value(res.body)
            .map_err(|e| ExtError::Unavailable(format!("Trakt: unexpected token response: {e}")))?;
        let account = tokens.into_account(account.username);
        self.save_account(user_id, &account).await?;
        Ok(Some(account.access_token))
    }

    pub async fn status(&self, user_id: Uuid) -> ExtResult<AccountStatus> {
        Ok(match self.account(user_id).await? {
            Some(account) => AccountStatus {
                state: AccountState::Connected,
                account: account.username,
                message: None,
            },
            None => AccountStatus::default(),
        })
    }

    /// New code for the user.
    pub async fn start(&self, user_id: Uuid) -> ExtResult<AccountLinkStart> {
        let body = json!({ "client_id": self.client.client_id().await? });
        let code: DeviceCode = serde_json::from_value(
            self.client
                .send(None, Method::POST, "/oauth/device/code", Some(&body))
                .await?,
        )
        .map_err(|e| ExtError::Unavailable(format!("Trakt: unexpected response: {e}")))?;
        let pending = Pending {
            device_code: code.device_code,
            expires_at: now() + code.expires_in as i64,
        };
        KvStore::set(
            &self.host,
            &pending_key(user_id),
            serde_json::to_value(&pending).map_err(|e| ExtError::Other(e.to_string()))?,
        )
        .await?;
        Ok(AccountLinkStart {
            verification_url: code.verification_url,
            user_code: code.user_code,
            expires_in: code.expires_in,
            interval: code.interval.max(1),
        })
    }

    fn state(state: AccountState, message: &str) -> AccountStatus {
        AccountStatus {
            state,
            account: None,
            message: Some(message.into()),
        }
    }

    /// Asks Trakt whether the user confirmed the code.
    pub async fn poll(&self, user_id: Uuid) -> ExtResult<AccountStatus> {
        let Some(pending) = self.kv_get::<Pending>(&pending_key(user_id)).await? else {
            return self.status(user_id).await;
        };
        if pending.expires_at < now() {
            KvStore::delete(&self.host, &pending_key(user_id)).await?;
            return Ok(Self::state(
                AccountState::Expired,
                "The code expired, start again",
            ));
        }
        let body = json!({
            "code": pending.device_code,
            "client_id": self.client.client_id().await?,
            "client_secret": self.client.client_secret().await?,
        });
        let res = self
            .client
            .raw(None, Method::POST, "/oauth/device/token", Some(&body))
            .await?;
        match res.status {
            s if s.is_success() => {
                let tokens: Tokens = serde_json::from_value(res.body).map_err(|e| {
                    ExtError::Unavailable(format!("Trakt: unexpected token response: {e}"))
                })?;
                let username = self.username(&tokens.access_token).await;
                let account = tokens.into_account(username);
                self.save_account(user_id, &account).await?;
                KvStore::delete(&self.host, &pending_key(user_id)).await?;
                self.status(user_id).await
            }
            // 400 = not confirmed yet, 429 = poll more slowly
            StatusCode::BAD_REQUEST | StatusCode::TOO_MANY_REQUESTS => Ok(Self::state(
                AccountState::Pending,
                "Waiting for the code to be confirmed on Trakt",
            )),
            StatusCode::GONE => {
                self.finish(
                    user_id,
                    AccountState::Expired,
                    "The code expired, start again",
                )
                .await
            }
            StatusCode::IM_A_TEAPOT => {
                self.finish(user_id, AccountState::Denied, "Access was denied on Trakt")
                    .await
            }
            StatusCode::NOT_FOUND | StatusCode::CONFLICT => {
                self.finish(
                    user_id,
                    AccountState::Expired,
                    "The code is no longer valid, start again",
                )
                .await
            }
            s => Err(ExtError::Unavailable(format!("Trakt: {s}"))),
        }
    }

    /// End of waiting for the code, with a result.
    async fn finish(
        &self,
        user_id: Uuid,
        state: AccountState,
        message: &str,
    ) -> ExtResult<AccountStatus> {
        KvStore::delete(&self.host, &pending_key(user_id)).await?;
        Ok(Self::state(state, message))
    }

    async fn username(&self, token: &str) -> Option<String> {
        let settings: Value = self.client.get(Some(token), "/users/settings").await.ok()?;
        let user = settings.get("user")?;
        user.get("username")
            .or_else(|| user.get("name"))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    }

    /// Unlinking: revokes the token at Trakt (if it fails, no matter) and forgets it.
    pub async fn disconnect(&self, user_id: Uuid) -> ExtResult<()> {
        if let Some(account) = self.account(user_id).await?
            && let (Ok(id), Ok(secret)) = (
                self.client.client_id().await,
                self.client.client_secret().await,
            )
        {
            let body =
                json!({ "token": account.access_token, "client_id": id, "client_secret": secret });
            if let Err(err) = self
                .client
                .raw(None, Method::POST, "/oauth/revoke", Some(&body))
                .await
            {
                tracing::debug!(error = %err, "trakt token revoke failed");
            }
        }
        self.forget(user_id).await
    }
}
