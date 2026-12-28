//! `wait_for`: an element, a state or a window.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Info, R};
use crate::render;
use crate::server::Server;
use crate::server::args::{arg_b, arg_s, req_s};
use crate::server::call::note_step_element;
use crate::server::reads::{PREFETCH_MORE, search_fetch};
use crate::server::waits::{WAIT_FALLBACK, wait_ms};
use crate::server::window_geo::describe_window;

/// Most elements a `wait_for` timeout offers as the closest.
const WAIT_CLOSEST: usize = 3;

/// Whether a `wait_for` query names nothing an app would show, but is
/// written to time out: a sleep ("zz-never", "nonexistent", "dummy").
pub(crate) fn looks_like_sleep(query: &str) -> bool {
    const SLEEPY: [&str; 12] = [
        "never",
        "nonexist",
        "non-exist",
        "not exist",
        "notexist",
        "nothing",
        "dummy",
        "sleep",
        "zzz",
        "zz-",
        "asdf",
        "xyzzy",
    ];
    let q = query.to_lowercase();
    q.trim().is_empty() || SLEEPY.iter().any(|w| q.contains(w))
}

/// Least time between the end of one `wait_for` check and the next, so an
/// app that changes all the time costs no more than polling did.
const WAIT_MIN_GAP: Duration = Duration::from_millis(50);

/// What `wait_for` `state` asks of the element.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum WaitState {
    Enabled,
    Focused,
    Checked,
    Selected,
}

impl WaitState {
    pub(crate) fn parse(s: &str) -> R<Self> {
        Ok(match s.trim().to_lowercase().as_str() {
            "enabled" => WaitState::Enabled,
            "focused" => WaitState::Focused,
            "checked" => WaitState::Checked,
            "selected" => WaitState::Selected,
            other => {
                return Err(format!(
                    "unknown state '{other}'; use enabled, focused, checked or selected"
                ));
            }
        })
    }

    pub(crate) fn name(self) -> &'static str {
        match self {
            WaitState::Enabled => "enabled",
            WaitState::Focused => "focused",
            WaitState::Checked => "checked",
            WaitState::Selected => "selected",
        }
    }

    /// Whether an element with `states` (as `Info::states`) has it.
    pub(crate) fn holds(self, states: &[&str]) -> bool {
        match self {
            WaitState::Enabled => !states.contains(&"disabled"),
            s => states.contains(&s.name()),
        }
    }
}

impl<B: Backend> Server<B> {
    pub(crate) async fn wait_for(&self, a: &Json) -> R<String> {
        if let Some(window) = a.get("window").and_then(Json::as_str) {
            if a.get("query").is_some() {
                return Err(
                    "pass `query` (an element) or `window` (a window title), not both".into(),
                );
            }
            return self.wait_window(a, window).await;
        }
        let app = req_s(a, "app")?;
        let query = req_s(a, "query")?;
        let role = arg_s(a, "role", "");
        let gone = arg_b(a, "gone", false);
        let state = arg_s(a, "state", "");
        let state = (!state.is_empty())
            .then(|| WaitState::parse(&state))
            .transpose()?;
        let (limit_ms, note) = wait_ms(a, "timeout_ms", 5000);
        let limit = Duration::from_millis(limit_ms);
        if !self.is_allowed(&app) {
            return Err(self.not_allowed(&app));
        }
        self.b.enable().await;
        let start = Instant::now();
        loop {
            // Changes from here on end the wait after this check.
            let mark = self.b.change_mark();
            // An app that is not running (yet) counts as "no match".
            let windows = self.app_windows(&app).await.unwrap_or_default();
            // Titles hold a page's name before the page is there.
            let found = if windows.is_empty() {
                None
            } else {
                self.locate_in(windows.clone(), &query, &role, false).await
            };
            let ms = start.elapsed().as_millis();
            // With `state`, a match without it counts as no match.
            let has = |info: &Info<B::Id>| state.is_none_or(|s| s.holds(&info.states));
            match found {
                Some((id, mut cache, by_synonym)) if gone != has(&cache[&id]) => {
                    self.b
                        .fill_actions(&mut cache, std::slice::from_ref(&id))
                        .await;
                    let rid = self.add_ref(&id, &cache[&id], &app.to_lowercase()).await;
                    let mut line = render::describe(&cache[&id], rid);
                    let synonym = render::synonym_note(&role, by_synonym, &[&cache[&id].role]);
                    if !synonym.is_empty() {
                        line.push_str(&format!(" ({synonym})"));
                    }
                    if gone {
                        let s = state.map_or("", WaitState::name);
                        return Ok(format!("no longer {s} after {ms} ms{note}: {line}"));
                    }
                    note_step_element(rid, true);
                    return Ok(format!("found after {ms} ms{note}: {line}"));
                }
                None if gone => return Ok(format!("gone after {ms} ms{note}")),
                _ => {}
            }
            if start.elapsed() >= limit {
                let what = match (state, gone) {
                    (None, false) => "to appear".to_string(),
                    (None, true) => "to disappear".to_string(),
                    (Some(s), false) => format!("to be {}", s.name()),
                    (Some(s), true) => format!("to stop being {}", s.name()),
                };
                let hint = match (state, gone) {
                    (None, false) => self.wait_miss_hint(&windows, &app, &query).await,
                    _ => String::new(),
                };
                let title = self.app_title(&app).await;
                return Err(format!(
                    "timed out after {ms} ms waiting for '{query}' in '{app}' {what}{note}\
                     {title}{hint}"
                ));
            }
            let checked = Instant::now();
            let left = limit.saturating_sub(start.elapsed());
            self.b
                .wait_change(&windows, mark, left.min(WAIT_FALLBACK))
                .await;
            // Never more often than the old poll, however busy the app.
            tokio::time::sleep(WAIT_MIN_GAP.saturating_sub(checked.elapsed()).min(left)).await;
        }
    }

    /// "; window 'title'": the title of `app`'s active window, else of its
    /// first; "" when it has none.
    pub(crate) async fn app_title(&self, app: &str) -> String {
        let key = app.to_lowercase();
        self.b
            .list_apps()
            .await
            .into_iter()
            .filter(|a| a.name.to_lowercase() == key)
            .flat_map(|a| a.windows)
            .min_by_key(|w| !w.active)
            .map(|w| format!("; window {}", render::py_repr(&w.title)))
            .unwrap_or_default()
    }

    /// What a `wait_for` that timed out waiting for `query` to appear in
    /// `windows` adds: up to WAIT_CLOSEST visible elements with the closest
    /// names, with ids (a misspelt or reworded query); with none, and a
    /// query that names nothing an app would show ("zz-never"), that a
    /// fixed wait is `pause`.
    async fn wait_miss_hint(&self, windows: &[B::Id], app: &str, query: &str) -> String {
        if windows.is_empty() {
            return String::new();
        }
        // Read as a search does, every part it needs.
        let (_, mut cache, _) = self
            .read_app(
                None,
                windows,
                Cache::new(),
                search_fetch(render::FIND_TEXT_LIMIT, render::FIND_MAX_SEEN),
                search_fetch(render::FIND_TEXT_LIMIT, PREFETCH_MORE),
                |c| render::locate_all(c, windows, query, "", false, "").map(|_| ()),
            )
            .await;
        let near = render::closest(&cache, windows, query, WAIT_CLOSEST);
        if near.is_empty() {
            return if looks_like_sleep(query) {
                "; nothing there comes close: wait_for is no sleep, to wait a fixed time \
                 use pause"
                    .into()
            } else {
                String::new()
            };
        }
        self.b.fill_actions(&mut cache, &near).await;
        let key = app.to_lowercase();
        let mut lines = Vec::new();
        for id in &near {
            let rid = self.add_ref(id, &cache[id], &key).await;
            lines.push(render::describe(&cache[id], rid));
        }
        format!("; closest:\n{}", lines.join("\n"))
    }

    /// `wait_for` a window of an allowed app (`app`, when given) whose
    /// title or app name contains `query` to open, or with `gone` to close.
    /// Re-checks the compositor's window list when an app's windows changed
    /// (AT-SPI), or every WAIT_FALLBACK.
    async fn wait_window(&self, a: &Json, query: &str) -> R<String> {
        let app = arg_s(a, "app", "").to_lowercase();
        let gone = arg_b(a, "gone", false);
        let (limit_ms, note) = wait_ms(a, "timeout_ms", 5000);
        let limit = Duration::from_millis(limit_ms);
        if !app.is_empty() && !self.is_allowed(&app) {
            return Err(self.not_allowed(&app));
        }
        self.b.enable().await;
        let start = Instant::now();
        loop {
            let mark = self.b.change_mark();
            let allowed = self.allowed();
            let list = self.b.windows_quick(query, &allowed).await?;
            // KWin's class may carry a prefix ("org.kde.kate").
            let hit = list.iter().find(|w| w.app.to_lowercase().contains(&app));
            let ms = start.elapsed().as_millis();
            match hit {
                Some(w) if !gone => {
                    return Ok(format!(
                        "window found after {ms} ms{note}: {}",
                        describe_window(w)
                    ));
                }
                None if gone => return Ok(format!("window gone after {ms} ms{note}")),
                _ => {}
            }
            if start.elapsed() >= limit {
                let what = if gone { "to close" } else { "to open" };
                let of = if app.is_empty() {
                    "an allowed app".to_string()
                } else {
                    format!("'{app}'")
                };
                return Err(format!(
                    "timed out after {ms} ms waiting for a window of {of} matching '{query}' {what}{note}"
                ));
            }
            let checked = Instant::now();
            let left = limit.saturating_sub(start.elapsed());
            // Window changes of every app wake this; the app's own changes
            // too (a renamed window).
            let near = if app.is_empty() {
                Vec::new()
            } else {
                self.b.app_windows(&app).await.unwrap_or_default()
            };
            self.b
                .wait_change(&near, mark, left.min(WAIT_FALLBACK))
                .await;
            tokio::time::sleep(WAIT_MIN_GAP.saturating_sub(checked.elapsed()).min(left)).await;
        }
    }
}
