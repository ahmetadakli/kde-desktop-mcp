//! `wait_idle`: until the app stops changing.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, R};
use crate::render;
use crate::server::Server;
use crate::server::args::{arg_i, req_s};
use crate::server::reads::{TREE_TEXT_LIMIT, search_fetch};
use crate::server::waits::{IDLE_POLL, MAX_WAIT_MS, wait_ms};

/// Least time `wait_idle` counts change events before it looks at the
/// page's content instead (with twice `quiet_ms`, whichever is longer).
const IDLE_NOISE: Duration = Duration::from_secs(2);

impl<B: Backend> Server<B> {
    /// Wait until `app` stopped changing for `quiet_ms`: no accessibility
    /// change events from it (children added or removed, names, text), or,
    /// where the backend hears none, the same fingerprint of its visible
    /// tree. A page that never stops sending events (a clock, a video, a
    /// live region) counts as settled once nothing loads and its own
    /// content holds still (`steady_idle`).
    pub(crate) async fn wait_idle(&self, a: &Json) -> R<String> {
        let app = req_s(a, "app")?;
        let quiet = Duration::from_millis(arg_i(a, "quiet_ms", 300).clamp(10, MAX_WAIT_MS) as u64);
        let (limit_ms, note) = wait_ms(a, "timeout_ms", 10_000);
        let limit = Duration::from_millis(limit_ms);
        self.b.enable().await;
        let windows = self.app_windows(&app).await?;
        let start = Instant::now();
        // After this much noise, the content decides instead of the events.
        let noisy = (quiet * 2).max(IDLE_NOISE);
        let mut since = Instant::now();
        let mut print = None;
        let mut loading = false;
        let mut load_checked: Option<Instant> = None;
        loop {
            if since.elapsed() >= quiet {
                loading = self.b.loading(&windows).await;
                load_checked = Some(Instant::now());
                if loading {
                    // Quiet only because the page waits for the network.
                    since = Instant::now();
                }
            }
            if since.elapsed() >= quiet {
                let ms = start.elapsed().as_millis();
                // Which page it settled on, so no find is needed to check.
                let title = self.app_title(&app).await;
                return Ok(format!(
                    "idle after {ms} ms (no change for {} ms){title}{note}",
                    quiet.as_millis()
                ));
            }
            if start.elapsed() >= limit {
                let ms = start.elapsed().as_millis();
                let why = if loading {
                    "a page is still loading".to_string()
                } else {
                    format!("never quiet for {} ms", quiet.as_millis())
                };
                return Err(format!(
                    "'{app}' still changing after {ms} ms ({why}){note}"
                ));
            }
            if start.elapsed() >= noisy && load_checked.is_none_or(|t| t.elapsed() >= IDLE_POLL) {
                loading = self.b.loading(&windows).await;
                load_checked = Some(Instant::now());
                if !loading {
                    let content = self.steady_idle(&app, &windows, quiet, start, limit, &note);
                    let events = self.events_quiet(&windows, quiet, since);
                    // Whichever comes first: the content holding still, or
                    // the events stopping after all.
                    return tokio::select! {
                        r = content => r,
                        () = events => {
                            let ms = start.elapsed().as_millis();
                            let title = self.app_title(&app).await;
                            Ok(format!(
                                "idle after {ms} ms (no change for {} ms){title}{note}",
                                quiet.as_millis()
                            ))
                        }
                    };
                }
            }
            let left = limit
                .saturating_sub(start.elapsed())
                .min(quiet.saturating_sub(since.elapsed()));
            if self.b.changes_live() {
                let mark = self.b.change_mark();
                if self.b.wait_change(&windows, mark, left).await {
                    since = Instant::now();
                }
            } else {
                let now = self.content_hash(&windows).await;
                if print.replace(now) != Some(now) {
                    since = Instant::now();
                }
                tokio::time::sleep(left.min(IDLE_POLL)).await;
            }
        }
    }

    /// Once `windows` sent no change event for `quiet` (the last one at
    /// `since`) and nothing loads; never where change events are not heard.
    async fn events_quiet(&self, windows: &[B::Id], quiet: Duration, since: Instant) {
        if !self.b.changes_live() {
            return std::future::pending().await;
        }
        let (mut since, mut mark) = (since, self.b.change_mark());
        loop {
            let left = quiet.saturating_sub(since.elapsed());
            if self.b.wait_change(windows, mark, left).await || self.b.loading(windows).await {
                (since, mark) = (Instant::now(), self.b.change_mark());
                continue;
            }
            if since.elapsed() >= quiet {
                return;
            }
        }
    }

    /// The rest of a `wait_idle` whose app kept changing with nothing
    /// loading: settled once the content of its active page (else its
    /// windows), without the browser around it, live regions, media,
    /// progress and clocks (`render::steady_fingerprint`), reads the same
    /// for `quiet` and nothing loads.
    async fn steady_idle(
        &self,
        app: &str,
        windows: &[B::Id],
        quiet: Duration,
        start: Instant,
        limit: Duration,
        note: &str,
    ) -> R<String> {
        let (mut roots, mut page) = self.steady_roots(app, windows).await;
        let mut print = None;
        let mut since = Instant::now();
        let mut loading;
        loop {
            let (read, busy) = tokio::join!(self.steady_hash(&roots), self.b.loading(windows));
            loading = busy;
            match read {
                // The page went (another tab, a new document): find it again.
                None => {
                    (roots, page) = self.steady_roots(app, windows).await;
                    print = None;
                    since = Instant::now();
                }
                Some(now) => {
                    if loading || print.replace(now) != Some(now) {
                        since = Instant::now();
                    }
                }
            }
            let ms = start.elapsed().as_millis();
            if print.is_some() && since.elapsed() >= quiet {
                let title = self.app_title(app).await;
                let what = if page { "the page's" } else { "its" };
                return Ok(format!(
                    "idle after {ms} ms (change events never stopped; {what} content, \
                     live regions, media and clocks aside, held still for {} ms){title}{note}",
                    quiet.as_millis()
                ));
            }
            if start.elapsed() >= limit {
                let why = if loading {
                    "a page is still loading".to_string()
                } else {
                    format!("its content never held still for {} ms", quiet.as_millis())
                };
                return Err(format!(
                    "'{app}' still changing after {ms} ms ({why}){note}"
                ));
            }
            let left = limit
                .saturating_sub(start.elapsed())
                .min(quiet.saturating_sub(since.elapsed()));
            tokio::time::sleep(left.min(IDLE_POLL)).await;
        }
    }

    /// What `steady_idle` reads: the active window's document (true),
    /// else the app's windows.
    async fn steady_roots(&self, app: &str, windows: &[B::Id]) -> (Vec<B::Id>, bool) {
        let mut cache = Cache::new();
        match self
            .active_document(app, windows.to_vec(), &mut cache)
            .await
        {
            Ok(doc) => (vec![doc], true),
            Err(_) => (windows.to_vec(), false),
        }
    }

    /// `render::steady_fingerprint` of `roots` read afresh; None when none
    /// of them shows any more.
    async fn steady_hash(&self, roots: &[B::Id]) -> Option<u64> {
        let mut cache = Cache::new();
        let mut read = roots.to_vec();
        let hash = loop {
            // A read that adds nothing (elements gone meanwhile) ends it.
            let had = cache.len();
            self.b
                .prefetch_with(
                    &mut cache,
                    read,
                    &search_fetch(TREE_TEXT_LIMIT, render::FIND_MAX_SEEN),
                )
                .await;
            match render::steady_fingerprint(&cache, roots) {
                Ok(h) => break h,
                // Read as far as a page's content is read for a search.
                Err((h, _)) if cache.len() >= render::FIND_MAX_SEEN || cache.len() == had => {
                    break h;
                }
                Err((_, missing)) => read = missing,
            }
        };
        roots
            .iter()
            .any(|r| cache.get(r).is_some_and(|i| i.showing))
            .then_some(hash)
    }
}
