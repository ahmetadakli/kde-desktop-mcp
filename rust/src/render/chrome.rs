//! A browser's own tool bars, on one line.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::describe::short_name;
use crate::render::nodes::{Line, get};
use crate::render::roles::{PAGE_ROLE, editable, interactive};
use crate::render::text::json_str;
use crate::render::walk::{Shape, Walk, WalkOpts, shape};

/// Role of the frame that holds a browser's page (PAGE_ROLE), next to the
/// tool bars around it.
const PAGE_FRAME_ROLE: &str = "internal frame";

const TOOL_BAR_ROLE: &str = "tool bar";

/// Elements a browser's tool bar walk visits at most (`bar_summary`).
const CHROME_MAX_SEEN: usize = 2000;

/// A browser tool bar collapsed into the chrome line.
pub(super) struct ChromeBar<'c, Id> {
    pub(super) id: &'c Id,
    /// The roles it holds, counted: "page tab ×17, button ×9".
    counts: String,
    /// Elements that stay on lines of their own: the selected tab and the
    /// address bar (anything editable).
    pub(super) kept: Vec<&'c Id>,
    pub(super) printed: bool,
}

/// The elements of `ids` printed at their level: lifted ones (`shape`)
/// replaced by theirs, hidden ones left out.
fn printed_level<'c, Id: Clone + Eq + Hash>(
    cache: &'c Cache<Id>,
    ids: &'c [Id],
    opts: &WalkOpts,
    missing: &mut Vec<Id>,
    out: &mut Vec<&'c Id>,
) {
    for (id, info) in get(cache, ids, missing) {
        if opts.only_showing && !info.showing {
            continue;
        }
        if shape(cache, info, opts) == Shape::Lift {
            printed_level(cache, &info.children, opts, missing, out);
        } else {
            out.push(id);
        }
    }
}

/// The tool bars printed at the level of `children` next to an internal
/// frame holding a web page (PAGE_ROLE): a browser's tab strip, navigation
/// and menu bars, a third of its tree. A bar in use (holding the focus) or
/// with nothing to operate is left to the walk. Firefox's layout; AT-SPI
/// names only.
pub(super) fn browser_chrome<'c, Id: Clone + Eq + Hash>(
    cache: &'c Cache<Id>,
    children: &'c [Id],
    opts: &WalkOpts,
    missing: &mut Vec<Id>,
) -> Vec<ChromeBar<'c, Id>> {
    let roles = |ids: &[&Id]| -> Vec<&'c str> {
        ids.iter()
            .filter_map(|id| cache.get(*id).map(|i| i.role.as_str()))
            .collect()
    };
    let mut level = Vec::new();
    printed_level(cache, children, opts, missing, &mut level);
    if !roles(&level).contains(&TOOL_BAR_ROLE) {
        return Vec::new();
    }
    let page_frame = level.iter().any(|f| {
        let frame = &cache[*f];
        let mut inside = Vec::new();
        frame.role == PAGE_FRAME_ROLE && {
            printed_level(cache, &frame.children, opts, missing, &mut inside);
            roles(&inside).contains(&PAGE_ROLE)
        }
    });
    if !page_frame {
        return Vec::new();
    }
    level
        .into_iter()
        .filter(|b| cache[*b].role == TOOL_BAR_ROLE)
        .filter_map(|b| bar_summary(cache, b, opts.only_showing, missing))
        .filter(|b| !b.counts.is_empty() || !b.kept.is_empty())
        .collect()
}

/// `bar`'s counts and kept elements; None when it holds the focus.
fn bar_summary<'c, Id: Clone + Eq + Hash>(
    cache: &'c Cache<Id>,
    bar: &'c Id,
    only_showing: bool,
    missing: &mut Vec<Id>,
) -> Option<ChromeBar<'c, Id>> {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    let mut kept = Vec::new();
    let mut stack: Vec<&Id> = cache[bar].children.iter().rev().collect();
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > CHROME_MAX_SEEN {
            break;
        }
        let Some(info) = cache.get(id) else {
            missing.push(id.clone());
            continue;
        };
        if only_showing && !info.showing {
            continue;
        }
        if info.states.contains(&"focused") {
            return None;
        }
        if interactive(info) {
            match counts.iter_mut().find(|(r, _)| *r == info.role) {
                Some((_, n)) => *n += 1,
                None => counts.push((&info.role, 1)),
            }
        }
        let selected_tab = info.role == "page tab" && info.states.contains(&"selected");
        if selected_tab || editable(info) {
            kept.push(id);
            continue;
        }
        stack.extend(info.children.iter().rev());
    }
    let counts = counts
        .iter()
        .map(|(r, n)| format!("{r} ×{n}"))
        .collect::<Vec<_>>()
        .join(", ");
    Some(ChromeBar {
        id: bar,
        counts,
        kept,
        printed: false,
    })
}

/// Print the chrome line for all of `bars`, then their kept elements as
/// lines of their own (without children) at the same depth. True when a
/// kept line wants context (an interactive walk).
pub(super) fn push_chrome<Id: Clone + Eq + Hash>(st: &mut Walk<'_, Id>, depth: usize) -> bool {
    st.lines.push(Line::Chrome {
        depth,
        bars: st
            .chrome
            .iter()
            .map(|b| (b.id.clone(), b.counts.clone()))
            .collect(),
    });
    let mut kept = false;
    for bar in st.chrome.iter_mut() {
        bar.printed = true;
        for &id in &bar.kept {
            let at = st.lines.len();
            st.lines.push(Line::Node {
                depth,
                id: id.clone(),
            });
            if st.start.is_none() && st.after == Some(id) {
                st.start = Some(at + 1);
            }
            kept = true;
        }
    }
    kept && st.opts.interactive
}

/// The text of a `Line::Chrome`: each bar with its id, name and counts,
/// and how to list one in full.
pub fn chrome_line<Id>(depth: usize, bars: &[(u64, &Info<Id>, &str)]) -> String {
    let bars: Vec<String> = bars
        .iter()
        .map(|(rid, info, counts)| {
            let name = match short_name(info) {
                n if n.is_empty() => String::new(),
                n => format!(" {}", json_str(&n)),
            };
            match *counts {
                "" => format!("[{rid}]{name}"),
                c => format!("[{rid}]{name}: {c}"),
            }
        })
        .collect();
    format!(
        "{}browser tool bars, tree(root_id=<id>) lists one: {}",
        " ".repeat(depth),
        bars.join("; ")
    )
}
