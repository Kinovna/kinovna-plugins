//! Jellyfin IDs: GUIDs without hyphens (`N` format); the Kinovna UUID stays the same, only
//! written differently. Library views have fixed IDs.

use uuid::Uuid;

/// "Movies" view (collection folder).
pub const MOVIES_VIEW: Uuid = Uuid::from_u128(0x4b49_4e4f_564e_4100_8000_0000_0000_0001);
/// "Series" view.
pub const SERIES_VIEW: Uuid = Uuid::from_u128(0x4b49_4e4f_564e_4100_8000_0000_0000_0002);

pub fn jf(id: Uuid) -> String {
    id.simple().to_string()
}

/// Accepts both `N` (no hyphens) and hyphenated GUIDs.
pub fn parse(s: &str) -> Option<Uuid> {
    Uuid::parse_str(s.trim()).ok()
}

/// Kinovna kind of a library view.
pub fn view_kind(id: Uuid) -> Option<&'static str> {
    match id {
        MOVIES_VIEW => Some("movie"),
        SERIES_VIEW => Some("series"),
        _ => None,
    }
}

/// Jellyfin ticks (100 ns) from milliseconds.
pub fn ticks(ms: i64) -> i64 {
    ms.saturating_mul(10_000)
}

pub fn ms(ticks: i64) -> i64 {
    ticks / 10_000
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let id = Uuid::now_v7();
        assert_eq!(parse(&jf(id)), Some(id));
        assert_eq!(parse(&id.to_string()), Some(id));
        assert_eq!(jf(id).len(), 32);
        assert_eq!(view_kind(MOVIES_VIEW), Some("movie"));
        assert_eq!(ms(ticks(1234)), 1234);
    }
}
