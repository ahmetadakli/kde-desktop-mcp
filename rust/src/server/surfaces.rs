//! Menus, combo box lists and dialogs an input opened: the `opened:` notes.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Fetch};
use crate::server::Server;
use crate::server::args::{arg_i, arg_s};
use crate::server::gate::{GATE, SETTLE_MS};
use crate::server::held::chord_keys;
use crate::server::tools::menu::MENU_POLL;
use crate::{render, trace};

/// Roles of elements a click on likely opens a menu, list or dialog with.
pub(crate) const OPENER_ROLES: [&str; 4] = ["combo box", "push button menu", "menu", "menu item"];

/// Whether an input is likely to open a menu, list or dialog, so its reply
/// waits (up to SETTLE_MS) for one to show: a right click, the menu key,
/// F10 or alt + a letter (menus), alt+down (a combo box's list), and the
/// shortcuts that open, save, print or close documents (dialogs).
pub(crate) fn opens_surface(tool: &str, a: &Json) -> bool {
    match tool {
        "click" | "mouse" => {
            arg_s(a, "button", "left").eq_ignore_ascii_case("right") && arg_i(a, "clicks", 1) > 0
        }
        "key" => {
            let keys = chord_keys(&arg_s(a, "combo", ""));
            let k: Vec<&str> = keys.iter().map(String::as_str).collect();
            match k.as_slice() {
                ["menu"] | ["f10"] | ["shift", "f10"] | ["alt", "down"] | ["alt", "f4"] => true,
                ["alt", c] => c.chars().count() == 1 && c.chars().all(char::is_alphanumeric),
                ["ctrl", c] => ["o", "s", "w", "q", "p"].contains(c),
                ["ctrl", "shift", "s"] | ["shift", "ctrl", "s"] => true,
                _ => false,
            }
        }
        _ => false,
    }
}

/// How a surface of `kind` is read: its showing nodes, a dialog's not
/// below its views, documents and tool bars (`render::DIALOG_STOP`).
fn surface_fetch(kind: render::Surface) -> Fetch {
    Fetch {
        only_showing: true,
        text_limit: 0,
        limit: SURFACE_NODES,
        actions: false,
        stop_roles: match kind {
            render::Surface::Dialog => &render::DIALOG_STOP,
            _ => &[],
        },
        offscreen: false,
    }
}

/// At most SURFACE_CANDIDATES of the elements shown: the oldest and the
/// newest half.
fn cap_candidates<T>(mut shown: Vec<T>) -> Vec<T> {
    if shown.len() > SURFACE_CANDIDATES {
        let half = SURFACE_CANDIDATES / 2;
        shown.drain(half..shown.len() - half);
    }
    shown
}

/// A backend id as a number, to remember which surfaces a reply listed
/// (`Gate::reported`, `Server::seen_surfaces`) without reading them.
fn id_hash<I: std::hash::Hash>(id: &I) -> u64 {
    use std::hash::{BuildHasher, BuildHasherDefault, DefaultHasher};
    BuildHasherDefault::<DefaultHasher>::default().hash_one(id)
}

/// Most surfaces one reply lists.
const SURFACE_MAX: usize = 3;

/// Shown elements whose role is looked at: the oldest and the newest half
/// (Qt says a dialog's widgets show before the dialog itself).
const SURFACE_CANDIDATES: usize = 48;

/// Nodes read below a surface per round, and rounds.
const SURFACE_NODES: usize = 300;

const SURFACE_ROUNDS: usize = 3;

impl<B: Backend> Server<B> {
    /// "\nopened: …" for what an input without `observe` opened: when it is
    /// likely to open something (`opens_surface`, a click on an
    /// OPENER_ROLES element) it first waits up to SETTLE_MS for a menu,
    /// list or dialog to show; otherwise only what showed already counts.
    pub(crate) async fn opened_note(&self, tool: &str, a: &Json, mark: u64) -> String {
        if !self.b.names_menus() {
            return String::new();
        }
        let opener =
            opens_surface(tool, a) || GATE.try_with(|g| g.borrow().opener).unwrap_or(false);
        if opener {
            let _ = GATE.try_with(|g| g.borrow_mut().opener = true);
            let wait = Duration::from_millis(SETTLE_MS as u64);
            trace::time("wait_shown", self.b.wait_shown(&[], mark, wait)).await;
        }
        self.surfaces_note(mark, opener).await
    }

    /// "\nopened: …" lines for the menus, popups, combo box lists and
    /// dialogs of allowed apps shown since `mark`, with their entries' ids
    /// (`surfaces`), after this call's "before it, opened: …" lines
    /// (`opened_before`). No round trip when nothing was shown. Without
    /// such events (`shown_since` None), only with `scan`: the active app's
    /// windows are looked at, and what the last scan listed is not again.
    /// What shows after this is left to the next input's reply.
    pub(crate) async fn surfaces_note(&self, mark: u64, scan: bool) -> String {
        if !self.b.names_menus() {
            return String::new();
        }
        let next = self.b.change_mark();
        let quiet = GATE.try_with(|g| g.borrow().quiet).unwrap_or(false);
        let lines = match quiet {
            true => Vec::new(),
            false => self.surfaces_since(mark, scan).await,
        };
        let (before, listed) = GATE
            .try_with(|g| {
                let mut g = g.borrow_mut();
                (std::mem::take(&mut g.before), g.reported.clone())
            })
            .unwrap_or_default();
        *self.shown_pending.lock().await = Some((next, listed));
        let mut out = before;
        for l in lines {
            out.push_str(&format!("\nopened: {l}"));
        }
        out
    }

    /// The surface lines (`surfaces`) for what showed since `mark`, or
    /// with `scan` and no such events, among the active app's windows.
    async fn surfaces_since(&self, mark: u64, scan: bool) -> Vec<String> {
        match self.b.shown_since(mark) {
            Some(shown) if shown.is_empty() => Vec::new(),
            Some(shown) => self.surfaces(cap_candidates(shown), false, None, &[]).await,
            None if scan => {
                let app = self.b.active_app().await;
                if app.is_empty() || !self.is_allowed(&app) {
                    return Vec::new();
                }
                let app = app.to_lowercase();
                let Some(mut windows) = self.b.app_windows(&app).await else {
                    return Vec::new();
                };
                // Menus inside the windows (`open_menus`), looked for after
                // an input likely to open one (a search of the whole app),
                // which may show a little later: up to SETTLE_MS.
                if GATE.try_with(|g| g.borrow().opener).unwrap_or(false) {
                    let start = Instant::now();
                    while let Some(menus) = self.b.open_menus(&windows).await {
                        if !menus.is_empty() {
                            // Opened by this input, though the last look
                            // listed it (the same flyout, opened again).
                            let hashes: Vec<u64> = menus.iter().map(id_hash).collect();
                            self.seen_surfaces
                                .lock()
                                .await
                                .retain(|h| !hashes.contains(h));
                            windows.extend(menus);
                            break;
                        }
                        if start.elapsed() >= Duration::from_millis(SETTLE_MS as u64) {
                            break;
                        }
                        tokio::time::sleep(MENU_POLL).await;
                    }
                }
                self.surfaces(windows, true, Some(&app), &[]).await
            }
            None => Vec::new(),
        }
    }

    /// "\nbefore it, opened: …" lines for the surfaces that showed after
    /// the last input's reply listed what it opened (a dialog a button
    /// opened a few ms after its click), but for those it listed. Taken
    /// before this call's input; said with its own "opened:" lines. No
    /// round trip when nothing was shown.
    pub(crate) async fn opened_before(&self) -> String {
        if !self.b.names_menus() {
            return String::new();
        }
        let Some((mark, listed)) = self.shown_pending.lock().await.clone() else {
            return String::new();
        };
        match self.b.shown_since(mark) {
            Some(shown) if !shown.is_empty() => self
                .surfaces(cap_candidates(shown), false, None, &listed)
                .await
                .iter()
                .map(|l| format!("\nbefore it, opened: {l}"))
                .collect(),
            _ => String::new(),
        }
    }

    /// A line (`render::surface_line`) for each surface among `candidates`
    /// (elements shown lately, or windows): a menu, a combo box's list or
    /// a dialog of an allowed app, still showing, with entries (dialogs
    /// may have none), and neither in `skip` nor listed by this call
    /// already (`id_hash`es): those are not read. `scanned`: the
    /// candidates are windows looked at without change events; one the
    /// last scan listed is left out while it shows. `app`: the (allowed)
    /// app all candidates belong to, when known.
    async fn surfaces(
        &self,
        candidates: Vec<B::Id>,
        scanned: bool,
        app: Option<&str>,
        skip: &[u64],
    ) -> Vec<String> {
        self.surfaces_as(candidates, scanned, app, skip, false)
            .await
    }

    /// `surfaces`; with `dialogs`, every candidate is taken for a dialog
    /// (`dialogs_of`'s, whose roles do not say so).
    pub(crate) async fn surfaces_as(
        &self,
        candidates: Vec<B::Id>,
        scanned: bool,
        app: Option<&str>,
        skip: &[u64],
        dialogs: bool,
    ) -> Vec<String> {
        if candidates.is_empty() {
            return Vec::new();
        }
        let candidates: Vec<(B::Id, String)> = match app {
            Some(app) => candidates.into_iter().map(|c| (c, app.into())).collect(),
            None => self.candidate_apps(candidates).await,
        };
        let candidates: Vec<(B::Id, String)> = candidates
            .into_iter()
            .filter(|(_, app)| !app.is_empty() && self.is_allowed(app))
            .collect();
        if candidates.is_empty() {
            return Vec::new();
        }
        let roles =
            futures_util::future::join_all(candidates.iter().map(|(c, _)| self.b.identity(c)))
                .await;
        let mut picked: Vec<(B::Id, String, render::Surface)> = candidates
            .into_iter()
            .zip(roles)
            .filter_map(|((c, app), (role, _))| {
                let kind = match dialogs {
                    true => render::Surface::Dialog,
                    false => render::surface_kind(&role)?,
                };
                Some((c, app, kind))
            })
            .collect();
        // A list counts only under a combo box.
        let keep = futures_util::future::join_all(picked.iter().map(|(c, _, kind)| async move {
            if *kind != render::Surface::List {
                return true;
            }
            match self.b.parent(c).await {
                Some(p) => self.b.identity(&p).await.0 == "combo box",
                None => false,
            }
        }))
        .await;
        let mut keep = keep.into_iter();
        picked.retain(|_| keep.next().unwrap_or(false));
        // Dialogs first: what they hold is not listed again on its own.
        picked.sort_by_key(|(_, _, kind)| match kind {
            render::Surface::Dialog => 0,
            render::Surface::Menu => 1,
            render::Surface::List => 2,
        });
        let reported = GATE
            .try_with(|g| g.borrow().reported.clone())
            .unwrap_or_default();
        let seen = match scanned {
            true => self.seen_surfaces.lock().await.clone(),
            false => Vec::new(),
        };
        let mut cache = Cache::new();
        let mut found = Vec::new();
        let mut lines = Vec::new();
        for (id, app, kind) in picked {
            if lines.len() >= SURFACE_MAX {
                break;
            }
            // Inside a surface read already.
            if cache.contains_key(&id) {
                continue;
            }
            let hash = id_hash(&id);
            // Listed already: not read again.
            if reported.contains(&hash) || skip.contains(&hash) {
                continue;
            }
            if seen.contains(&hash) {
                // Listed by the last scan: still so while it shows (its
                // own node is enough to tell).
                let fetch = Fetch {
                    limit: 1,
                    ..surface_fetch(kind)
                };
                let mut one = Cache::new();
                self.b
                    .prefetch_with(&mut one, vec![id.clone()], &fetch)
                    .await;
                if one.get(&id).is_some_and(|i| i.showing) {
                    found.push(hash);
                }
                continue;
            }
            let listed = self.surface_entries(&mut cache, &id, kind).await;
            let Some(root) = cache.get(&id) else {
                continue;
            };
            // A dialog with nothing to list says nothing either (Qt keeps a
            // second, empty file dialog window next to the shown one).
            let empty = listed.entries.is_empty()
                && (kind != render::Surface::Dialog || listed.message.is_none());
            if !root.showing || empty {
                continue;
            }
            found.push(hash);
            if kind == render::Surface::Dialog
                && listed.maybe_file_dialog(root)
                && self.b.fills_file_dialog(&id).await
            {
                lines.push(render::file_dialog_line(root));
                continue;
            }
            let mut items = Vec::new();
            for (i, e) in listed.entries.iter().enumerate() {
                // Ids only for the entries the line can show.
                let rid = match i < render::SURFACE_ENTRIES {
                    true => self.add_ref(e, &cache[e], &app).await,
                    false => 0,
                };
                items.push((rid, &cache[e]));
            }
            lines.push(render::surface_line(
                root,
                kind,
                listed.message.as_deref(),
                &items,
            ));
        }
        if scanned {
            *self.seen_surfaces.lock().await = found.clone();
        }
        let _ = GATE.try_with(|g| g.borrow_mut().reported.extend(found));
        lines
    }

    /// Each candidate with the lower-case name of its app ("" when it
    /// could not be read: not allowed), asked once per app. Only for a
    /// backend that cannot tell an element's app (`app_key` None) is it
    /// taken to be the active app's.
    async fn candidate_apps(&self, candidates: Vec<B::Id>) -> Vec<(B::Id, String)> {
        let mut firsts: Vec<(Option<String>, B::Id)> = Vec::new();
        for c in &candidates {
            let key = self.b.app_key(c);
            if !firsts.iter().any(|(k, _)| *k == key) {
                firsts.push((key, c.clone()));
            }
        }
        let names = futures_util::future::join_all(firsts.iter().map(|(k, c)| async move {
            match k {
                Some(_) => self.b.app_name(c).await.unwrap_or_default(),
                None => self.b.active_app().await,
            }
        }))
        .await;
        let apps: Vec<(Option<String>, String)> = firsts
            .into_iter()
            .zip(names)
            .map(|((k, _), n)| (k, n.to_lowercase()))
            .collect();
        candidates
            .into_iter()
            .filter_map(|c| {
                let key = self.b.app_key(&c);
                let app = apps.iter().find(|(k, _)| *k == key)?.1.clone();
                Some((c, app))
            })
            .collect()
    }

    /// The entries of the surface `root` (`render::surface_entries`),
    /// reading the showing nodes below it into `cache`; after
    /// SURFACE_ROUNDS reads, what was found.
    async fn surface_entries(
        &self,
        cache: &mut Cache<B::Id>,
        root: &B::Id,
        kind: render::Surface,
    ) -> render::SurfaceEntries<B::Id> {
        let fetch = surface_fetch(kind);
        self.b
            .prefetch_with(cache, vec![root.clone()], &fetch)
            .await;
        let mut round = 1;
        loop {
            let (listed, missing) = render::surface_entries(cache, root, kind);
            if missing.is_empty() || round >= SURFACE_ROUNDS {
                return listed;
            }
            self.b.prefetch_with(cache, missing, &fetch).await;
            round += 1;
        }
    }
}
