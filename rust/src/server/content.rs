//! Waiting for a web page's content after an input that may change it: a press,
//! a left click or Enter.

use std::time::{Duration, Instant};

use crate::backend::{Backend, Cache};
use crate::server::Server;
use crate::server::reads::{TREE_TEXT_LIMIT, search_fetch};
use crate::server::waits::IDLE_POLL;
use crate::{render, trace};

/// How often the effect line reads an app's content again while it waits
/// for a change, where the backend gets no change events.
const CONTENT_POLL: Duration = Duration::from_millis(50);

/// Default (unless `settle_ms` says otherwise) and longest wait for a web
/// page to change after an input that likely changes it in place
/// (`Server::content_wait`); once it changed, the wait ends when its events
/// went quiet and no page of the app is loading.
pub(crate) const CONTENT_MS: i64 = 1500;

/// Quiet that ends a content wait.
const CONTENT_QUIET: Duration = Duration::from_millis(150);

/// A first change this soon after the input may be a placeholder or a
/// spinner put up before a network round trip: the wait then needs
/// CONTENT_QUIET_EARLY of quiet, as when the app was already changing
/// before the input.
const CONTENT_EARLY: Duration = Duration::from_millis(100);

/// 600 ms: a page that answers a press after a short delay (a script's
/// timer, a fast fetch, 400 ms in a test page) was read stale with 350.
const CONTENT_QUIET_EARLY: Duration = Duration::from_millis(600);

/// Longest wait past the first change (or past the end of loading) while
/// no page of the app loads: events of other tabs or a live page (a clock,
/// a video) never go quiet.
const CONTENT_BURST: Duration = Duration::from_millis(500);

/// Toolkits (`toolkit_of`) of apps that show web pages, whose content
/// changes in place after a press, a click or Enter, often only after a
/// network round trip.
pub(crate) const WEB_TOOLKITS: [&str; 2] = ["gecko", "chromium"];

/// Keys (`chord_keys`, joined) that submit a form or move to another page.
pub(crate) const CONTENT_KEYS: [&str; 5] = ["enter", "kpenter", "alt+left", "alt+right", "f5"];

/// Roles a press or click on rarely changes a page's content: text fields
/// (a click there is for typing; editable elements of other roles are
/// skipped by their state), lists and menus that open (listed with
/// `opened:` instead), controls that only toggle (their state change is no
/// change event: the wait would always run out), sliders, and whole
/// documents and windows.
const NO_CONTENT_ROLES: [&str; 22] = [
    "entry",
    "text",
    "password text",
    "editbar",
    "terminal",
    "document text",
    "spin button",
    "combo box",
    "push button menu",
    "menu",
    "check box",
    "radio button",
    "toggle button",
    "switch",
    "check menu item",
    "radio menu item",
    "slider",
    "scroll bar",
    "document web",
    "document frame",
    "frame",
    "window",
];

/// Roles of a focused element where Enter types (a new line, a command),
/// besides multi-line text fields: no content wait.
const NO_CONTENT_KEY_ROLES: [&str; 2] = ["terminal", "document text"];

/// Taken just before an input that may change a web page in place
/// (`Server::pre_content`).
#[derive(Clone, Copy)]
pub(crate) struct PreContent {
    /// Change mark before the input.
    pub(crate) mark: u64,
    /// The element's app sent change events since the call started.
    pub(crate) busy: bool,
}

/// An input whose page change `Server::content_wait` waits for.
#[derive(Clone)]
pub(crate) struct ContentNote<Id> {
    pub(crate) pre: PreContent,
    /// The element the input went to.
    pub(crate) id: Id,
    /// When the input was sent.
    pub(crate) at: Instant,
}

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ content wait

    /// Just before an input that may change a web page in place: the
    /// change mark, and whether the app of `id` was already changing since
    /// the call started (`content_base`).
    pub(crate) fn pre_content(&self, id: Option<&B::Id>) -> PreContent {
        let mark = self.b.change_mark();
        let base = *self.content_base.lock().unwrap_or_else(|e| e.into_inner());
        let busy = match (id, base) {
            (Some(id), Some(base)) if base < mark => {
                self.b.changed_since(std::slice::from_ref(id), base) == Some(true)
            }
            _ => false,
        };
        PreContent { mark, busy }
    }

    /// After an input to `id` (of `role`) that likely changes a web page in
    /// place (a press, a plain left click, or with `key` Enter to the
    /// focused element): when its app shows web pages and change events
    /// are heard, note it for `call_inner`'s content wait. Not after a
    /// click or press on an editable element (for typing), nor after Enter
    /// in a multi-line one or a terminal (it types a line). Cheap: the
    /// toolkit is read once per app, the states once.
    pub(crate) async fn note_content(&self, pre: PreContent, id: &B::Id, role: &str, key: bool) {
        let at = Instant::now();
        let skip = match key {
            true => NO_CONTENT_KEY_ROLES.contains(&role),
            false => NO_CONTENT_ROLES.contains(&role),
        };
        if !self.b.changes_live() || skip {
            return;
        }
        let toolkit = self.b.toolkit_of(id).await;
        if !WEB_TOOLKITS.contains(&toolkit.as_str()) {
            return;
        }
        let typing = match self.b.edit_states(id).await {
            Some((_, true)) => true,
            Some((editable, false)) => editable && !key,
            None => false,
        };
        if !typing {
            *self.content.lock().unwrap_or_else(|e| e.into_inner()) = Some(ContentNote {
                pre,
                id: id.clone(),
                at,
            });
        }
    }

    /// Wait up to `limit` after the input `c` (`note_content`) for the app
    /// of its element to report a change; once it did, until its events
    /// were quiet for CONTENT_QUIET (CONTENT_QUIET_EARLY when the change
    /// came at once, or the app was already changing) and no page of it is
    /// loading. While none loads, at most CONTENT_BURST past the first
    /// change: other tabs and live pages keep sending events. Reads made
    /// after this see the new content. The reply's note.
    pub(crate) async fn content_wait(&self, c: &ContentNote<B::Id>, limit: Duration) -> String {
        let near = std::slice::from_ref(&c.id);
        let left = || limit.saturating_sub(c.at.elapsed());
        let ms = || c.at.elapsed().as_millis();
        if !c.pre.busy && !self.b.wait_change(near, c.pre.mark, left()).await {
            trace::note(&format!("content: no change in {} ms", ms()));
            return format!("; no page change seen in {} ms", ms());
        }
        let quiet = match c.pre.busy || c.at.elapsed() < CONTENT_EARLY {
            true => CONTENT_QUIET_EARLY,
            false => CONTENT_QUIET,
        };
        // The first change's delay (the busy app's: none) and the quiet it
        // chose: what a per-app quiet window would be tuned from.
        trace::note(&format!(
            "content: change seen after {} ms (busy={}), quiet {} ms",
            ms(),
            c.pre.busy,
            quiet.as_millis()
        ));
        let mut cap = Instant::now() + CONTENT_BURST;
        let mut windows: Option<Vec<B::Id>> = None;
        let mut loading = false;
        loop {
            let wait = quiet.min(left());
            if wait.is_zero() {
                break;
            }
            let m = self.b.change_mark();
            let changed = self.b.wait_change(near, m, wait).await;
            if changed && Instant::now() < cap {
                continue;
            }
            // Quiet (or changing past the cap): unless a page waits for
            // the network.
            if windows.is_none() {
                windows = Some(match self.b.app_name(&c.id).await {
                    Some(app) => self
                        .b
                        .app_windows(&app.to_lowercase())
                        .await
                        .unwrap_or_default(),
                    None => Vec::new(),
                });
            }
            loading = self.b.loading(windows.as_deref().unwrap_or_default()).await;
            if loading {
                // Once it loaded, its page renders: another burst's time.
                tokio::time::sleep(IDLE_POLL.min(left())).await;
                cap = Instant::now() + CONTENT_BURST;
                continue;
            }
            // A quiet cut short by the limit is no quiet.
            if changed || wait < quiet {
                break;
            }
            return match c.pre.busy {
                true => format!("; app was already changing; quiet after {} ms", ms()),
                false => format!("; page changed (settled after {} ms)", ms()),
            };
        }
        let still = if loading { "loading" } else { "changing" };
        match c.pre.busy {
            true => format!(
                "; app was already changing; still {still} after {} ms",
                ms()
            ),
            false => format!("; page changed, still {still} after {} ms", ms()),
        }
    }

    /// `content_hash` of `windows` read until it differs from `was` or
    /// `limit` passed (read at least once): the last hash read.
    pub(crate) async fn content_settle(&self, windows: &[B::Id], was: u64, limit: Duration) -> u64 {
        let start = Instant::now();
        loop {
            let now = self.content_hash(windows).await;
            let left = limit.saturating_sub(start.elapsed());
            if now != was || left.is_zero() {
                return now;
            }
            tokio::time::sleep(left.min(CONTENT_POLL)).await;
        }
    }

    /// A hash of what the visible part of `windows` shows.
    pub(crate) async fn content_hash(&self, windows: &[B::Id]) -> u64 {
        let mut cache = Cache::new();
        self.b
            .prefetch_with(
                &mut cache,
                windows.to_vec(),
                &search_fetch(TREE_TEXT_LIMIT, render::FIND_MAX_SEEN),
            )
            .await;
        render::fingerprint(&cache, windows)
    }
}
