//! What an input changed: the effect line and the `observe` views (focus, tree,
//! screenshot) of its reply.

use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::backend::{Backend, Cache, R};
use crate::server::Server;
use crate::server::args::arg_i;
use crate::server::call::Out;
use crate::server::content::WEB_TOOLKITS;
use crate::server::gate::{GATE, MAX_SETTLE_MS, SETTLE_MS};
use crate::server::held::chord_keys;
use crate::server::reads::search_fetch;
use crate::{backend, render, trace};

/// What an input tool's `observe` asks to see after the input settled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Observe {
    Nothing,
    Focus,
    Tree,
    Screenshot,
}

/// Size of the tree `observe: "tree"` returns.
const OBSERVE_TREE_NODES: i64 = 150;

const OBSERVE_TREE_CHARS: usize = 6000;

/// What an input is compared on: the active window (app, title), the
/// focused element (id, role, name, states) and, for the allowed app the
/// input goes to, the web page its window shows. Two reads, about 1 ms,
/// and three more for the page.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Fingerprint<Id> {
    pub(crate) window: Option<(String, String)>,
    pub(crate) focus: Option<(Id, String, String, Vec<&'static str>)>,
    /// The allowed app the input goes to (lower case) and its windows,
    /// whose change events count for the effect; None when not read.
    pub(crate) app: Option<(String, Vec<Id>)>,
    /// The page the app's window shows (`Backend::page`).
    pub(crate) page: Option<backend::Page>,
    /// A hash of what the app's windows show (`content_hash`), read only
    /// when the backend gets no change events: an input that changes a
    /// display but neither focus nor title still shows.
    pub(crate) content: Option<u64>,
}

/// After an input to a window showing a web page, how much longer than
/// the settle the effect line waits for the app to report a change: a
/// link or a web app's row starts loading the next page only after a
/// round trip of its own.
pub(crate) const PAGE_SETTLE: Duration = Duration::from_millis(400);

/// Keys (`chord_keys`, joined) after which the effect line waits
/// PAGE_SETTLE for a web page to start reacting: they submit a form,
/// press the focused link or button, go back or forward, or reload.
/// Other keys (ctrl+l, Escape, Tab, a letter) show their effect at once
/// or not at all.
const PAGE_KEYS: [&str; 9] = [
    "enter",
    "kpenter",
    "space",
    "alt+left",
    "alt+right",
    "f5",
    "ctrl+f5",
    "ctrl+r",
    "ctrl+shift+r",
];

/// Whether the effect line after `tool` (arguments `a`) on a web page
/// waits PAGE_SETTLE past its settle for the page to start reacting: not
/// after a verified action (`act` read the state back already), a key
/// that loads or presses nothing (PAGE_KEYS), text typed without a final
/// Enter, a field written or an element focused.
pub(crate) fn waits_for_page(tool: &str, a: &Json, verified: bool) -> bool {
    match tool {
        _ if verified => false,
        "key" => {
            let sorted = |c: &str| {
                let mut k = chord_keys(c);
                k.sort();
                k
            };
            let keys = sorted(a.get("combo").and_then(Json::as_str).unwrap_or_default());
            PAGE_KEYS.iter().any(|p| sorted(p) == keys)
        }
        "type_text" => a
            .get("text")
            .and_then(Json::as_str)
            .is_some_and(|t| t.ends_with('\n')),
        "set_text" | "focus" => false,
        _ => true,
    }
}

/// How long `page_of` trusts that a browser's window shows no web page (a
/// dialog, a mail app's window without a web view) before searching it
/// again: the search reads up to FIND_MAX_SEEN nodes.
const NO_PAGE_RECHECK: Duration = Duration::from_secs(5);

impl<B: Backend> Server<B> {
    /// The active window and focused element (no app, no page).
    pub(crate) async fn fingerprint(&self) -> Fingerprint<B::Id> {
        let (apps, focus) = tokio::join!(self.b.list_apps(), self.b.focused());
        let window = apps.into_iter().find_map(|a| {
            let name = a.name;
            a.windows
                .into_iter()
                .find(|w| w.active)
                .map(|w| (name.to_lowercase(), w.title))
        });
        Fingerprint {
            window,
            focus: focus.map(|f| (f.id, f.info.role, f.info.name, f.info.states)),
            app: None,
            page: None,
            content: None,
        }
    }

    /// What an input's effect line compares before and after it: the
    /// `fingerprint`, and for `app` (the app the input names, else the
    /// active window's), when allowed, its windows and the page shown.
    /// `content`: the app's content hash when just read (else read here,
    /// for a backend without change events).
    pub(crate) async fn input_fingerprint(
        &self,
        app: Option<String>,
        content: Option<u64>,
    ) -> Fingerprint<B::Id> {
        let named = app.map(|a| a.to_lowercase());
        let allowed = named.clone().filter(|a| self.is_allowed(a));
        // An app named: its windows read alongside.
        let (mut print, named_windows) = tokio::join!(self.fingerprint(), async {
            match &allowed {
                Some(app) => self.b.app_windows(app).await,
                None => None,
            }
        });
        let (app, windows) = match named {
            Some(_) => (allowed, named_windows),
            None => {
                let app = print
                    .window
                    .as_ref()
                    .map(|(a, _)| a.to_lowercase())
                    .filter(|a| self.is_allowed(a));
                let windows = match &app {
                    Some(app) => self.b.app_windows(app).await,
                    None => None,
                };
                (app, windows)
            }
        };
        if let (Some(app), Some(windows)) = (app, windows) {
            print.page = trace::time("page", self.page_of(&app, &windows)).await;
            if self.b.compares_content() {
                print.content = match content {
                    Some(c) => Some(c),
                    None => Some(trace::time("content", self.content_hash(&windows)).await),
                };
            }
            print.app = Some((app, windows));
        }
        print
    }

    /// The web page a browser `app` (Firefox, Chromium and Electron apps)
    /// shows in the window an input goes to (`page_window`), for the effect
    /// line. The document found for that window is read again while it
    /// shows (one round trip), else searched for in that window only; a
    /// window without one is remembered as such until another window is
    /// the one. None for other apps, and when the window is not known.
    async fn page_of(&self, app: &str, windows: &[B::Id]) -> Option<backend::Page> {
        let toolkit = self.b.toolkit_of(windows.first()?).await;
        if !WEB_TOOLKITS.contains(&toolkit.to_lowercase().as_str()) {
            return None;
        }
        let mut cache = Cache::new();
        let window = self.page_window(windows, &mut cache).await?;
        let known = self.page_docs.lock().unwrap().get(app).cloned();
        if let Some((w, doc, at)) = known
            && w == window
        {
            match doc {
                // No document in this window when last looked.
                None if at.elapsed() < NO_PAGE_RECHECK => return None,
                None => {}
                Some(doc) => {
                    if let Some(page) = self.b.page(&doc).await {
                        return Some(page);
                    }
                }
            }
        }
        let found = self
            .active_document(app, vec![window.clone()], &mut cache)
            .await
            .ok();
        let page = match &found {
            Some(doc) => self.b.page(doc).await,
            None => None,
        };
        // A document that shows no page is searched for again next time.
        let doc = match (&found, &page) {
            (Some(_), None) => {
                self.page_docs.lock().unwrap().remove(app);
                return None;
            }
            _ => found,
        };
        self.page_docs
            .lock()
            .unwrap()
            .insert(app.to_string(), (window, doc, Instant::now()));
        page
    }

    /// The window of `app` (`windows`) an input goes to, for `page_of`:
    /// its active one, else its only showing one; None when several show
    /// and none is active (which one the input reaches is not known).
    async fn page_window(&self, windows: &[B::Id], cache: &mut Cache<B::Id>) -> Option<B::Id> {
        // The windows themselves only (limit 1 stops after their level).
        let level = search_fetch(0, 1);
        self.b.prefetch_with(cache, windows.to_vec(), &level).await;
        let showing: Vec<&B::Id> = windows
            .iter()
            .filter(|w| cache.get(*w).is_some_and(|i| i.showing))
            .collect();
        if let Some(w) = showing
            .iter()
            .find(|w| cache[**w].states.contains(&"active"))
        {
            return Some((*w).clone());
        }
        match showing.as_slice() {
            [w] => Some((*w).clone()),
            _ => None,
        }
    }

    /// The app an input tool's arguments name: `app`, else the app of the
    /// element `id` refers to; None for neither.
    pub(crate) async fn input_app(&self, a: &Json) -> Option<String> {
        if let Some(app) = a.get("app").and_then(Json::as_str)
            && !app.trim().is_empty()
        {
            return Some(app.trim().to_lowercase());
        }
        let rid = a.get("id").and_then(Json::as_i64)?;
        let refs = self.refs.lock().await;
        refs.map.get(&(rid as u64)).map(|r| r.app.clone())
    }

    /// After an input tool ran: wait up to `settle_ms` for the app to react
    /// (ending early once it reported a change since `mark`), then the
    /// effect line and what `observe` asks for. `sent`: the tool sent
    /// input (a verified act may find the state there already).
    /// `content`: the element whose page the content wait waited for
    /// (`content_wait`): no settle on top, and its app's changes count.
    pub(crate) async fn after_input(
        &self,
        tool: &str,
        a: &Json,
        observe: Observe,
        (mark, before): (u64, Fingerprint<B::Id>),
        sent: bool,
        content: Option<B::Id>,
    ) -> Out {
        let settle = match content {
            Some(_) => 0,
            None => arg_i(a, "settle_ms", SETTLE_MS).clamp(0, MAX_SETTLE_MS) as u64,
        };
        let verified = GATE.try_with(|g| g.borrow().verified).unwrap_or(false);
        // A page answers late: a little longer, after an input that may
        // load one or press something on it (not when nothing was sent).
        let page_settle =
            settle > 0 && sent && before.page.is_some() && waits_for_page(tool, a, verified);
        if trace::on() && settle > 0 && before.page.is_some() {
            trace::note(&format!(
                "page settle {}: {tool} sent={sent} verified={verified}",
                if page_settle { "on" } else { "skipped" }
            ));
        }
        // The focused element's app reacts (its bus, on Linux), the app the
        // input went to (`act` reaches a browser behind the terminal), and
        // the element whose page the content wait watched.
        let mut near: Vec<B::Id> = before.focus.iter().map(|f| f.0.clone()).collect();
        if let Some((_, windows)) = &before.app {
            near.extend(windows.iter().cloned());
        }
        near.extend(content);
        // Without change events, the app's content is read again until it
        // differs: a display that changed shows although focus and title
        // stayed. A page answers late: a little longer.
        let mut content_now = None;
        let events = if let (Some(was), Some((_, windows)), None) = (
            before.content,
            &before.app,
            self.b.changed_since(&near, mark),
        ) {
            let mut limit = Duration::from_millis(settle);
            if page_settle {
                limit += PAGE_SETTLE;
            }
            let now = trace::time("content settle", self.content_settle(windows, was, limit)).await;
            content_now = Some(now);
            None
        } else {
            if settle > 0 {
                self.b
                    .wait_change(&near, mark, Duration::from_millis(settle))
                    .await;
            }
            let mut events = self.b.changed_since(&near, mark);
            if page_settle && events != Some(true) {
                trace::time("page settle", self.b.wait_change(&near, mark, PAGE_SETTLE)).await;
                events = self.b.changed_since(&near, mark);
            }
            events
        };
        let app = before.app.as_ref().map(|(app, _)| app.clone());
        let after = self.input_fingerprint(app, content_now).await;
        let allowed = self.allowed();
        let is_allowed = |app: &str| allowed.contains(&app.to_lowercase());
        let mut text = format!(
            "; effect: {}",
            effect_text(&before, &after, events, is_allowed)
        );
        text.push_str(&trace::time("surfaces", self.surfaces_note(mark, true)).await);
        if before.window != after.window
            && let Some((app, title)) = &after.window
            && is_allowed(app)
        {
            // Named in the next "not in the allowlist" hint.
            *self.last_active.lock().await = Some(title.clone());
        }
        let mut images = Vec::new();
        match observe {
            Observe::Nothing => {}
            // key and type_text name the focus in their reply already.
            Observe::Focus if matches!(tool, "key" | "type_text") => {}
            Observe::Focus => {
                let note = self.focus_note(false).await;
                match note.strip_prefix("; ") {
                    Some(n) => text.push_str(&format!("\n{n}")),
                    None => text.push_str("\nfocus: none reported in an allowed app"),
                }
            }
            Observe::Tree => {
                let app = a.get("app").and_then(Json::as_str).map(str::to_string);
                match self.observe_tree(app).await {
                    Ok(t) => text.push_str(&format!("\n{t}")),
                    Err(e) => text.push_str(&format!("\nobserve tree failed: {e}")),
                }
            }
            Observe::Screenshot => match self.screenshot(&json!({}), None).await {
                Ok(o) => {
                    text.push_str(&format!("\n{}", o.text));
                    images = o.images;
                }
                Err(e) => text.push_str(&format!("\nobserve screenshot failed: {e}")),
            },
        }
        Out {
            text,
            images,
            structured: None,
        }
    }

    /// A compact tree of the active window of `app` (else of the app in
    /// front), cut at OBSERVE_TREE_CHARS.
    async fn observe_tree(&self, app: Option<String>) -> R<String> {
        let app = match app {
            Some(a) if !a.trim().is_empty() => a,
            _ => self.require_active_allowed().await?,
        };
        let windows = self.app_windows(&app).await?;
        let title = self.active_title().await;
        let mut root = None;
        for w in &windows {
            let info = self.b.info(w, 0).await;
            // Hyprland's active window is no AT-SPI state: match the title.
            if info.states.contains(&"active") || title.as_deref() == Some(info.name.as_str()) {
                root = Some(self.add_ref(w, &info, &app.to_lowercase()).await);
                break;
            }
        }
        let args = match root {
            Some(rid) => json!({"root_id": rid, "max_nodes": OBSERVE_TREE_NODES}),
            None => json!({"app": app, "max_nodes": OBSERVE_TREE_NODES}),
        };
        Ok(cap_lines(self.tree(&args).await?.text, OBSERVE_TREE_CHARS))
    }
}

/// How the effect line names a page: its title, else its address.
fn page_name(p: &backend::Page) -> String {
    match (p.title.is_empty(), p.url.is_empty()) {
        (false, _) => render::py_repr(&p.title),
        (true, false) => p.url.clone(),
        (true, true) => "an untitled page".into(),
    }
}

/// The effect line: how `after` differs from `before`. `events`: whether
/// the app reported changes meanwhile (None: the backend cannot tell).
/// Titles of windows of apps not `allowed` are not named. A page that is
/// loading after the input is said so, as reading it now reads the old
/// or a half page; one that was loading already makes no change of its
/// own (its events are the load's).
pub(crate) fn effect_text<Id: PartialEq>(
    before: &Fingerprint<Id>,
    after: &Fingerprint<Id>,
    events: Option<bool>,
    allowed: impl Fn(&str) -> bool,
) -> String {
    let loading = if after.page.as_ref().is_some_and(|p| p.busy) {
        " (still loading: wait_idle before reading it)"
    } else {
        ""
    };
    let page = match (&before.page, &after.page) {
        (Some(b), Some(a)) if b.differs(a) => {
            let mut out = format!("page changed to {}", page_name(a));
            // The same title: the address tells the pages apart.
            if a.title == b.title && !a.title.is_empty() && !a.url.is_empty() {
                out.push_str(&format!(" ({})", a.url));
            }
            Some(out)
        }
        _ => None,
    };
    let same_app = matches!((&before.window, &after.window),
        (Some((a, _)), Some((b, _))) if a == b);
    if before.window != after.window && !(same_app && page.is_some()) {
        let text = match &after.window {
            Some((app, title)) if allowed(app) && same_app => {
                format!("changed (window title now {})", render::py_repr(title))
            }
            Some((app, title)) if allowed(app) => {
                format!("window changed to {}", render::py_repr(title))
            }
            Some((app, _)) => return format!("window changed to one of '{app}' (not allowed)"),
            None => return "window changed (none active now)".into(),
        };
        return format!("{text}{loading}");
    }
    if let Some(page) = page {
        return format!("{page}{loading}");
    }
    let was_busy = before.page.as_ref().is_some_and(|p| p.busy);
    if before.focus != after.focus {
        return match loading.is_empty() {
            true => "changed".into(),
            false => "changed (the page is still loading: wait_idle before reading it)".into(),
        };
    }
    match (was_busy, !loading.is_empty()) {
        // The input started it.
        (false, true) => "changed: the page started loading (wait_idle before reading it)".into(),
        // Loading before the input: its own changes tell nothing.
        (true, true) if events == Some(true) => {
            "not known: the page was already loading (wait_idle before reading it)".into()
        }
        (true, true) => {
            "no visible change (the page was already loading: wait_idle before reading it)".into()
        }
        _ if events == Some(true) => "changed".into(),
        // No events to go by: what the app shows differs.
        _ if events.is_none()
            && before.content.is_some()
            && after.content.is_some()
            && before.content != after.content =>
        {
            "changed".into()
        }
        _ => "no visible change".into(),
    }
}

/// `text` cut to at most `max` characters at a line end, with a note.
fn cap_lines(text: String, max: usize) -> String {
    if text.chars().count() <= max {
        return text;
    }
    let mut out = String::new();
    for line in text.lines() {
        if out.chars().count() + line.chars().count() + 1 > max {
            break;
        }
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&format!("… (cut at {max} chars; call tree for the rest)"));
    out
}
