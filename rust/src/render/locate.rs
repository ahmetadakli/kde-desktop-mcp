//! locate: the one element a query means, and the tie-breaks.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::find::FIND_MAX_SEEN;
use crate::render::menu::{MENU_ITEM_ROLES, holds};
use crate::render::nodes::done;
use crate::render::query::{Hit, Query, RANKS, is_title, matches, rank};
use crate::render::roles::{
    DIALOG_BUTTON_ROLES, PAGE_ROLE, TAB_STRIP_ROLE, editable, interactive, is_dialog, role_in,
};
use crate::render::text::fold;

/// What `locate_all` found.
#[derive(Clone, Debug, PartialEq)]
pub struct Matches<Id> {
    /// The best matches the tie-breaks left, in document order, each with
    /// the window (one of the roots) it is in; never empty. More than one:
    /// the query is ambiguous.
    pub picked: Vec<(Id, Id)>,
    /// They matched the synonyms of the `role` asked for, not the role
    /// itself (`with_role_synonyms`); set by the caller.
    pub by_synonym: bool,
    /// Matches in a browser's chrome (tool bars, tab strip) left out for
    /// ones in its page: the reply says so.
    pub over_chrome: usize,
}

impl<Id> Matches<Id> {
    /// The element a read takes: the first one picked.
    pub fn first(&self) -> &Id {
        &self.picked[0].0
    }
}

/// Keep the items `keep` holds for, when it holds for any (else all).
fn narrow<T>(items: &mut Vec<T>, keep: impl Fn(&T) -> bool) {
    if items.iter().any(&keep) {
        items.retain(keep);
    }
}

/// Where a match sits (`locate_all`): bits of these.
pub(super) const IN_PAGE: u8 = 1;

pub(super) const IN_DIALOG: u8 = 2;

/// One of a window's own buttons (`window_buttons`).
pub(super) const WINDOW_BUTTON: u8 = 4;

/// A button named like a window's close button, not in a tab: one of the
/// window's own when it sits in a browser's chrome (Firefox draws its
/// title bar's buttons beside the tab strip, often only "Close").
pub(super) const CLOSE_NAMED: u8 = 8;

/// Names of a window's own buttons (close, minimize, maximize, restore)
/// as KWin, GTK, Firefox and Windows give them, in English and Turkish;
/// the close button's first.
pub(super) const WINDOW_BUTTON_NAMES: [&str; 17] = [
    "close",
    "kapat",
    "minimize",
    "minimise",
    "maximize",
    "maximise",
    "restore",
    "restore down",
    "simge durumuna küçült",
    "küçült",
    "en aza indir",
    "ekranı kapla",
    "büyüt",
    "ekrana sığdır",
    "önceki boyutuna getir",
    "geri yükle",
    "aşağı geri yükle",
];

/// Whether `info` is a button named one of `names` (`fold`ed).
pub(super) fn button_named<Id>(info: &Info<Id>, names: &[&str]) -> bool {
    if !DIALOG_BUTTON_ROLES.contains(&info.role.as_str()) {
        return false;
    }
    let name = fold(&info.name);
    names.iter().any(|w| fold(w) == name)
}

/// Which of `kids` (the showing children of an element of role
/// `parent_role`) are buttons of the window itself, never picked by a
/// query while anything else matches: all buttons of a title bar
/// (Windows), else the buttons named like them (WINDOW_BUTTON_NAMES) when
/// at least two sit side by side (KWin's and GTK's title bars, Firefox's
/// beside its tabs).
pub(super) fn window_buttons<Id>(parent_role: &str, kids: &[&Info<Id>]) -> Vec<bool> {
    let button = |c: &&Info<Id>| DIALOG_BUTTON_ROLES.contains(&c.role.as_str());
    if parent_role == "title bar" {
        return kids.iter().map(button).collect();
    }
    let named: Vec<bool> = kids
        .iter()
        .map(|c| button_named(c, &WINDOW_BUTTON_NAMES))
        .collect();
    if named.iter().filter(|n| **n).count() >= 2 {
        named
    } else {
        vec![false; kids.len()]
    }
}

/// A match of `locate_all`: the element, the index of its root, and where
/// it sits (IN_PAGE, IN_DIALOG, WINDOW_BUTTON, CLOSE_NAMED).
type Hit3<'a, Id> = (&'a Id, usize, u8);

/// Number of different windows among `hits`.
fn window_count<Id>(hits: &[Hit3<'_, Id>]) -> usize {
    let mut w: Vec<usize> = hits.iter().map(|h| h.1).collect();
    w.sort_unstable();
    w.dedup();
    w.len()
}

/// The first element `locate_all` picks, without a window hint.
#[cfg(test)]
pub fn locate<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    query: &str,
    role: &str,
    titles: bool,
) -> Result<Option<Id>, Vec<Id>> {
    locate_all(cache, roots, query, role, titles, "").map(|m| m.map(|m| m.first().clone()))
}

/// The elements `query` names best, depth-first in document order over
/// visible elements: those whose name equals `query` (`fold`ed: case,
/// Turkish i, whitespace), else those whose name or text contains it (or
/// role, when `role` is given). Window, tab and page titles (TITLE_ROLES)
/// count only when nothing else matches, and with `titles` false not at
/// all. Last, those whose name or text has every word of the query, accents
/// aside. A window's own buttons (`window_buttons`; in a browser's chrome
/// also one named "Close" outside a tab) count only when nothing else
/// matches. When the best matches are all in a browser's chrome (rule 6),
/// none focused or editable, the page's exact or partial matches of a
/// lower rank are taken instead (a page's "close Kapat" over the chrome's
/// "Kapat"), and counted in `over_chrome`. Of these, the ones left after the tie-breaks, which apply in turn
/// while the matches are in several windows of the app (`roots`):
/// 1. those in a window whose title contains `window` (the tool's
///    `window` argument; "" for none) beat the others: the caller named
///    it, and the ACTIVE state can still be the previous window's just
///    after `window` brought this one to the front;
/// 2. the active window's elements beat those of its other windows;
/// 3. those in a dialog (DIALOG_ROLES) beat those in other windows, and of
///    several dialogs the one listed last (opened last) wins;
///
/// and then, wherever they are:
/// 4. an element one operates (`interactive`: a button, an entry, a list
///    item) beats one that only shows the name (a label, a list or
///    heading named the same);
/// 5. an enabled element beats a disabled one (a browser's greyed-out
///    "Forward" against the page's button);
/// 6. in a browser's window (one with a tab strip, TAB_STRIP_ROLE), an
///    element of the page (PAGE_ROLE) beats the browser's own tool bars and
///    tabs ("Close" of each tab against the page's "Close"); how many were
///    left out is counted (`over_chrome`). A dialog in the window is no
///    chrome, and the page never beats a focused or editable chrome
///    element: the page can name its elements anything;
/// 7. the focused element beats the others;
/// 8. one in a dialog inside the window (a web page's modal) beats the
///    others;
/// 9. a menu entry beats what it holds: WinUI's menu bar entry holds a
///    button named the same.
///
/// Ok(None) when nothing matches.
pub fn locate_all<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    query: &str,
    role: &str,
    titles: bool,
    window: &str,
) -> Result<Option<Matches<Id>>, Vec<Id>> {
    let q = Query::new(query);
    // Matches per rank, with the index of their root and where they sit.
    let mut best: [Vec<Hit3<'_, Id>>; RANKS] = Default::default();
    let mut missing = Vec::new();
    let mut stack: Vec<Hit3<'_, Id>> = Vec::new();
    // Per root: it shows a tab strip outside its pages (a browser).
    let mut tabbed = vec![false; roots.len()];
    let showing = |ids: &'_ [Id], missing: &mut Vec<Id>| -> Vec<usize> {
        let mut out = Vec::new();
        for (i, o) in ids.iter().enumerate() {
            match cache.get(o) {
                Some(info) if info.showing => out.push(i),
                Some(_) => {}
                None => missing.push(o.clone()),
            }
        }
        out
    };
    for i in showing(roots, &mut missing).into_iter().rev() {
        stack.push((&roots[i], i, 0));
    }
    let mut seen = 0;
    while let Some((id, w, at)) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let info = &cache[id];
        let title = is_title(info, role);
        if let Some(hit) = matches(info, &q, role)
            && (titles || !title)
        {
            best[rank(hit, title) as usize].push((id, w, at));
        }
        if info.role == TAB_STRIP_ROLE && at & IN_PAGE == 0 {
            tabbed[w] = true;
        }
        // What the children sit in; the root window itself is no dialog
        // inside a window.
        let mut below = at & (IN_PAGE | IN_DIALOG);
        if info.role == PAGE_ROLE {
            below |= IN_PAGE;
        }
        if is_dialog(info) && *id != roots[w] {
            below |= IN_DIALOG;
        }
        let kids = showing(&info.children, &mut missing);
        let infos: Vec<&Info<Id>> = kids.iter().map(|i| &cache[&info.children[*i]]).collect();
        let own = window_buttons(&info.role, &infos);
        for ((i, own), child_info) in kids.into_iter().zip(own).zip(infos).rev() {
            let mut bits = below;
            if own {
                bits |= WINDOW_BUTTON;
            }
            if info.role != "page tab" && button_named(child_info, &WINDOW_BUTTON_NAMES[..2]) {
                bits |= CLOSE_NAMED;
            }
            stack.push((&info.children[i], w, bits));
        }
    }
    // A dialog in the browser's window is no chrome: Firefox draws a
    // page's confirm() outside the page, in front of it.
    let chrome = |h: &Hit3<'_, Id>| tabbed[h.1] && h.2 & (IN_PAGE | IN_DIALOG) == 0;
    let own_button =
        |h: &Hit3<'_, Id>| h.2 & WINDOW_BUTTON != 0 || (h.2 & CLOSE_NAMED != 0 && chrome(h));
    // The window's own close, minimize and maximize buttons only when
    // nothing else matches: Firefox's "Close" beside its tabs closed the
    // browser for a query meant for the page's button.
    let mut over_chrome = 0;
    if best.iter().flatten().any(|h| !own_button(h)) {
        for b in best.iter_mut() {
            over_chrome += b.iter().filter(|h| own_button(h) && chrome(h)).count();
            b.retain(|h| !own_button(h));
        }
    }
    let Some(top) = best.iter().position(|b| !b.is_empty()) else {
        return done(None, missing);
    };
    // The page, which anyone can write, never takes a field of the
    // browser's (its address bar) or the control just focused.
    let kept = |h: &Hit3<'_, Id>| {
        let info = &cache[h.0];
        editable(info) || info.states.contains(&"focused")
    };
    // Only the browser's chrome matches best: a page element that matches
    // less well (its name holds the query) is the one meant rather than
    // the chrome's, as rule 6 has it for matches of the same rank.
    let only_chrome = best[top].iter().all(|h| chrome(h) && !kept(h));
    let page = (top + 1..=rank(Hit::Partial, false) as usize)
        .find(|r| only_chrome && best[*r].iter().any(|h| h.2 & IN_PAGE != 0));
    let mut hits = match page {
        Some(r) => {
            over_chrome += best[top].len();
            let mut hits = std::mem::take(&mut best[r]);
            hits.retain(|h| h.2 & IN_PAGE != 0);
            hits
        }
        None => std::mem::take(&mut best[top]),
    };
    // Rules on the windows (by index in `roots`), in turn.
    let fw = fold(window);
    let windows: Vec<Option<&Info<Id>>> = roots.iter().map(|r| cache.get(r)).collect();
    let rule = |f: &dyn Fn(&Info<Id>) -> bool| -> Vec<bool> {
        windows.iter().map(|w| w.is_some_and(f)).collect()
    };
    let window_rules = [
        rule(&|w| !fw.is_empty() && fold(&w.name).contains(&fw)),
        rule(&|w| w.states.contains(&"active")),
        rule(&|w| is_dialog(w)),
    ];
    for holds in &window_rules {
        if window_count(&hits) > 1 {
            narrow(&mut hits, |h| holds[h.1]);
        }
    }
    let root = |w: usize| &cache[&roots[w]];
    if window_count(&hits) > 1 && is_dialog(root(hits[0].1)) {
        let last = hits.iter().map(|h| h.1).max().unwrap_or(0);
        hits.retain(|h| h.1 == last);
    }
    narrow(&mut hits, |h| interactive(&cache[h.0]));
    narrow(&mut hits, |h| !cache[h.0].states.contains(&"disabled"));
    if hits.len() > 1
        && hits.iter().any(|h| !chrome(h))
        && !hits.iter().any(|h| chrome(h) && kept(h))
    {
        over_chrome += hits.iter().filter(|h| chrome(h)).count();
        hits.retain(|h| !chrome(h));
    }
    narrow(&mut hits, |h| cache[h.0].states.contains(&"focused"));
    narrow(&mut hits, |h| h.2 & IN_DIALOG != 0);
    if hits.len() > 1 {
        let entries: Vec<&Id> = hits
            .iter()
            .filter(|h| role_in(&cache[h.0].role, &MENU_ITEM_ROLES))
            .map(|h| h.0)
            .collect();
        hits.retain(|h| !entries.iter().any(|e| *e != h.0 && holds(cache, e, h.0)));
    }
    let picked = hits
        .into_iter()
        .map(|(id, w, _)| (id.clone(), roots[w].clone()))
        .collect();
    done(
        Some(Matches {
            picked,
            by_synonym: false,
            over_chrome,
        }),
        missing,
    )
}
