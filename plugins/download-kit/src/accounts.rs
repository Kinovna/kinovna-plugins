//! Hosting accounts (Webshare, FastShare, ...) in user settings: each user enters their name and password
//! in My plugins (the core encrypts the password). A download added by another plugin or a background job
//! uses any linked account.

use kinovna_extensions::host::UserSettings;
use kinovna_plugin_sdk::{ExtError, ExtResult, Host};
use uuid::Uuid;

/// User setting keys for the account.
#[derive(Clone, Copy)]
pub struct Keys {
    pub username: &'static str,
    pub password: &'static str,
    /// Service name for error messages ("Webshare").
    pub service: &'static str,
}

/// User credentials.
#[derive(Debug, Clone)]
pub struct Credentials {
    pub user_id: Uuid,
    pub username: String,
    pub password: String,
}

/// Account of user `user_id`, if they linked it.
pub async fn of_user(host: &Host, user_id: Uuid, keys: Keys) -> ExtResult<Option<Credentials>> {
    let username = host.get_str(user_id, keys.username).await?;
    let password = host.get_str(user_id, keys.password).await?;
    Ok(match (username, password) {
        (Some(username), Some(password)) if !username.is_empty() && !password.is_empty() => {
            Some(Credentials {
                user_id,
                username,
                password,
            })
        }
        _ => None,
    })
}

/// Any linked account.
pub async fn any(host: &Host, keys: Keys) -> ExtResult<Credentials> {
    for user in UserSettings::users_with(host, keys.username).await? {
        if let Some(c) = of_user(host, user, keys).await? {
            return Ok(c);
        }
    }
    Err(ExtError::NotConfigured(format!(
        "No Kinovna user has connected a {0} account yet (My plugins → {0})",
        keys.service
    )))
}

/// The user's account if linked, otherwise any linked one.
pub async fn user_or_any(host: &Host, user: Option<Uuid>, keys: Keys) -> ExtResult<Credentials> {
    if let Some(user) = user
        && let Some(c) = of_user(host, user, keys).await?
    {
        return Ok(c);
    }
    any(host, keys).await
}
