//! The tree walk: which elements are printed, folded or left out.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::chrome::{ChromeBar, browser_chrome, push_chrome};
use crate::render::describe::{echoes_parent, plain, shown_actions, text_preview};
use crate::render::nodes::{Line, done, get};
use crate::render::roles::interactive;
use crate::render::text::norm_name;

pub struct WalkOpts {
    pub max_depth: usize,
    pub budget: usize,
    pub only_showing: bool,
    pub boring_roles: &'static [&'static str],
    /// Only elements one can operate (see `interactive`), each with its
    /// nearest named ancestor for context.
    pub interactive: bool,
}

/// How a walk ended.
#[derive(Debug, PartialEq)]
pub struct Walked {
    /// The budget ran out before the end.
    pub truncated: bool,
    /// The `after` element was met (always true without one).
    pub after_found: bool,
}

/// Python `walk`: unnamed, actionless nodes of boring roles are skipped and
/// their children lifted to the same depth (see `Shape` for what else is
/// left out). With `after`, only the lines after that element's line are
/// kept and count against the budget: the next page of a cut tree. On Err,
/// every node the walk could not reach yet, so one fetch brings them all.
pub fn walk<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    children: &[Id],
    depth: usize,
    opts: &WalkOpts,
    after: Option<&Id>,
    lines: &mut Vec<Line<Id>>,
) -> Result<Walked, Vec<Id>> {
    let base = lines.len();
    let mut st = Walk {
        cache,
        opts,
        lines,
        missing: Vec::new(),
        after,
        start: None,
        truncated: false,
        chrome: Vec::new(),
    };
    walk_into(&mut st, children, depth, None, false);
    let after_found = after.is_none() || st.start.is_some();
    match st.start {
        Some(start) => drop(st.lines.drain(base..start)),
        None if after.is_some() => st.lines.truncate(base),
        None => {}
    }
    let walked = Walked {
        truncated: st.truncated,
        after_found,
    };
    // The chrome check looks ahead at nodes the walk reaches again.
    let mut seen = std::collections::HashSet::new();
    st.missing.retain(|m| seen.insert(m.clone()));
    done(walked, st.missing)
}

/// A walk in progress.
pub(super) struct Walk<'a, Id> {
    pub(super) cache: &'a Cache<Id>,
    pub(super) opts: &'a WalkOpts,
    pub(super) lines: &'a mut Vec<Line<Id>>,
    pub(super) missing: Vec<Id>,
    /// Lines up to this element's are skipped.
    pub(super) after: Option<&'a Id>,
    /// Index of the first line after `after`'s, once it was printed.
    pub(super) start: Option<usize>,
    pub(super) truncated: bool,
    /// The browser tool bars among the elements printed at the current
    /// level (`browser_chrome`).
    pub(super) chrome: Vec<ChromeBar<'a, Id>>,
}

impl<Id> Walk<'_, Id> {
    /// Lines that count against the budget.
    fn counted(&self) -> usize {
        match (self.after, self.start) {
            (None, _) => self.lines.len(),
            (Some(_), Some(s)) => self.lines.len().saturating_sub(s),
            (Some(_), None) => 0,
        }
    }

    /// Drop the line at `at`; with `lift`, its subtree (the lines after it)
    /// moves up a level.
    pub(super) fn remove(&mut self, at: usize, lift: bool) {
        self.lines.remove(at);
        if let Some(s) = self.start
            && s > at
        {
            self.start = Some(s - 1);
        }
        if lift {
            for line in &mut self.lines[at..] {
                if let Line::Node { depth, .. } | Line::Chrome { depth, .. } = line {
                    *depth = depth.saturating_sub(1);
                }
            }
        }
    }
}

/// Wrapper roles beyond the backend's boring ones: printed only when they
/// carry a name, text, states or actions. Without them they are pure
/// structure (a web page's nameless landmarks and forms, the scroll pane
/// around a page) and their children are lifted, keeping their ids.
const WRAPPER_ROLES: [&str; 8] = [
    "landmark",
    "form",
    "scroll pane",
    "split pane",
    "viewport",
    "paragraph",
    "article",
    "block quote",
];

/// Roles left out when an element of them has nothing to show: no name,
/// text, states, actions or printed children (an empty scroll pane, a
/// separator, a nameless image inside a button, an empty live region).
const EMPTY_LEAF_ROLES: [&str; 13] = [
    "separator",
    "image",
    "icon",
    "alert",
    "status bar",
    "tool bar",
    "menu bar",
    "label",
    "static",
    "heading",
    "filler",
    "panel",
    "section",
];

/// Labels whose only child is the element they name (a web page's `label`
/// around its button or link): the child is printed in their place.
pub(super) const LABEL_ROLES: [&str; 2] = ["label", "static"];

/// How the walk prints an element.
#[derive(PartialEq)]
pub(super) enum Shape {
    /// A line of its own, children below it.
    Line,
    /// Left out, its children lifted to its depth.
    Lift,
}

/// Name, text and states that describe an element beyond its role.
fn bare<Id>(info: &Info<Id>) -> bool {
    info.name.trim().is_empty() && info.states.is_empty() && text_preview(info, 80).is_empty()
}

/// Whether the element has an action of its own: one worth listing other
/// than Chromium's generic doDefault, which its frame and every nameless
/// panel of its window carry (six nested panels in an Electron app).
fn acts_on_its_own<Id>(info: &Info<Id>) -> bool {
    shown_actions(info)
        .iter()
        .any(|a| !a.eq_ignore_ascii_case("dodefault"))
}

pub(super) fn shape<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    info: &Info<Id>,
    opts: &WalkOpts,
) -> Shape {
    let role = info.role.as_str();
    let acts = acts_on_its_own(info);
    if acts {
        return Shape::Line;
    }
    if opts.boring_roles.contains(&role) && info.name.is_empty() {
        return Shape::Lift;
    }
    if WRAPPER_ROLES.contains(&role) && bare(info) {
        return Shape::Lift;
    }
    if LABEL_ROLES.contains(&role) && info.states.is_empty() && plain(info) {
        let name = info.name.trim().to_lowercase();
        let mut kids = info
            .children
            .iter()
            .filter_map(|c| cache.get(c))
            .filter(|k| k.showing || !opts.only_showing);
        if let (Some(kid), None) = (kids.next(), kids.next())
            && !name.is_empty()
            && kid.name.trim().to_lowercase() == name
        {
            return Shape::Lift;
        }
    }
    Shape::Line
}

/// `walk`, going on past missing nodes (the lines are then incomplete and
/// get thrown away) to collect all of them. In an interactive walk, true
/// when a line it kept still wants its nearest named ancestor printed.
/// `parent`: the element printed above `children` (lifted ones skipped).
/// `lifted`: `children` are those of a lifted element, printed at the same
/// level as its siblings.
fn walk_into<'c, Id: Clone + Eq + Hash>(
    st: &mut Walk<'c, Id>,
    children: &'c [Id],
    depth: usize,
    parent: Option<&'c Info<Id>>,
    lifted: bool,
) -> bool {
    let (cache, opts) = (st.cache, st.opts);
    let mut wants_context = false;
    if st.truncated || depth > opts.max_depth {
        return false;
    }
    let outer = (!lifted).then(|| {
        let bars = browser_chrome(cache, children, opts, &mut st.missing);
        std::mem::replace(&mut st.chrome, bars)
    });
    for (c, info) in get(cache, children, &mut st.missing) {
        if st.truncated {
            break;
        }
        if st.counted() >= opts.budget {
            st.truncated = true;
            break;
        }
        if opts.only_showing && !info.showing {
            continue;
        }
        if let Some(i) = st.chrome.iter().position(|b| b.id == c) {
            // The first bar prints them all, the others are done.
            if !st.chrome[i].printed {
                wants_context |= push_chrome(st, depth);
            }
            continue;
        }
        if shape(cache, info, opts) == Shape::Lift {
            wants_context |= walk_into(st, &info.children, depth, parent, true);
            continue;
        }
        let at = st.lines.len();
        st.lines.push(Line::Node {
            depth,
            id: c.clone(),
        });
        if st.start.is_none() && st.after == Some(c) {
            st.start = Some(at + 1);
        }
        // Whether the children were looked at, not cut by budget or depth.
        let walked = st.counted() < opts.budget && depth < opts.max_depth;
        let kids_want = walk_into(st, &info.children, depth + 1, Some(info), false);
        if opts.interactive {
            if interactive(info) {
                wants_context = true;
            } else if !kids_want || info.name.trim().is_empty() || echoes_only_child(st, at, info) {
                // Neither operable nor the context something below needs.
                st.remove(at, true);
                wants_context |= kids_want;
            }
        } else if st.lines.len() == at + 1
            && (info.children.is_empty() || walked)
            && ((EMPTY_LEAF_ROLES.contains(&info.role.as_str())
                && bare(info)
                && !acts_on_its_own(info))
                || parent.is_some_and(|p| echoes_parent(info, p)))
        {
            st.remove(at, false);
        }
    }
    if let Some(outer) = outer {
        st.chrome = outer;
    }
    wants_context
}

/// Whether the line at `at` (`info`'s) has a single line right below it
/// that carries the same name: a list item or heading named after the one
/// link in it says nothing as context.
fn echoes_only_child<Id: Clone + Eq + Hash>(st: &Walk<'_, Id>, at: usize, info: &Info<Id>) -> bool {
    let Some(Line::Node { depth, .. }) = st.lines.get(at) else {
        return false;
    };
    let mut below = st.lines[at + 1..].iter().filter_map(|l| match l {
        Line::Node { depth: d, id } if *d == depth + 1 => Some(id),
        _ => None,
    });
    match (below.next(), below.next()) {
        (Some(id), None) => st
            .cache
            .get(id)
            .is_some_and(|kid| norm_name(&kid.name) == norm_name(&info.name)),
        _ => false,
    }
}
