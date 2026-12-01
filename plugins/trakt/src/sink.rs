//! Kinovna events → Trakt: playback scrobble (start, pause, resume, end - from 80 %
//! Trakt marks watched itself), manual watched/unwatched and list changes (per direction
//! and the "send right away" option), adding Trakt IDs on new titles.

use std::collections::HashMap;

use kinovna_extensions::ExtResult;
use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload};
use kinovna_extensions::host::ItemInfo;
use kinovna_extensions::types::ItemKind;
use kinovna_plugin_sdk::kit::{Direction, percent};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ids::{Batch, scrobble_target};
use crate::{SCROBBLE_EPISODES, SCROBBLE_MOVIES, Trakt, UNWATCHED, WATCHED};

pub const KINDS: &[EventKind] = &[
    EventKind::PlaybackStarted,
    EventKind::PlaybackProgress,
    EventKind::PlaybackStopped,
    EventKind::ItemWatched,
    EventKind::ItemUnwatched,
    EventKind::ItemAdded,
    EventKind::ItemUpdated,
    EventKind::ListCreated,
    EventKind::ListItemAdded,
    EventKind::ListItemRemoved,
];

/// Last scrobble state (user, item) - resuming after a pause sends `start` again.
#[derive(Default)]
pub struct Playing(std::sync::Mutex<HashMap<(Uuid, Uuid), &'static str>>);

impl Trakt {
    /// Does the user scrobble this kind of title?
    pub async fn scrobbles(&self, user_id: Uuid, info: &ItemInfo) -> ExtResult<bool> {
        match info.item.kind {
            ItemKind::Movie => self.host.user_flag(user_id, SCROBBLE_MOVIES, true).await,
            ItemKind::Episode => self.host.user_flag(user_id, SCROBBLE_EPISODES, true).await,
            _ => Ok(false),
        }
    }

    /// `scrobble/start|pause|stop` with progress.
    pub async fn scrobble_action(
        &self,
        token: &str,
        info: &ItemInfo,
        action: &str,
        progress: f64,
    ) -> ExtResult<()> {
        let Some(mut body) = scrobble_target(info) else {
            tracing::debug!(item = %info.item.id, "trakt: item has no ids, not scrobbled");
            return Ok(());
        };
        body.insert("progress".into(), json!(progress));
        let res = self
            .client
            .raw(
                Some(token),
                reqwest::Method::POST,
                &format!("/scrobble/{action}"),
                Some(&Value::Object(body)),
            )
            .await?;
        // 409 = the same scrobble a moment ago (Trakt does not count it twice)
        if !res.status.is_success() && res.status != reqwest::StatusCode::CONFLICT {
            tracing::warn!(status = %res.status, action, "trakt scrobble rejected");
        }
        Ok(())
    }

    async fn scrobble(
        &self,
        token: &str,
        user_id: Uuid,
        item_id: Uuid,
        action: &'static str,
        position_ms: u64,
        seeked: bool,
    ) -> ExtResult<()> {
        let Some(info) = self.library().item(item_id).await? else {
            return Ok(());
        };
        if !self.scrobbles(user_id, &info).await? {
            return Ok(());
        }
        let key = (user_id, item_id);
        {
            let mut playing = self.playing.0.lock().expect("playing");
            let last = playing.get(&key).copied();
            // progress without a pause is sent only by a resume after a pause or a seek
            if action == "start" && last == Some("start") && !seeked {
                return Ok(());
            }
            if action == "stop" {
                playing.remove(&key);
            } else {
                playing.insert(key, action);
            }
        }
        let progress = percent(position_ms, info.duration_ms);
        self.scrobble_action(token, &info, action, progress).await
    }

    /// Watched/unwatched of one title on Trakt.
    async fn history(&self, token: &str, item_id: Uuid, watched: bool) -> ExtResult<()> {
        let Some(info) = self.library().item(item_id).await? else {
            return Ok(());
        };
        let mut batch = Batch::default();
        if !batch.add(&info, None) {
            return Ok(());
        }
        let path = if watched {
            "/sync/history"
        } else {
            "/sync/history/remove"
        };
        for body in batch.bodies(100) {
            self.client.post(token, path, &body).await?;
        }
        Ok(())
    }

    pub async fn on_event(&self, event: &DomainEvent) -> ExtResult<()> {
        match &event.payload {
            EventPayload::ItemAdded { item_id } | EventPayload::ItemUpdated { item_id } => {
                return self.match_new(*item_id).await;
            }
            _ => {}
        }
        let Some(user_id) = event.user_id else {
            return Ok(());
        };
        let Some(token) = self.token(user_id).await? else {
            return Ok(());
        };
        match &event.payload {
            EventPayload::PlaybackStarted { item_id, .. } => {
                self.scrobble(&token, user_id, *item_id, "start", 0, false)
                    .await
            }
            EventPayload::PlaybackProgress {
                item_id,
                position_ms,
                paused,
                seeked,
                ..
            } => {
                let action = if *paused { "pause" } else { "start" };
                self.scrobble(&token, user_id, *item_id, action, *position_ms, *seeked)
                    .await
            }
            EventPayload::PlaybackStopped {
                item_id,
                position_ms,
                ..
            } => {
                self.scrobble(&token, user_id, *item_id, "stop", *position_ms, false)
                    .await
            }
            // Trakt marks finishing during playback itself from `stop`, manual changes are sent
            EventPayload::ItemWatched {
                item_id,
                manual: true,
            } => {
                let direction = self
                    .host
                    .user_direction(user_id, WATCHED, Direction::Both)
                    .await?;
                if self.live(user_id, direction).await? {
                    self.history(&token, *item_id, true).await?;
                }
                Ok(())
            }
            EventPayload::ItemUnwatched { item_id } => {
                let direction = self
                    .host
                    .user_direction(user_id, UNWATCHED, Direction::ToService)
                    .await?;
                if self.live(user_id, direction).await? {
                    self.history(&token, *item_id, false).await?;
                }
                Ok(())
            }
            EventPayload::ListCreated { .. }
            | EventPayload::ListItemAdded { .. }
            | EventPayload::ListItemRemoved { .. } => {
                self.on_list_event(&token, user_id, &event.payload).await
            }
            _ => Ok(()),
        }
    }
}
