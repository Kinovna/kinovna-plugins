//! The user's last playback (stream) of an item based on playback events: the report then gets
//! attached which version (file) the user played, where they stopped and when.
//!
//! Kept in memory only (events arrive often, storage would be rewritten needlessly); after a
//! plugin restart it starts over. Older playback is not attached to a report and is
//! cleaned from memory.

use std::collections::HashMap;

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

/// How old a playback can be and still be attached to a report.
pub const RECENT: Duration = Duration::hours(12);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Played {
    pub file_id: Uuid,
    /// Last known position (`None` = just started).
    pub position_ms: Option<u64>,
    pub at: OffsetDateTime,
}

#[derive(Debug, Default)]
pub struct Streams {
    last: HashMap<(Uuid, Uuid), Played>,
}

impl Streams {
    /// Playback event; `position_ms = None` (start) discards the position of another file.
    pub fn record(
        &mut self,
        user_id: Uuid,
        item_id: Uuid,
        file_id: Uuid,
        position_ms: Option<u64>,
        at: OffsetDateTime,
    ) {
        let entry = self.last.entry((user_id, item_id)).or_insert(Played {
            file_id,
            position_ms: None,
            at,
        });
        if entry.file_id != file_id {
            entry.position_ms = None;
        }
        entry.file_id = file_id;
        entry.position_ms = position_ms.or(entry.position_ms);
        entry.at = at;
        // cleanup of old ones so memory does not grow
        self.last.retain(|_, p| at - p.at <= RECENT);
    }

    /// Recent playback of the item by the user.
    pub fn recent(&self, user_id: Uuid, item_id: Uuid, now: OffsetDateTime) -> Option<Played> {
        self.last
            .get(&(user_id, item_id))
            .filter(|p| now - p.at <= RECENT)
            .copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn u(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn at(minutes: i64) -> OffsetDateTime {
        OffsetDateTime::UNIX_EPOCH + Duration::minutes(minutes)
    }

    #[test]
    fn keeps_last_file_and_position() {
        let mut s = Streams::default();
        s.record(u(1), u(10), u(100), None, at(0));
        s.record(u(1), u(10), u(100), Some(60_000), at(1));
        // a pause without a new position deletes nothing
        s.record(u(1), u(10), u(100), None, at(2));
        assert_eq!(
            s.recent(u(1), u(10), at(3)),
            Some(Played {
                file_id: u(100),
                position_ms: Some(60_000),
                at: at(2)
            })
        );
        // another version: the previous position no longer applies
        s.record(u(1), u(10), u(101), None, at(4));
        assert_eq!(s.recent(u(1), u(10), at(5)).unwrap().position_ms, None);
        assert_eq!(s.recent(u(2), u(10), at(5)), None, "other user");
    }

    #[test]
    fn old_playback_is_ignored_and_dropped() {
        let mut s = Streams::default();
        s.record(u(1), u(10), u(100), Some(1), at(0));
        let late = at(0) + RECENT + Duration::minutes(1);
        assert_eq!(s.recent(u(1), u(10), late), None);
        s.record(u(2), u(11), u(200), None, late);
        assert_eq!(s.last.len(), 1);
    }
}
