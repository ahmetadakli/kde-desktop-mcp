//! From a call's target (`id`, or `app` + `query` + `role`) to one element:
//! the search, its tie-breaks, and what a miss or a tie offers instead.

use std::collections::HashMap;

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Fetch, Info, R};
use crate::render::Line;
use crate::server::Server;
use crate::server::args::arg_s;
use crate::server::call::{note_step_element, refusal};
use crate::server::gate::GATE;
use crate::server::reads::{PREFETCH_MORE, search_fetch};
use crate::{backend, render, semantic, trace};

/// Candidates an ambiguous target lists (`Server::untie`).
pub(crate) const AMBIGUOUS_SHOWN: usize = 6;

/// Candidates of an ambiguous target measured for an on-screen area at
/// most (`Server::untie`): more are refused as they are, as dropping the
/// ones without would rarely leave one.
const AREA_CHECK_MAX: usize = 2 * AMBIGUOUS_SHOWN;

/// Off-screen matches or close names a missed search offers.
const MISS_SUGGESTIONS: usize = 5;

/// Roles of fields whose labels `by_label` reads besides editable ones.
const FIELD_ROLES: &[&str] = &["entry", "text", "password text", "spin button", "combo box"];

/// Most fields whose labels one `by_label` reads.
const LABEL_FIELDS: usize = 60;

/// Nodes of a web page fetched when looking for matches scrolled out of
/// view (see `Server::miss_report`).
const OFFSCREEN_FETCH: usize = 3000;

/// What `Server::locate` found: the matches, or the windows searched; with
/// the nodes fetched.
enum Located<Id> {
    /// The matches, the nodes read, and whether they came from a kept read.
    Found(render::Matches<Id>, Cache<Id>, bool),
    /// The windows searched and the nodes read there.
    Missed(Vec<Id>, Cache<Id>),
}

/// `render::locate_all`, and when nothing of `role` matches, again with its
/// synonyms (`render::with_role_synonyms`; `by_synonym` set then).
fn locate_with_synonyms<Id: Clone + Eq + std::hash::Hash>(
    cache: &Cache<Id>,
    windows: &[Id],
    query: &str,
    role: &str,
    titles: bool,
    window: &str,
) -> Result<Option<render::Matches<Id>>, Vec<Id>> {
    let (m, by_synonym) = render::with_role_synonyms(role, Option::is_some, |r| {
        render::locate_all(cache, windows, query, r, titles, window)
    })?;
    Ok(m.map(|mut m| {
        m.by_synonym = by_synonym;
        m
    }))
}

/// Whether the tool being run (`GATE`) with `args`, its target a label
/// `info`, needs the field the label is for instead: set_text and focus
/// always, act for a verified action (check, select…) or when the label
/// has no action of its own. A click on a label is left alone (it reaches
/// its field as the user's would), as are reads.
fn label_needs_field<Id>(args: &Json, info: &Info<Id>) -> bool {
    let tool = GATE
        .try_with(|g| g.borrow().tool.clone())
        .unwrap_or_default();
    match tool.as_str() {
        "set_text" | "focus" => true,
        "act" => {
            semantic::Verb::parse(&arg_s(args, "action", "")).is_some()
                || args
                    .get("option")
                    .and_then(Json::as_str)
                    .is_some_and(|o| !o.trim().is_empty())
                || info.actions.is_empty()
        }
        _ => false,
    }
}

/// The window at or above `id` in `cache`, as the backend walks up to it
/// (`backend::WindowWalk`: the nearest frame, window or dialog, a web
/// page's modal aside); None when the way up is not known for
/// sure (a node listed by two parents).
pub(crate) fn frame_in<Id: Clone + Eq + std::hash::Hash>(cache: &Cache<Id>, id: &Id) -> Option<Id> {
    let mut parents: HashMap<&Id, Option<&Id>> = HashMap::new();
    for (p, info) in cache {
        for c in &info.children {
            parents
                .entry(c)
                .and_modify(|seen| {
                    if *seen != Some(p) {
                        *seen = None;
                    }
                })
                .or_insert(Some(p));
        }
    }
    // A web page's modal (a dialog under "document web") is no window:
    // its ACTIVE state is never set, so the frame above it counts.
    let mut walk = backend::WindowWalk::default();
    let mut cur = id;
    let mut below: Option<&Id> = None;
    for _ in 0..=cache.len() {
        let info = cache.get(cur)?;
        // A top-level of another role (a plain Qt widget is a "filler")
        // is the window: the level right under the application.
        if info.role == "application" {
            let end: Option<&Id> = walk.end();
            return end.or(below).cloned();
        }
        if let Some(w) = walk.step(cur, &info.role) {
            return Some(w.clone());
        }
        below = Some(cur);
        match parents.get(cur) {
            Some(Some(p)) => cur = p,
            // Listed by two parents: not known for sure.
            Some(None) => return None,
            None => break,
        }
    }
    walk.end().cloned()
}

/// An element picked by `id`, or found by `app` + `query`.
pub(crate) struct Target<Id> {
    pub(crate) id: Id,
    /// `[id] role "name"` when found by query, so the reply says what was hit.
    pub(crate) found: Option<String>,
    /// The app it belongs to (lower case) and its role.
    pub(crate) app: String,
    pub(crate) role: String,
}

impl<Id> Target<Id> {
    /// A password field: its text is never read, and written only where
    /// the allowlist (or DESKTOP_MCP_ALLOW_PASSWORDS) allows it.
    pub(crate) fn protected(&self) -> bool {
        render::is_protected_role(&self.role)
    }
}

impl<Id> Target<Id> {
    /// Prefix a one-line reply with the element a query picked.
    pub(crate) fn reply(&self, text: &str) -> String {
        match &self.found {
            Some(d) => format!("{d}: {text}"),
            None => text.to_string(),
        }
    }
}

impl<B: Backend> Server<B> {
    /// Fetch the visible part of `app` and find the elements `query` names
    /// (render::locate_all; `window` the tool's window argument or "");
    /// window and tab titles only with `titles` (see render::TITLE_ROLES).
    /// `kept`: a kept read of `app` may serve. The cache holds no action
    /// names: `fill_actions` before describing.
    async fn locate(
        &self,
        app: &str,
        query: &str,
        role: &str,
        titles: bool,
        kept: bool,
        window: &str,
    ) -> R<Located<B::Id>> {
        let windows = trace::time("app_windows", self.app_windows(app)).await?;
        let app = app.to_lowercase();
        let (found, cache, cached) = self
            .read_app(
                kept.then_some(app.as_str()),
                &windows,
                Cache::new(),
                search_fetch(render::FIND_TEXT_LIMIT, render::FIND_MAX_SEEN),
                search_fetch(render::FIND_TEXT_LIMIT, PREFETCH_MORE),
                |c| locate_with_synonyms(c, &windows, query, role, titles, window),
            )
            .await;
        Ok(match found {
            // Matched through the synonyms of `role` while an element of
            // `role` itself is only scrolled out of view: that one is
            // meant, and the miss offers it.
            Some(m)
                if m.by_synonym && self.offscreen_of_role(&windows, &cache, query, role).await =>
            {
                Located::Missed(windows, cache)
            }
            Some(m) => Located::Found(m, cache, cached),
            None => Located::Missed(windows, cache),
        })
    }

    /// Whether an element of `role` exactly (no synonyms) that `query`
    /// names is scrolled out of view in a web page of `windows` (whose
    /// visible part `cache` holds).
    async fn offscreen_of_role(
        &self,
        windows: &[B::Id],
        cache: &Cache<B::Id>,
        query: &str,
        role: &str,
    ) -> bool {
        let docs = render::showing_documents(cache, windows);
        if docs.is_empty() {
            return false;
        }
        let mut off = Cache::new();
        let fetch = Fetch {
            offscreen: true,
            ..search_fetch(render::FIND_TEXT_LIMIT, OFFSCREEN_FETCH)
        };
        self.b.prefetch_with(&mut off, docs.clone(), &fetch).await;
        !render::find_offscreen(&off, &docs, query, role, 1).is_empty()
    }

    /// `locate` in the app windows `windows`, read afresh: the first
    /// element picked (a read takes the first of a tie), and whether it
    /// matched the synonyms of `role` rather than `role` itself.
    pub(crate) async fn locate_in(
        &self,
        windows: Vec<B::Id>,
        query: &str,
        role: &str,
        titles: bool,
    ) -> Option<(B::Id, Cache<B::Id>, bool)> {
        let (found, cache, _) = self
            .read_app(
                None,
                &windows,
                Cache::new(),
                search_fetch(render::FIND_TEXT_LIMIT, render::FIND_MAX_SEEN),
                search_fetch(render::FIND_TEXT_LIMIT, PREFETCH_MORE),
                |c| locate_with_synonyms(c, &windows, query, role, titles, ""),
            )
            .await;
        found.map(|m| (m.first().clone(), cache, m.by_synonym))
    }

    /// What to offer when nothing visible in `windows` matches `query`
    /// (and `role`, nor its synonyms), first found first: matches of `role`
    /// (or its synonyms) scrolled out of view in the page (web documents
    /// only); with `role` given, the visible elements of other roles that
    /// match, then off-screen ones of other roles (with their roles); else
    /// the visible elements with the closest names, with their ids. Empty
    /// when there are none. `cache` holds the visible part of `windows`.
    pub(crate) async fn miss_report(
        &self,
        windows: &[B::Id],
        cache: &mut Cache<B::Id>,
        app: &str,
        query: &str,
        role: &str,
    ) -> String {
        let as_lines = |ids: Vec<B::Id>| -> Vec<Line<B::Id>> {
            ids.into_iter()
                .map(|id| Line::Node { depth: 0, id })
                .collect()
        };
        let roles_of = |c: &Cache<B::Id>, ids: &[B::Id]| -> String {
            let mut roles: Vec<String> = Vec::new();
            for id in ids {
                let r = render::py_repr(&c[id].role);
                if !roles.contains(&r) {
                    roles.push(r);
                }
            }
            roles.join(", ")
        };
        let with_role = !role.trim().is_empty() && !query.trim().is_empty();
        let docs = render::showing_documents(cache, windows);
        let mut off = Cache::new();
        if !docs.is_empty() {
            let fetch = Fetch {
                offscreen: true,
                ..search_fetch(render::FIND_TEXT_LIMIT, OFFSCREEN_FETCH)
            };
            trace::time(
                "prefetch offscreen",
                self.b.prefetch_with(&mut off, docs.clone(), &fetch),
            )
            .await;
            // The role asked for, else its synonyms: the element wanted
            // may just be scrolled out of view.
            let (hits, by_synonym) = render::with_role_synonyms(
                role,
                |h: &Vec<B::Id>| !h.is_empty(),
                |r| {
                    Ok::<_, Vec<B::Id>>(render::find_offscreen(
                        &off,
                        &docs,
                        query,
                        r,
                        MISS_SUGGESTIONS,
                    ))
                },
            )
            .unwrap_or_default();
            if !hits.is_empty() {
                let roles: Vec<&str> = hits.iter().map(|id| off[id].role.as_str()).collect();
                let note = render::synonym_note(role, by_synonym, &roles);
                let note = if note.is_empty() {
                    note
                } else {
                    format!(" ({note})")
                };
                self.b.fill_actions(&mut off, &hits).await;
                let (text, _) = self.print(as_lines(hits), &off, app).await;
                return format!(
                    "\noff-screen, scrolled out of view{note} (act and get_text work on \
                     them; act action=scroll_to before click):\n{text}"
                );
            }
        }
        if with_role {
            // Visible elements the query names in other roles: the role
            // asked for (and its synonyms) was the miss.
            if let Ok(other) = render::find(cache, windows, query, "", MISS_SUGGESTIONS)
                && !other.is_empty()
            {
                let roles = roles_of(cache, &other);
                self.b.fill_actions(cache, &other).await;
                let (text, _) = self.print(as_lines(other), cache, app).await;
                return format!(
                    "; it matches elements of role {roles} (pass that role, or none):\n{text}"
                );
            }
            let hits = render::find_offscreen(&off, &docs, query, "", MISS_SUGGESTIONS);
            if !hits.is_empty() {
                let roles = roles_of(&off, &hits);
                self.b.fill_actions(&mut off, &hits).await;
                let (text, _) = self.print(as_lines(hits), &off, app).await;
                return format!(
                    "\noff-screen, scrolled out of view, of role {roles} (pass that role, or \
                     none; act action=scroll_to before click):\n{text}"
                );
            }
        }
        let near = render::closest(cache, windows, query, MISS_SUGGESTIONS);
        if near.is_empty() {
            return String::new();
        }
        self.b.fill_actions(cache, &near).await;
        let (text, _) = self.print(as_lines(near), cache, app).await;
        format!("; closest:\n{text}")
    }

    /// For an input tool's query that names several elements (`m`, from
    /// one fresh read in `cache`): when some have an on-screen area and
    /// others none (a collapsed menu's entries), the ones without are left
    /// out (up to AREA_CHECK_MAX candidates, in front or not), and one left
    /// is the target. Else the refusal, listing the candidates with ids,
    /// actions and (when their window is in front) where they are: nothing
    /// is sent.
    async fn untie(
        &self,
        m: &mut render::Matches<B::Id>,
        cache: &mut Cache<B::Id>,
        app: &str,
        query: &str,
        role: &str,
    ) -> R<()> {
        if m.picked.len() <= AREA_CHECK_MAX {
            let ids: Vec<B::Id> = m.picked.iter().map(|(id, _)| id.clone()).collect();
            let area = trace::time("has_area", self.b.has_area(&ids)).await;
            let no_area = |a: &Option<bool>| *a == Some(false);
            if area.iter().any(|a| !no_area(a)) {
                let mut keep = area.iter().map(|a| !no_area(a));
                m.picked.retain(|_| keep.next().unwrap_or(true));
            }
        }
        if m.picked.len() == 1 {
            return Ok(());
        }
        // Only the lines shown: their actions (the read has none) and
        // positions, together.
        let shown: Vec<(B::Id, B::Id)> = m.picked.iter().take(AMBIGUOUS_SHOWN).cloned().collect();
        let shown_ids: Vec<B::Id> = shown.iter().map(|(id, _)| id.clone()).collect();
        let ((), centers) = tokio::join!(
            trace::time("fill_actions", self.b.fill_actions(cache, &shown_ids)),
            trace::time("element_centers", self.b.element_centers_in(&shown))
        );
        let app_key = app.to_lowercase();
        let mut windows: Vec<&B::Id> = m.picked.iter().map(|(_, w)| w).collect();
        windows.dedup();
        let several = windows.len() > 1;
        let mut lines = Vec::new();
        for ((id, w), c) in shown.iter().zip(&centers) {
            let rid = self.add_ref(id, &cache[id], &app_key).await;
            let mut line = render::describe(&cache[id], rid);
            if let Ok((x, y)) = c {
                line.push_str(&format!(" at {x},{y}"));
            }
            if several && let Some(info) = cache.get(w) {
                line.push_str(&format!(" in {}", render::py_repr(&info.name)));
                if render::is_dialog(info) {
                    line.push_str(" (dialog)");
                }
            }
            lines.push(line);
        }
        let n = m.picked.len();
        if n > AMBIGUOUS_SHOWN {
            lines.push(format!("… {} more", n - AMBIGUOUS_SHOWN));
        }
        let with_role = if role.is_empty() {
            String::new()
        } else {
            format!(" with role '{role}'")
        };
        let first_role = &cache[&m.picked[0].0].role;
        let roles_differ = m.picked.iter().any(|(id, _)| &cache[id].role != first_role);
        let narrow = match (several, roles_differ) {
            (true, _) => "pass one id, or window= its title",
            (false, true) => "pass one id, or role",
            (false, false) => "pass one id",
        };
        // A refusal: nothing was sent, and the candidates say what to pass
        // (no on_fail, no "now:" line).
        Err(refusal(format!(
            "ambiguous: {n} elements in '{app}' match '{query}'{with_role}; nothing sent. \
             {narrow}:\n{}",
            lines.join("\n")
        )))
    }

    /// The element an input tool names: `id`, or `app` + `query` (+
    /// `role`). The tool's tier (and confirmation, `permit`) is checked
    /// against the element's app before anything is looked up there. A
    /// query that names several elements equally well, after the
    /// tie-breaks (render::locate_all), is refused with the candidates.
    pub(crate) async fn target(&self, a: &Json) -> R<Target<B::Id>> {
        Ok(self.target_and_center(a, false, true).await?.0)
    }

    /// `target` for a read tool: of several elements a query names equally
    /// well it takes the first, and says so.
    pub(crate) async fn read_target(&self, a: &Json) -> R<Target<B::Id>> {
        Ok(self.target_and_center(a, false, false).await?.0)
    }

    /// `target` (`input`) or `read_target`, and with `center` the element's
    /// centre when it was cheap to measure alongside the last lookups
    /// (found by query); None then to measure it after.
    pub(crate) async fn target_and_center(
        &self,
        a: &Json,
        center: bool,
        input: bool,
    ) -> R<(Target<B::Id>, Option<R<(i32, i32)>>)> {
        if let Some(rid) = a.get("id").and_then(Json::as_i64) {
            let r = trace::time("resolve_ref", self.resolve_ref(rid)).await?;
            trace::time("permit", self.permit(&r.app)).await?;
            self.guard_element(&r.id).await?;
            note_step_element(rid as u64, true);
            let t = Target {
                id: r.id,
                found: None,
                app: r.app,
                role: r.role,
            };
            return Ok((t, None));
        }
        // `role` alone (no `query`) names the first element of that role,
        // e.g. an editor's text: input tools still refuse a tie.
        let has_role = !arg_s(a, "role", "").trim().is_empty();
        let (Some(app), Some(query)) = (
            a.get("app").and_then(Json::as_str),
            a.get("query")
                .and_then(Json::as_str)
                .or(has_role.then_some("")),
        ) else {
            return Err("pass `id` (from tree/find), or `app` and `query` (or `role`)".into());
        };
        if !self.is_allowed(app) {
            return Err(self.not_allowed(app));
        }
        trace::time("permit", self.permit(app)).await?;
        trace::time("enable", self.b.enable()).await;
        let role = arg_s(a, "role", "");
        let window = a.get("window").and_then(Json::as_str).unwrap_or("");
        let app_key = app.to_lowercase();
        let mut kept = true;
        // The label, placeholder or description that named a field.
        let mut labelled: Option<String> = None;
        let (mut id, mut cache, mut at, ties, synonym, over_chrome) = loop {
            let located = self.locate(app, query, &role, true, kept, window);
            let located = trace::time("locate", located).await?;
            let (mut m, mut cache, cached) = match located {
                Located::Found(m, cache, cached) => (m, cache, cached),
                Located::Missed(windows, mut cache) => {
                    if let Some((id, label)) = self.by_label(&cache, query, &role).await {
                        let window = frame_in(&cache, &id).unwrap_or_else(|| windows[0].clone());
                        let m = render::Matches {
                            picked: vec![(id, window)],
                            by_synonym: false,
                            over_chrome: 0,
                        };
                        labelled = Some(label);
                        (m, cache, false)
                    } else {
                        let with_role = if role.is_empty() {
                            String::new()
                        } else {
                            format!(" with role '{role}'")
                        };
                        let report = self
                            .miss_report(&windows, &mut cache, &app_key, query, &role)
                            .await;
                        return Err(format!(
                            "no visible element in '{app}' matches '{query}'{with_role}{report}"
                        ));
                    }
                }
            };
            if input && m.picked.len() > 1 {
                // Candidates come from one read: a kept one is read afresh.
                if cached {
                    self.forget_reads(&app_key);
                    kept = false;
                    continue;
                }
                self.untie(&mut m, &mut cache, app, query, &role).await?;
            }
            let ties = m.picked.len();
            let over_chrome = m.over_chrome;
            let roles: Vec<&str> = m
                .picked
                .iter()
                .map(|(id, _)| cache[id].role.as_str())
                .collect();
            let synonym = render::synonym_note(&role, m.by_synonym, &roles);
            let id = m.first().clone();
            // The window it is in, from the nodes read: no walk up to it.
            let frame = if center { frame_in(&cache, &id) } else { None };
            // An element from a kept read is checked to be still there, in
            // the same round trip as its actions (and centre).
            let (there, _, at) = tokio::join!(
                async { !cached || trace::time("still_there", self.b.still_there(&id)).await },
                trace::time(
                    "fill_actions",
                    self.b.fill_actions(&mut cache, std::slice::from_ref(&id))
                ),
                async {
                    if !center {
                        return None;
                    }
                    let c = async {
                        match &frame {
                            Some(f) => self.b.element_center_in(&id, f).await,
                            None => self.b.element_center(&id).await,
                        }
                    };
                    Some(trace::time("element_center", c).await)
                }
            );
            if there {
                break (id, cache, at, ties, synonym, over_chrome);
            }
            // Gone or hidden without an event: read afresh.
            self.forget_reads(&app_key);
            kept = false;
        };
        // A label named, where the tool needs the field it labels.
        if labelled.is_none()
            && role.trim().is_empty()
            && cache[&id].role == "label"
            && label_needs_field(a, &cache[&id])
            && let Some(field) = self.labelled_field(&id, &mut cache).await
        {
            labelled = Some(cache[&id].name.clone());
            id = field;
            at = None;
        }
        let rid = trace::time("add_ref", self.add_ref(&id, &cache[&id], &app_key)).await;
        note_step_element(rid, true);
        let mut found = render::describe(&cache[&id], rid);
        if ties > 1 {
            found.push_str(&format!(" (first of {ties} matches)"));
        }
        if over_chrome > 0 {
            let s = if over_chrome == 1 { "" } else { "es" };
            found.push_str(&format!(
                " (picked over {over_chrome} browser-chrome match{s})"
            ));
        }
        if !synonym.is_empty() {
            found.push_str(&format!(" ({synonym})"));
        }
        if let Some(label) = labelled {
            found.push_str(&format!(" (labelled {})", render::py_repr(&label)));
        }
        let found = Some(found);
        let role = cache[&id].role.clone();
        self.guard_element(&id).await?;
        let t = Target {
            id,
            found,
            app: app_key,
            role,
        };
        Ok((t, at))
    }

    /// The field label `label` is for: its LABEL_FOR relation (the
    /// backend's `label_target`), else the one visible field `by_label`
    /// finds labelled by its name. Read into `cache` when it was not.
    async fn labelled_field(&self, label: &B::Id, cache: &mut Cache<B::Id>) -> Option<B::Id> {
        if let Some(f) = self.b.label_target(label).await {
            if !cache.contains_key(&f) {
                let info = self.b.info(&f, 0).await;
                if info.role.is_empty() || !info.showing {
                    return None;
                }
                cache.insert(f.clone(), info);
            }
            return Some(f);
        }
        let name = cache.get(label)?.name.clone();
        self.by_label(cache, &name, "").await.map(|(f, _)| f)
    }

    /// The one visible field (an editable element) that its label,
    /// placeholder or description names `query` best (`render::label_rank`),
    /// with that text, for a query that matched no element's name or text:
    /// a web form's label sits outside the entry, which is named after
    /// something else ("Red gerekçesi" over an entry named "Not ·
    /// reddederken zorunlu"). None on no match or a tie. Reads the labels
    /// of at most LABEL_FIELDS fields of `cache`.
    async fn by_label(
        &self,
        cache: &Cache<B::Id>,
        query: &str,
        role: &str,
    ) -> Option<(B::Id, String)> {
        if query.trim().is_empty() {
            return None;
        }
        let synonyms = render::role_synonyms(role).unwrap_or_default();
        let fields: Vec<&B::Id> = cache
            .iter()
            .filter(|(_, i)| {
                i.showing
                    && (i.states.contains(&"editable") || render::role_in(&i.role, FIELD_ROLES))
                    && (render::role_matches(&i.role, role)
                        || (!synonyms.is_empty() && render::role_matches(&i.role, &synonyms)))
            })
            .map(|(id, _)| id)
            .take(LABEL_FIELDS)
            .collect();
        if fields.is_empty() {
            return None;
        }
        let labels =
            futures_util::future::join_all(fields.iter().map(|id| self.b.labels(id))).await;
        let mut best: Option<(u8, &B::Id, String)> = None;
        let mut tied = false;
        for (id, texts) in fields.into_iter().zip(labels) {
            let Some((rank, text)) = texts
                .into_iter()
                .filter_map(|t| Some((render::label_rank(&t, query)?, t)))
                .min_by_key(|(r, _)| *r)
            else {
                continue;
            };
            match &best {
                Some((b, _, _)) if *b < rank => {}
                Some((b, _, _)) if *b == rank => tied = true,
                _ => {
                    best = Some((rank, id, text));
                    tied = false;
                }
            }
        }
        best.filter(|_| !tied).map(|(_, id, t)| (id.clone(), t))
    }
}
