//! Limits and polling the waiting tools and the verified actions share.

use std::future::Future;
use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::server::args::arg_i;

/// Longest `wait_for` / `pause`, in ms (10 minutes).
pub(crate) const MAX_WAIT_MS: i64 = 600_000;

/// `wait_for` re-checks when the app changed (`Backend::wait_change`), and
/// after this long without a change in any case: for apps or events that
/// do not report changes, such as an element scrolled into view.
pub(crate) const WAIT_FALLBACK: Duration = Duration::from_millis(250);

/// How often `wait_idle` reads the tree where no change events come.
pub(crate) const IDLE_POLL: Duration = Duration::from_millis(100);

/// Requested wait in ms, clamped to 0..=MAX_WAIT_MS, and a note when it was cut.
pub(crate) fn wait_ms(a: &Json, k: &str, d: i64) -> (u64, String) {
    let asked = arg_i(a, k, d);
    let ms = asked.clamp(0, MAX_WAIT_MS);
    let note = if asked > MAX_WAIT_MS {
        format!(" ({k} {asked} is above the {MAX_WAIT_MS} ms limit; used {MAX_WAIT_MS})")
    } else {
        String::new()
    };
    (ms as u64, note)
}

/// How long set_text waits for the field to show what was written.
pub(crate) const SET_TEXT_VERIFY: Duration = Duration::from_millis(300);

/// How long `act`'s verified actions wait for the state they asked for to
/// show, and the longest pause between reads meanwhile.
pub(crate) const VERIFY_WAIT: Duration = Duration::from_millis(500);

pub(crate) const VERIFY_POLL: Duration = Duration::from_millis(50);

/// Poll `check` every few ms until it is true or `limit` passes.
pub(crate) async fn wait_for<F, Fut>(limit: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: Future<Output = bool>,
{
    let start = Instant::now();
    loop {
        if check().await {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}
