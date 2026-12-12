//! Sign-in throttling per client address: Kinovna sees every sign-in from the plugin, so password
//! guessing through the Jellyfin port is limited here.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use tokio::sync::Mutex;

/// Failed sign-ins an address may make within `WINDOW`.
const MAX_FAILURES: u32 = 8;
const WINDOW: Duration = Duration::from_secs(15 * 60);

#[derive(Default)]
pub struct SignInThrottle {
    /// Address → failures and the time of the first one in the window.
    failures: Mutex<HashMap<String, (u32, Instant)>>,
}

impl SignInThrottle {
    /// Seconds to wait when the address has used up its attempts.
    pub async fn blocked(&self, ip: &str) -> Option<u64> {
        let mut map = self.failures.lock().await;
        map.retain(|_, (_, since)| since.elapsed() < WINDOW);
        map.get(ip)
            .filter(|(count, _)| *count >= MAX_FAILURES)
            .map(|(_, since)| WINDOW.saturating_sub(since.elapsed()).as_secs().max(1))
    }

    pub async fn failed(&self, ip: &str) {
        let mut map = self.failures.lock().await;
        let entry = map.entry(ip.to_owned()).or_insert((0, Instant::now()));
        if entry.1.elapsed() >= WINDOW {
            *entry = (0, Instant::now());
        }
        entry.0 += 1;
    }

    pub async fn succeeded(&self, ip: &str) {
        self.failures.lock().await.remove(ip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn blocks_after_too_many_failures() {
        let t = SignInThrottle::default();
        for _ in 0..MAX_FAILURES - 1 {
            t.failed("1.2.3.4").await;
        }
        assert!(t.blocked("1.2.3.4").await.is_none());
        t.failed("1.2.3.4").await;
        assert!(t.blocked("1.2.3.4").await.is_some());
        assert!(t.blocked("5.6.7.8").await.is_none());
        t.succeeded("1.2.3.4").await;
        assert!(t.blocked("1.2.3.4").await.is_none());
    }
}
