//! `activate_window`, and bringing a call's `window` (or a terminal's tab) to
//! the front before its input.

use serde_json::Value as Json;

use crate::backend::{Backend, R, WindowGeo};
use crate::server::Server;
use crate::server::args::req_s;
use crate::server::call::refusal;
use crate::{backend, delivery, render, trace};

impl<B: Backend> Server<B> {
    pub(crate) async fn activate_window(&self, a: &Json) -> R<String> {
        let (app, tab) = match a.get("terminal").and_then(Json::as_str) {
            Some(t) => {
                let (_, app, tab) = self.show_terminal(t, false).await?;
                (app, format!("; {tab}"))
            }
            None => {
                let query = self.prefer_other(&req_s(a, "query")?).await;
                let (_, app) = trace::time("activate", self.activate(&query)).await?;
                (app, String::new())
            }
        };
        Ok(format!(
            "active app now: {}{tab}",
            if app.is_empty() { "unknown" } else { &app }
        ))
    }

    /// Bring the first allowed window matching `query` to the front (the
    /// backend waits until it is), remember its title for
    /// `require_active_allowed`'s hint and `act`'s change note, and return
    /// that title and the active app. Callers hold the input lock.
    async fn activate(&self, query: &str) -> R<(Option<String>, String)> {
        let (title, app) = match self.b.activate_window(query, &self.allowed()).await? {
            Some(a) => (Some(a.title), a.app),
            None => (self.active_title().await, self.b.active_app().await),
        };
        *self.last_active.lock().await = title.clone();
        Ok((title, app))
    }

    /// Whether the active window is an allowed app's and matches `query` as
    /// activate_window would (title or app name contains it). Asks for the
    /// app first, which usually settles it in one read.
    async fn window_is_active(&self, query: &str) -> bool {
        let q = query.to_lowercase();
        let app = self.b.active_app().await;
        if !self.is_allowed(&app) {
            return false;
        }
        // Titles and apps only: the terminals `windows` adds cost a scan
        // of the processes of each terminal window.
        match self.b.windows_quick(query, &self.allowed()).await {
            // In front only if it is (one of) the best match: "Claude" with
            // a terminal titled "~ : claude" in front still activates
            // Claude Desktop (backend::window_rank).
            Ok(list) if !list.is_empty() => {
                let ranked: Vec<(u8, bool)> = list
                    .iter()
                    .filter_map(|w| {
                        backend::window_rank(query, &w.title, &[&w.app]).map(|r| (r, w.active))
                    })
                    .collect();
                let best = ranked.iter().map(|(r, _)| *r).min();
                ranked.iter().any(|(r, active)| *active && Some(*r) == best)
            }
            Ok(_) => false,
            Err(_) => {
                app.to_lowercase().contains(&q)
                    || self
                        .active_title()
                        .await
                        .is_some_and(|t| t.to_lowercase().contains(&q))
            }
        }
    }

    /// Whether `window` (an argument) needs no activation: the window
    /// `ensure_window` would bring forward is already in front.
    pub(crate) async fn window_in_front(&self, query: &str) -> bool {
        if terminal_query(query).is_some() {
            return false;
        }
        let query = self.prefer_other(query).await;
        self.window_is_active(&query).await
    }

    /// An input tool's `window`: activate the matching window unless it is
    /// already in front; "terminal:<what>" brings that terminal tab to the
    /// front (`show_terminal`). Some("activated <title>...") when it
    /// activated one. Runs inside `call`, under the input lock, so nothing
    /// else takes the focus between this and the tool's input.
    pub(crate) async fn ensure_window(&self, query: &str) -> R<Option<String>> {
        if let Some(what) = terminal_query(query) {
            let (title, _, tab) = self.show_terminal(what, true).await?;
            return Ok(Some(format!(
                "activated {}, {tab}",
                render::short_title(&title)
            )));
        }
        let query = self.prefer_other(query).await;
        if trace::time("window_is_active", self.window_is_active(&query)).await {
            trace::note("window in front already: not activated");
            return Ok(None);
        }
        let (title, _) = trace::time("activate", self.activate(&query)).await?;
        Ok(Some(format!(
            "activated {}",
            render::short_title(&title.unwrap_or(query))
        )))
    }

    /// `query`, or the title of another window it matches as well when the
    /// one it would pick is the agent's own (`other_than_own`).
    pub(crate) async fn prefer_other(&self, query: &str) -> String {
        if self.guarded_client().await.is_none() {
            return query.to_string();
        }
        let Ok(list) = self.b.windows_quick(query, &self.allowed()).await else {
            return query.to_string();
        };
        self.other_than_own(query, &list)
            .await
            .unwrap_or_else(|| query.to_string())
    }

    /// Bring the terminal tab of an allowed app whose foreground command,
    /// or its directory, contains `what` (case-insensitive) to the front:
    /// activate its window, then show the tab (Konsole). Tabs of the agent's
    /// own client (`selfguard`) are only picked when no other matches, and
    /// never `for_input`; nor is a tab that cannot be brought forward in a
    /// window with several. Returns the window's title (after the switch),
    /// the active app and the tab as "tab pts/N: <command> in <dir>".
    async fn show_terminal(&self, what: &str, for_input: bool) -> R<(String, String, String)> {
        let q = what.trim().to_lowercase();
        if q.is_empty() {
            return Err("terminal: name a command or directory".into());
        }
        let list = self.b.windows("", &self.allowed()).await?;
        let me = self.guarded_client().await;
        // (window, terminal) per tab: one Konsole process lists every tab
        // under each of its windows.
        let (mut hits, mut own) = (Vec::new(), Vec::new());
        for w in &list {
            let view = match me {
                Some(me) if me.daemon && me.may_own(w.pid) => {
                    Some(self.b.term_view(w.pid, Some(&w.title), me).await)
                }
                _ => None,
            };
            for t in &w.terminals {
                let matches =
                    t.command.to_lowercase().contains(&q) || t.cwd.to_lowercase().contains(&q);
                let seen = |v: &Vec<(&WindowGeo, &backend::Terminal)>| {
                    v.iter().any(|(h, ht)| h.pid == w.pid && ht.tty == t.tty)
                };
                if !matches || seen(&hits) || seen(&own) {
                    continue;
                }
                let ours = me.is_some_and(|me| {
                    me.owns_tty(view.as_ref().unwrap_or(&Default::default()), &t.tty)
                });
                if ours { &mut own } else { &mut hits }.push((w, t));
            }
        }
        let others = hits.len().saturating_sub(1);
        let (w, t) = match (hits.first(), own.first()) {
            (Some(hit), _) => *hit,
            (None, Some(_)) if for_input => {
                let ttys: Vec<&str> = own.iter().map(|(_, t)| t.tty.as_str()).collect();
                return Err(refusal(delivery::nothing_sent(format!(
                    "only the agent's own terminal tab ({}) runs or is in '{what}': input \
                     never goes there",
                    ttys.join(", ")
                ))));
            }
            (None, Some(hit)) => *hit,
            (None, None) => {
                return Err(delivery::nothing_sent(format!(
                    "no terminal of an allowed app runs or is in '{what}' (see windows)"
                )));
            }
        };
        let tab = self.b.term_tab(w.pid, &t.tty).await;
        let several = w.terminals.iter().filter(|x| x.tty != t.tty).count() > 0;
        if for_input && several && tab.is_none() {
            return Err(delivery::nothing_sent(format!(
                "{} cannot bring tab {} to the front, and its window has others: \
                 activate it and switch tabs first",
                w.app, t.tty
            )));
        }
        // The window holding the tab, among the terminal's windows (each
        // lists all its tabs): the one whose tab in front has the title
        // Konsole gives. Unclear when none or several have it; input then
        // could go to the tab another window shows.
        let front = tab.as_ref().map(|t| t.front.trim()).unwrap_or_default();
        let same: Vec<&WindowGeo> = list
            .iter()
            .filter(|x| x.pid == w.pid && x.title.starts_with(front))
            .collect();
        let (title, unclear) = match same.as_slice() {
            _ if front.is_empty() => (w.title.clone(), false),
            [one] => (one.title.clone(), false),
            _ if for_input => {
                return Err(delivery::nothing_sent(format!(
                    "{} has several windows and which one holds tab {} cannot be told \
                     (their tabs in front share a title): activate it and switch tabs first",
                    w.app, t.tty
                )));
            }
            _ => (w.title.clone(), true),
        };
        let (_, app) = trace::time("activate", self.activate(&title)).await?;
        if let Some(tab) = tab.as_ref().filter(|t| !t.shown) {
            trace::time("show_tab", self.b.show_tab(tab)).await?;
            let now = self.active_title().await;
            *self.last_active.lock().await = now;
        }
        let title = self.active_title().await.unwrap_or(title);
        let mut about = format!("tab {}: {}", t.tty, t.command);
        if !t.cwd.is_empty() {
            about.push_str(&format!(" in {}", t.cwd));
        }
        if tab.is_none() && several {
            about.push_str(" (another tab may show: this terminal cannot switch tabs)");
        }
        if unclear {
            about.push_str(" (in another window of it, which may not be the one in front)");
        }
        if others > 0 {
            about.push_str(&format!("; {others} more tabs match"));
        }
        Ok((title, app, about))
    }
}

/// The command or directory of an input tool's `window` of the form
/// "terminal:<what>": the terminal tab running or in it.
pub(crate) fn terminal_query(window: &str) -> Option<&str> {
    let (head, rest) = window.split_once(':')?;
    head.trim()
        .eq_ignore_ascii_case("terminal")
        .then(|| rest.trim())
}
