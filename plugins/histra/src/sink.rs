//! Playback and watched state from Kinovna to Histra (scrobble). Events arrive from the core one by one
//! in order of occurrence, so start → pause → stop arrive in the right order.

use std::sync::Arc;

use kinovna_extensions::events::{DomainEvent, EventKind, EventPayload, EventSink};
use kinovna_extensions::host::ItemInfo;
use kinovna_extensions::types::ItemKind;
use kinovna_extensions::{ExtResult, async_trait};
use reqwest::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::ids::target;
use crate::{Direction, Histra, ID, SCROBBLE_EPISODES, SCROBBLE_MOVIES, UNWATCHED, WATCHED};
use kinovna_plugin_sdk::kit::percent;

pub struct Scrobbler(pub Arc<Histra>);

const KINDS: &[EventKind] = &[
    EventKind::PlaybackStarted,
    EventKind::PlaybackProgress,
    EventKind::PlaybackStopped,
    EventKind::ItemWatched,
    EventKind::ItemUnwatched,
    EventKind::ListCreated,
    EventKind::ListItemAdded,
    EventKind::ListItemRemoved,
];

/// Playback phase.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Start,
    Progress,
    Pause,
    Stop,
}

impl Phase {
    fn action(self) -> &'static str {
        match self {
            // ongoing progress is sent by `start` with the current progress
            Phase::Start | Phase::Progress => "start",
            Phase::Pause => "pause",
            Phase::Stop => "stop",
        }
    }
}

impl Scrobbler {
    /// Scrobble per the user's settings: title kind and progress reporting interval.
    async fn scrobble(
        &self,
        token: &str,
        user_id: Uuid,
        item_id: Uuid,
        phase: Phase,
        position_ms: u64,
        seeked: bool,
    ) -> ExtResult<()> {
        let histra = &self.0;
        let Some(info) = histra.library()?.item(item_id).await? else {
            return Ok(());
        };
        if !self.scrobbles(user_id, &info).await? {
            return Ok(());
        }
        let progress = percent(position_ms, info.duration_ms);
        let key = (user_id, item_id);
        if phase == Phase::Progress && !seeked {
            let interval = histra.number(user_id, crate::PROGRESS_INTERVAL, 2).await? as f64;
            let last = histra
                .last_progress
                .lock()
                .expect("progress")
                .get(&key)
                .copied();
            if last.is_some_and(|l| (progress - l).abs() < interval) {
                return Ok(());
            }
        }
        let Some(Value::Object(mut body)) = target(&info) else {
            tracing::debug!(%item_id, "histra: item has no external ids, not scrobbled");
            return Ok(());
        };
        body.insert("action".into(), json!(phase.action()));
        body.insert("progress".into(), json!(progress));
        histra
            .client
            .send(
                token,
                Method::POST,
                "/api/v1/scrobble",
                Some(&Value::Object(body)),
            )
            .await?;
        let mut last = histra.last_progress.lock().expect("progress");
        if phase == Phase::Stop {
            last.remove(&key);
        } else {
            last.insert(key, progress);
        }
        Ok(())
    }

    pub(crate) async fn scrobbles(&self, user_id: Uuid, info: &ItemInfo) -> ExtResult<bool> {
        match info.item.kind {
            ItemKind::Movie => self.0.flag(user_id, SCROBBLE_MOVIES, true).await,
            ItemKind::Episode => self.0.flag(user_id, SCROBBLE_EPISODES, true).await,
            _ => Ok(false),
        }
    }

    async fn watched(&self, token: &str, item_id: Uuid, watched: bool) -> ExtResult<()> {
        let Some(info) = self.0.library()?.item(item_id).await? else {
            return Ok(());
        };
        let Some(body) = target(&info) else {
            return Ok(());
        };
        let method = if watched {
            Method::POST
        } else {
            Method::DELETE
        };
        self.0
            .client
            .send(token, method, "/api/v1/watched", Some(&body))
            .await?;
        // for a movie and episode Histra only deletes the history, the resume position stays
        // in "continue watching"; progress 0 removes it from there (a series and season delete it themselves)
        if !watched
            && matches!(info.item.kind, ItemKind::Movie | ItemKind::Episode)
            && let Value::Object(mut body) = body
        {
            body.insert("action".into(), json!(Phase::Pause.action()));
            body.insert("progress".into(), json!(0.0));
            self.0
                .client
                .send(
                    token,
                    Method::POST,
                    "/api/v1/scrobble",
                    Some(&Value::Object(body)),
                )
                .await?;
        }
        Ok(())
    }
}

#[async_trait]
impl EventSink for Scrobbler {
    fn id(&self) -> &str {
        ID
    }

    fn subscribes(&self) -> &[EventKind] {
        KINDS
    }

    async fn on_event(&self, event: &DomainEvent) -> ExtResult<()> {
        let Some(user_id) = event.user_id else {
            return Ok(());
        };
        let Some(token) = self.0.token(user_id).await? else {
            return Ok(());
        };
        let histra = &self.0;
        match &event.payload {
            EventPayload::PlaybackStarted { item_id, .. } => {
                self.scrobble(&token, user_id, *item_id, Phase::Start, 0, false)
                    .await
            }
            EventPayload::PlaybackProgress {
                item_id,
                position_ms,
                paused,
                seeked,
                ..
            } => {
                let phase = if *paused {
                    Phase::Pause
                } else {
                    Phase::Progress
                };
                self.scrobble(&token, user_id, *item_id, phase, *position_ms, *seeked)
                    .await
            }
            EventPayload::PlaybackStopped {
                item_id,
                position_ms,
                ..
            } => {
                self.scrobble(&token, user_id, *item_id, Phase::Stop, *position_ms, false)
                    .await
            }
            // Histra marks finishing during playback itself from `stop`, manual changes are sent
            EventPayload::ItemWatched {
                item_id,
                manual: true,
            } => {
                let direction = histra.direction(user_id, WATCHED, Direction::Both).await?;
                if histra.live(user_id, direction).await? {
                    self.watched(&token, *item_id, true).await?;
                }
                Ok(())
            }
            EventPayload::ItemUnwatched { item_id } => {
                let direction = histra
                    .direction(user_id, UNWATCHED, Direction::ToService)
                    .await?;
                if histra.live(user_id, direction).await? {
                    self.watched(&token, *item_id, false).await?;
                }
                Ok(())
            }
            EventPayload::ListCreated { .. }
            | EventPayload::ListItemAdded { .. }
            | EventPayload::ListItemRemoved { .. } => {
                histra.on_list_event(&token, user_id, &event.payload).await
            }
            _ => Ok(()),
        }
    }
}
