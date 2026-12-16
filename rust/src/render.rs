//! Tree and search output over already-fetched nodes. Pure functions: when a
//! node they need is missing they return it, the caller fetches and retries.
//! The traversal matches the former Python server, so the "Python ..."
//! notes below name the function each one reproduces; the output is more
//! compact (one-space indent, runs of plain siblings on one line, Qt's
//! "Set Focus" action left out).

use std::hash::Hash;

use serde_json::Value as Json;

use crate::backend::{Cache, Info};

pub const TRUNCATED: &str = "… truncated; narrow with find or a deeper root id";
/// Characters of an element's text a search reads (a paragraph's first few
/// sentences).
pub const FIND_TEXT_LIMIT: usize = 1000;
pub const FIND_MAX_SEEN: usize = 20000;

/// A rendered line: either a node (gets an id when printed) or plain text.
#[derive(Debug, PartialEq)]
pub enum Line<Id> {
    Node {
        depth: usize,
        id: Id,
    },
    Raw(String),
    /// A browser's tool bars on one line (`chrome_line`): each bar with the
    /// roles it holds, counted.
    Chrome {
        depth: usize,
        bars: Vec<(Id, String)>,
    },
}

/// The fetched nodes among `ids`, in order; the others go to `missing`.
fn get<'a, Id: Clone + Eq + Hash>(
    cache: &'a Cache<Id>,
    ids: &'a [Id],
    missing: &mut Vec<Id>,
) -> Vec<(&'a Id, &'a Info<Id>)> {
    ids.iter()
        .filter_map(|o| match cache.get(o) {
            Some(info) => Some((o, info)),
            None => {
                missing.push(o.clone());
                None
            }
        })
        .collect()
}

/// `Ok(value)` once nothing was missing, else every missing node at once,
/// so the caller fetches them in one round.
fn done<T, Id>(value: T, missing: Vec<Id>) -> Result<T, Vec<Id>> {
    if missing.is_empty() {
        Ok(value)
    } else {
        Err(missing)
    }
}

fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python-compatible `json.dumps(s, ensure_ascii=False)`.
pub fn json_str(s: &str) -> String {
    Json::String(s.to_string()).to_string()
}

/// Web pages put U+FFFC (OBJECT REPLACEMENT CHARACTER) in a container's
/// text for each child element; it says nothing the tree does not.
const EMBEDDED_OBJECT: char = '\u{FFFC}';

/// Whether an element with this role is a password field (AT-SPI
/// `password text`; the Windows backend names UIA's IsPassword fields so
/// too): its text is never shown, searched or read.
pub fn is_protected_role(role: &str) -> bool {
    role.contains("password")
}

/// The element's text for tree/find output and searches; empty for a
/// password field, whatever the toolkit exposes as its text.
pub fn text_preview<Id>(info: &Info<Id>, limit: usize) -> String {
    if is_protected_role(&info.role) {
        return String::new();
    }
    info.text
        .as_deref()
        .map(|t| first_chars(&t.replace(EMBEDDED_OBJECT, ""), limit))
        .unwrap_or_default()
}

/// Actions that say nothing about the element itself, so listing them only
/// costs tokens (and would keep unnamed containers from being lifted). Qt
/// gives nearly every widget "Set Focus", which the `focus` tool uses on its
/// own; Firefox gives every element inside a clickable one "clickAncestor";
/// Chromium and Electron give every element "showContextMenu" (it made
/// nameless panels nest six deep in a Ferdium tree). `act` still runs them
/// by name.
pub const UNLISTED_ACTIONS: [&str; 3] = ["set focus", "clickancestor", "showcontextmenu"];

/// Actions worth listing.
pub fn shown_actions<Id>(info: &Info<Id>) -> Vec<&str> {
    info.actions
        .iter()
        .map(String::as_str)
        .filter(|a| !a.is_empty() && !UNLISTED_ACTIONS.iter().any(|u| a.eq_ignore_ascii_case(u)))
        .collect()
}

/// Actions a role implies: a link jumps, a button presses, a tab switches,
/// a check box toggles, and in web pages any element with a click handler
/// (a section, a panel) clicks. Listing them on every line cost about a
/// tenth of a Firefox tree. Per role, lower case; an element that also has
/// another action gets its full list, so `act`'s default stays the first.
/// Elements of the roles marked `expected` that have no action at all say
/// `actions=none`, so a button `act` cannot press still stands out.
struct Implied {
    roles: &'static [&'static str],
    actions: &'static [&'static str],
    expected: bool,
}

const IMPLIED_ACTIONS: [Implied; 8] = [
    Implied {
        roles: &["push button", "button"],
        actions: &["press", "click"],
        expected: true,
    },
    Implied {
        roles: &["toggle button"],
        actions: &["press", "toggle", "click"],
        expected: true,
    },
    Implied {
        roles: &["link"],
        actions: &["jump", "click"],
        expected: true,
    },
    Implied {
        roles: &["page tab"],
        actions: &["switch", "press", "click"],
        expected: true,
    },
    Implied {
        roles: &["check box", "check menu item"],
        actions: &["toggle", "check", "uncheck", "click"],
        expected: true,
    },
    Implied {
        roles: &["radio button", "radio menu item"],
        actions: &["select", "check", "click"],
        expected: true,
    },
    Implied {
        roles: &["menu item"],
        actions: &["click", "press", "activate"],
        expected: true,
    },
    Implied {
        roles: &[
            "section",
            "panel",
            "frame",
            "internal frame",
            "document web",
            "page tab list",
            "menu",
        ],
        // Chromium's containers (its frame, panels, pages) say doDefault.
        actions: &["click", "dodefault"],
        expected: false,
    },
];

/// Actions printed: none when every one is implied by the role, `none`
/// when a role that implies one has none.
pub fn listed_actions<Id>(info: &Info<Id>) -> Vec<&str> {
    let actions = shown_actions(info);
    let Some(implied) = IMPLIED_ACTIONS
        .iter()
        .find(|i| i.roles.contains(&info.role.as_str()))
    else {
        return actions;
    };
    if actions.is_empty() {
        return if implied.expected {
            vec!["none"]
        } else {
            actions
        };
    }
    if actions
        .iter()
        .all(|a| implied.actions.iter().any(|i| a.eq_ignore_ascii_case(i)))
    {
        Vec::new()
    } else {
        actions
    }
}

fn short_name<Id>(info: &Info<Id>) -> String {
    first_chars(&info.name.replace('\n', " "), 80)
}

/// A window title in a status note ("now: active window '…'", "activated
/// '…'"): quoted as `py_repr` does, cut at 80 characters like element
/// names (a cut one ends `'…`); the window's app is named beside it where
/// it matters.
pub fn short_title(title: &str) -> String {
    let t = first_chars(title, 80);
    // The mark goes outside the quotes, so the quoted part can be passed
    // back as `window`, which matches a substring of the title.
    let cut = if t.len() < title.len() { "…" } else { "" };
    format!("{}{cut}", py_repr(&t))
}

/// `role "name"` as `describe` shows it, for messages about an element.
pub fn role_and_name(role: &str, name: &str) -> String {
    let role = if role.is_empty() { "?" } else { role };
    let name = first_chars(&name.replace('\n', " "), 80);
    if name.is_empty() {
        role.to_string()
    } else {
        format!("{role} {}", json_str(&name))
    }
}

/// Characters of an element's text a tree/find line shows. Fetches for
/// lines read one more, so a cut shows (`text="…"…`).
pub const PREVIEW_CHARS: usize = 80;

/// The text a line shows, and whether it was cut.
fn line_text<Id>(info: &Info<Id>) -> (String, bool) {
    let txt = text_preview(info, PREVIEW_CHARS + 1);
    if txt.chars().count() > PREVIEW_CHARS {
        (first_chars(&txt, PREVIEW_CHARS), true)
    } else {
        (txt, false)
    }
}

pub fn describe<Id>(info: &Info<Id>, id: u64) -> String {
    describe_but(info, id, None)
}

/// `describe` for the element holding focus: its `focused` state goes
/// without saying ("focus: [3] entry \"To\" {editable}").
pub fn describe_focused<Id>(info: &Info<Id>, id: u64) -> String {
    describe_but(info, id, Some("focused"))
}

fn describe_but<Id>(info: &Info<Id>, id: u64, implied_state: Option<&str>) -> String {
    let name = short_name(info);
    let role = if info.role.is_empty() {
        "?"
    } else {
        &info.role
    };
    let mut out = format!("[{id}] {role}");
    if !name.is_empty() {
        out.push(' ');
        out.push_str(&json_str(&name));
    }
    let (txt, cut) = line_text(info);
    if !txt.is_empty() && txt != name {
        out.push_str(" text=");
        out.push_str(&json_str(&txt));
        if cut {
            out.push('…');
        }
    }
    let states: Vec<&str> = info
        .states
        .iter()
        .copied()
        .filter(|s| Some(*s) != implied_state)
        .collect();
    if !states.is_empty() {
        out.push_str(&format!(" {{{}}}", states.join(",")));
    }
    let actions = listed_actions(info);
    if !actions.is_empty() {
        out.push_str(&format!(" actions={}", actions.join(",")));
    }
    out
}

/// Whether `info` is a static text or label leaf that only repeats what
/// the line of `parent` (the element printed above it) already shows: a
/// heading's or link's own text node, a status bar's "3". Such lines cost
/// a twentieth of a web page's tree and add nothing one could act on.
/// Matching is `fold`ed; only the parts the parent's line shows count.
pub fn echoes_parent<Id>(info: &Info<Id>, parent: &Info<Id>) -> bool {
    if !LABEL_ROLES.contains(&info.role.as_str())
        || !info.states.is_empty()
        || !shown_actions(info).is_empty()
    {
        return false;
    }
    let own = [fold(&short_name(info)), fold(&text_preview(info, 80))];
    if own.iter().all(String::is_empty) {
        return false;
    }
    let shown = format!(
        "{} {}",
        fold(&short_name(parent)),
        fold(&text_preview(parent, 80))
    );
    own.iter().all(|o| contains_whole(&shown, o))
}

/// Whether `hay` holds `needle` with no letter or digit right before or
/// after it: "3" is in "sohbetler 3" but not in "13 mesaj".
fn contains_whole(hay: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    hay.match_indices(needle).any(|(at, _)| {
        !word(hay[..at].chars().next_back()) && !word(hay[at + needle.len()..].chars().next())
    })
}

/// An element described by its role, name and actions alone: no text or
/// states. Such siblings with the same role and actions share one line.
fn plain<Id>(info: &Info<Id>) -> bool {
    let (txt, _) = line_text(info);
    info.states.is_empty() && (txt.is_empty() || txt == short_name(info))
}

/// One line of tree/find output, with its id assigned.
pub enum Printed<'a, Id> {
    Raw(String),
    Node {
        depth: usize,
        rid: u64,
        info: &'a Info<Id>,
    },
}

/// Shortest run of plain sibling leaves printed on one line.
const MIN_RUN: usize = 3;

/// Join printed lines, one space of indent per level. Runs of plain sibling
/// leaves of one role and the same actions (long file lists, menus, rows of
/// check boxes) share a line:
/// `list item ×3: [8] "a" [9] "b" [10] "c"`,
/// `check box ×2 actions=Toggle: [11] "Bold" [12]`.
pub fn format<Id>(items: &[Printed<Id>]) -> String {
    format_lines(items)
        .into_iter()
        .map(|(line, _)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The lines `format` joins, each with the number of `items` it covers.
fn format_lines<Id>(items: &[Printed<Id>]) -> Vec<(String, usize)> {
    // A node is a leaf here when the next line is not deeper.
    let leaf = |i: usize, depth: usize| match items.get(i + 1) {
        Some(Printed::Node { depth: d, .. }) => *d <= depth,
        _ => true,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let (depth, rid, info) = match &items[i] {
            Printed::Raw(s) => {
                out.push((s.clone(), 1));
                i += 1;
                continue;
            }
            Printed::Node { depth, rid, info } => (*depth, *rid, *info),
        };
        let mut j = i;
        while let Some(Printed::Node {
            depth: d,
            info: next,
            ..
        }) = items.get(j)
        {
            if *d != depth
                || next.role != info.role
                || !plain(next)
                || !leaf(j, depth)
                || listed_actions(next) != listed_actions(info)
            {
                break;
            }
            j += 1;
        }
        let indent = " ".repeat(depth);
        if j - i >= MIN_RUN {
            let role = if info.role.is_empty() {
                "?"
            } else {
                &info.role
            };
            let actions = listed_actions(info);
            let actions = if actions.is_empty() {
                String::new()
            } else {
                format!(" actions={}", actions.join(","))
            };
            let members: Vec<String> = items[i..j]
                .iter()
                .map(|it| match it {
                    Printed::Node { rid, info, .. } => match short_name(info) {
                        n if n.is_empty() => format!("[{rid}]"),
                        n => format!("[{rid}] {}", json_str(&n)),
                    },
                    Printed::Raw(_) => unreachable!(),
                })
                .collect();
            out.push((
                format!("{indent}{role} ×{}{actions}: {}", j - i, members.join(" ")),
                j - i,
            ));
            i = j;
        } else {
            out.push((format!("{indent}{}", describe(info, rid)), 1));
            i += 1;
        }
    }
    out
}

/// What `format_capped` printed.
pub struct Capped {
    pub text: String,
    /// Id of the last element printed, where a continuation starts after.
    pub last: Option<u64>,
    /// Elements among `items` left out.
    pub left: usize,
}

/// `format` cut to whole lines of at most `max_chars` characters in all
/// (0: no cap). At least one element line is kept, so paging always moves on.
pub fn format_capped<Id>(items: &[Printed<Id>], max_chars: usize) -> Capped {
    let mut text = String::new();
    let mut chars = 0;
    let mut used = 0;
    let mut nodes = false;
    for (line, n) in format_lines(items) {
        let len = line.chars().count() + usize::from(!text.is_empty());
        if max_chars > 0 && nodes && chars + len > max_chars {
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&line);
        chars += len;
        nodes |= items[used..used + n]
            .iter()
            .any(|it| matches!(it, Printed::Node { .. }));
        used += n;
    }
    let last = items[..used].iter().rev().find_map(|it| match it {
        Printed::Node { rid, .. } => Some(*rid),
        Printed::Raw(_) => None,
    });
    let left = items[used..]
        .iter()
        .filter(|it| matches!(it, Printed::Node { .. }))
        .count();
    Capped { text, last, left }
}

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
struct Walk<'a, Id> {
    cache: &'a Cache<Id>,
    opts: &'a WalkOpts,
    lines: &'a mut Vec<Line<Id>>,
    missing: Vec<Id>,
    /// Lines up to this element's are skipped.
    after: Option<&'a Id>,
    /// Index of the first line after `after`'s, once it was printed.
    start: Option<usize>,
    truncated: bool,
    /// The browser tool bars among the elements printed at the current
    /// level (`browser_chrome`).
    chrome: Vec<ChromeBar<'a, Id>>,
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
    fn remove(&mut self, at: usize, lift: bool) {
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

/// Roles one operates whatever actions the platform lists (AT-SPI, then
/// UI Automation names).
pub const INTERACTIVE_ROLES: [&str; 25] = [
    "push button",
    "button",
    "toggle button",
    "link",
    "page tab",
    "check box",
    "check menu item",
    "radio button",
    "radio menu item",
    "menu item",
    "combo box",
    "entry",
    "password text",
    "spin button",
    "slider",
    "hyperlink",
    "checkbox",
    "radiobutton",
    "combobox",
    "tabitem",
    "menuitem",
    "edit",
    "splitbutton",
    "spinner",
    "listitem",
];

/// States that mark an element one operates.
const INTERACTIVE_STATES: [&str; 5] = ["editable", "checked", "selected", "expanded", "focused"];

/// Whether `tree(interactive=true)` lists the element: it has an action
/// worth listing (implied ones included), an interactive role or state, or
/// the platform marks it selectable, checkable or expandable.
/// A container's implied click (a web page's section or panel with a click
/// handler somewhere inside, the page itself) does not count: nearly every
/// page wrapper has one.
pub fn interactive<Id>(info: &Info<Id>) -> bool {
    let role = info.role.as_str();
    let container = IMPLIED_ACTIONS
        .iter()
        .any(|i| !i.expected && i.roles.contains(&role));
    let acts = if container {
        !listed_actions(info).is_empty()
    } else {
        !shown_actions(info).is_empty()
    };
    acts || info.operable
        || INTERACTIVE_ROLES.contains(&role)
        || info.states.iter().any(|s| INTERACTIVE_STATES.contains(s))
}

/// Name compared for `echoes_only_child`: trimmed, whitespace runs as one
/// space, lower case.
fn norm_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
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
const LABEL_ROLES: [&str; 2] = ["label", "static"];

/// How the walk prints an element.
#[derive(PartialEq)]
enum Shape {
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

fn shape<Id: Clone + Eq + Hash>(cache: &Cache<Id>, info: &Info<Id>, opts: &WalkOpts) -> Shape {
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

/// Role of the frame that holds a browser's page (PAGE_ROLE), next to the
/// tool bars around it.
const PAGE_FRAME_ROLE: &str = "internal frame";
const TOOL_BAR_ROLE: &str = "tool bar";

/// Elements a browser's tool bar walk visits at most (`bar_summary`).
const CHROME_MAX_SEEN: usize = 2000;

/// A browser tool bar collapsed into the chrome line.
struct ChromeBar<'c, Id> {
    id: &'c Id,
    /// The roles it holds, counted: "page tab ×17, button ×9".
    counts: String,
    /// Elements that stay on lines of their own: the selected tab and the
    /// address bar (anything editable).
    kept: Vec<&'c Id>,
    printed: bool,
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
fn browser_chrome<'c, Id: Clone + Eq + Hash>(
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
fn push_chrome<Id: Clone + Eq + Hash>(st: &mut Walk<'_, Id>, depth: usize) -> bool {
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

/// Roles whose name is a window, tab or page title. A title names the page
/// or document as soon as it starts loading, so it would satisfy a query
/// meant for the content (`wait_for "Inbox"` returning on the tab title
/// before the page is there). Elements of these roles match a query only
/// when no other element does, or when `role` names their role. A web
/// page's document is named after the page, as its tab is.
pub const TITLE_ROLES: [&str; 6] = [
    "frame",
    "window",
    "page tab",
    "document web",
    "document frame",
    "document",
];

/// How an element matches a query, best first.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Hit {
    /// The name equals the query (`fold`ed).
    Exact,
    /// The text, not the name, equals the query: below a name that does
    /// (a page's button named "close Kapat" showing "Kapat" against a
    /// button named "Kapat").
    TextExact,
    /// Name or text contains the query; with `role` given, the role too.
    Partial,
    /// Without accents, name or text contain every word of the query, in
    /// any order ("cozum yontemleri" for "Çözüm Yöntemleri"). Counts only
    /// when nothing matches otherwise.
    Loose,
}

/// Text as searches compare it: lower case (Turkish İ and ı as i),
/// whitespace runs (no-break spaces, newlines, the U+FFFC a web container
/// has for each child) as one space, trimmed, invisible characters (soft
/// hyphens, zero-width spaces) dropped, curly quotes as straight ones.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c == EMBEDDED_OBJECT {
            space = true;
            continue;
        }
        if matches!(
            c,
            '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{307}'
        ) {
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        let c = match c {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            c => c,
        };
        for l in c.to_lowercase() {
            match l {
                '\u{307}' => {}
                'ı' => out.push('i'),
                l => out.push(l),
            }
        }
    }
    out
}

/// `fold`ed text without accents: "çözüm" reads "cozum".
fn unaccent(folded: &str) -> String {
    const MAP: [(&str, char); 20] = [
        ("àáâãäåāăą", 'a'),
        ("çćĉċč", 'c'),
        ("ďđ", 'd'),
        ("èéêëēĕėęě", 'e'),
        ("ĝğġģ", 'g'),
        ("ĥħ", 'h'),
        ("ìíîïĩīĭį", 'i'),
        ("ĵ", 'j'),
        ("ķ", 'k'),
        ("ĺļľŀł", 'l'),
        ("ñńņň", 'n'),
        ("òóôõöøōŏő", 'o'),
        ("ŕŗř", 'r'),
        ("śŝşšș", 's'),
        ("ţťŧț", 't'),
        ("ùúûüũūŭůűų", 'u'),
        ("ŵ", 'w'),
        ("ýÿŷ", 'y'),
        ("źżž", 'z'),
        ("ß", 's'),
    ];
    folded
        .chars()
        .map(|c| {
            if c.is_ascii() {
                return c;
            }
            MAP.iter()
                .find(|(from, _)| from.contains(c))
                .map_or(c, |(_, to)| *to)
        })
        .collect()
}

/// A query as the matching compares it.
struct Query {
    /// `fold`ed.
    text: String,
    /// The words of `text`, `unaccent`ed, for `Hit::Loose`.
    words: Vec<String>,
}

impl Query {
    fn new(query: &str) -> Self {
        let text = fold(query);
        let words = unaccent(&text)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        Query { text, words }
    }
}

/// A role name as roles compare: lower case without spaces, `_` and `-`
/// ("Push_Button", "push button" and UIA's "pushbutton" alike).
fn role_key(role: &str) -> impl Iterator<Item = char> + '_ {
    role.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .map(|c| c.to_ascii_lowercase())
}

/// Whether an element of role `actual` passes the `role` filter: "" for
/// any role, else one or more role names separated by `|` (a synonym set,
/// `role_synonyms`), compared as `role_key` does.
pub fn role_matches(actual: &str, role: &str) -> bool {
    role.is_empty() || role.split('|').any(|r| role_key(r).eq(role_key(actual)))
}

/// Whether `actual` is one of `roles`, compared as `role_key` does: UIA's
/// "menuitem" is AT-SPI's "menu item".
pub fn role_in(actual: &str, roles: &[&str]) -> bool {
    roles.iter().any(|r| role_key(r).eq(role_key(actual)))
}

/// Role names models pass (ARIA, HTML, UIA, everyday words) and the
/// AT-SPI and UIA roles they mean, in `role_key` form. A `role` that names
/// nothing is tried again as its set (see `role_synonyms`).
const ROLE_SYNONYMS: &[(&[&str], &[&str])] = &[
    (
        &[
            "row", "tablerow", "datarow", "dataitem", "treerow", "listitem", "treeitem",
        ],
        &["table row", "list item", "tree item", "dataitem"],
    ),
    (
        &["cell", "gridcell", "tablecell", "td", "th", "dataitem"],
        &["table cell", "dataitem", "column header", "row header"],
    ),
    (
        &["columnheader", "rowheader", "headeritem", "header"],
        &[
            "column header",
            "row header",
            "table column header",
            "headeritem",
        ],
    ),
    (
        &["button", "pushbutton", "btn", "togglebutton", "splitbutton"],
        &[
            "push button",
            "button",
            "toggle button",
            "splitbutton",
            "push button menu",
        ],
    ),
    (
        &[
            "textbox",
            "input",
            "entry",
            "field",
            "textfield",
            "textarea",
            "edit",
            "text",
            "searchbox",
            "search",
            "editbox",
            "passwordtext",
            "password",
        ],
        &["entry", "text", "password text", "edit"],
    ),
    (
        &["link", "hyperlink", "a", "anchor"],
        &["link", "hyperlink"],
    ),
    (
        &[
            "checkbox",
            "check",
            "checkmenuitem",
            "menuitemcheckbox",
            "switch",
            "toggle",
        ],
        &["check box", "check menu item", "switch", "toggle button"],
    ),
    (
        &["radio", "radiobutton", "radiomenuitem", "menuitemradio"],
        &["radio button", "radio menu item", "radiobutton"],
    ),
    (
        &["dropdown", "select", "combobox", "combo", "picker"],
        &["combo box", "combobox"],
    ),
    (&["listbox"], &["list box", "list"]),
    (&["tab", "pagetab", "tabitem"], &["page tab", "tabitem"]),
    (
        &["tablist", "pagetablist", "tabs", "tabbar"],
        &["page tab list", "tab"],
    ),
    (
        &["menuitem", "item", "option", "menuentry"],
        &[
            "menu item",
            "check menu item",
            "radio menu item",
            "menuitem",
        ],
    ),
    (
        &["option", "listitem", "item", "treeitem"],
        &["list item", "tree item", "listitem", "treeitem"],
    ),
    (
        &["heading", "h1", "h2", "h3", "h4", "h5", "h6", "title"],
        &["heading"],
    ),
    (
        &["image", "img", "picture", "icon", "graphic"],
        &["image", "icon"],
    ),
    (
        &["spinbutton", "spinner", "number", "spin"],
        &["spin button", "spinner"],
    ),
    (&["slider", "range"], &["slider"]),
    (
        &["dialog", "alertdialog", "modal", "alert"],
        &["dialog", "alert"],
    ),
    (&["window", "frame"], &["frame", "window", "dialog"]),
    (
        &["menu", "popupmenu", "contextmenu"],
        &["menu", "popup menu"],
    ),
    (&["menubar"], &["menu bar"]),
    (&["toolbar"], &["tool bar", "toolbar"]),
    (&["statusbar", "status"], &["status bar", "statusbar"]),
    (
        &["progressbar", "progress"],
        &["progress bar", "progressbar"],
    ),
    (&["scrollbar"], &["scroll bar", "scrollbar"]),
    (
        &["label", "statictext", "static"],
        &["label", "static", "text"],
    ),
    (&["paragraph", "p"], &["paragraph"]),
    (
        &[
            "document",
            "page",
            "webpage",
            "documentweb",
            "web",
            "article",
        ],
        &["document web", "document frame", "document", "article"],
    ),
    (&["list", "ul", "ol"], &["list", "list box"]),
    (&["tree", "treeview", "treegrid"], &["tree", "tree table"]),
    (
        &["table", "grid", "datagrid", "treetable"],
        &["table", "tree table", "datagrid"],
    ),
    (
        &["group", "section", "region", "panel", "pane", "grouping"],
        &["section", "panel", "grouping", "group", "pane"],
    ),
    (&["terminal", "console"], &["terminal"]),
];

/// The roles `role` stands for besides itself, as a `role_matches` filter
/// (`a|b|c`); None when it stands for none. Tried when nothing of `role`
/// itself matches: "row" finds a "table row", "list item" or "tree item",
/// "textbox" an "entry" or "text".
pub fn role_synonyms(role: &str) -> Option<String> {
    let key: String = role_key(role.trim()).collect();
    if key.is_empty() {
        return None;
    }
    let mut out: Vec<&str> = Vec::new();
    for (keys, roles) in ROLE_SYNONYMS {
        if keys.contains(&key.as_str()) {
            for r in *roles {
                if !out.contains(r) && !role_key(r).eq(key.chars()) {
                    out.push(r);
                }
            }
        }
    }
    (!out.is_empty()).then(|| out.join("|"))
}

/// Run `f` with the `role` filter, and when it finds nothing (`found`
/// false) with `role_synonyms(role)`. Also the filter the result came
/// from when it was the synonyms (for the "matched as" note). `f` errs
/// with the nodes it still needs (as `find` and `locate_all` do).
pub fn with_role_synonyms<T, Id>(
    role: &str,
    found: impl Fn(&T) -> bool,
    mut f: impl FnMut(&str) -> Result<T, Vec<Id>>,
) -> Result<(T, bool), Vec<Id>> {
    let first = f(role)?;
    if found(&first) {
        return Ok((first, false));
    }
    match role_synonyms(role) {
        Some(set) => {
            let again = f(&set)?;
            let by_synonym = found(&again);
            Ok((if by_synonym { again } else { first }, by_synonym))
        }
        None => Ok((first, false)),
    }
}

/// "; role 'row' matched as 'table row'" when a match came through the
/// synonyms of `role` (`roles`: the roles of the elements picked, in
/// order), else "".
pub fn synonym_note(role: &str, by_synonym: bool, roles: &[&str]) -> String {
    if !by_synonym {
        return String::new();
    }
    let mut seen: Vec<&str> = Vec::new();
    for r in roles {
        if !seen.contains(r) {
            seen.push(r);
        }
    }
    let list: Vec<String> = seen.iter().map(|r| format!("'{r}'")).collect();
    format!("role '{}' matched as {}", role.trim(), list.join(", "))
}

/// Whether `info` matches query `q` and the `role` filter (`role_matches`).
/// The role name is searched only when `role` is given: otherwise a short
/// query ("a") would match every frame, panel and alert.
fn matches<Id>(info: &Info<Id>, q: &Query, role: &str) -> Option<Hit> {
    if !role_matches(&info.role, role) {
        return None;
    }
    let name = fold(&info.name);
    if name == q.text {
        return Some(Hit::Exact);
    }
    // A button showing "+" as its text, named "Artır": exact too. Not a
    // field holding the query: after typing "Ara" into a search box, the
    // button named "Ara" is still the one meant.
    let text = fold(&text_preview(info, FIND_TEXT_LIMIT));
    if !q.text.is_empty() && text == q.text && !editable(info) {
        return Some(Hit::TextExact);
    }
    let mut hay = name;
    hay.push(' ');
    hay.push_str(&text);
    if !role.is_empty() {
        hay.push(' ');
        hay.push_str(&info.role);
    }
    if hay.contains(&q.text) {
        return Some(Hit::Partial);
    }
    let hay = unaccent(&hay);
    (!q.words.is_empty() && q.words.iter().all(|w| hay.contains(w.as_str()))).then_some(Hit::Loose)
}

/// How well `label` (a field's label, placeholder or description) names
/// `query`, as `matches` compares a name: 0 equal, 1 containing it, 2 all
/// its words without accents; None when it does not.
pub fn label_rank(label: &str, query: &str) -> Option<u8> {
    let q = Query::new(query);
    if q.text.is_empty() {
        return None;
    }
    let label = fold(label);
    if label == q.text {
        Some(0)
    } else if label.contains(&q.text) {
        Some(1)
    } else {
        let label = unaccent(&label);
        (!q.words.is_empty() && q.words.iter().all(|w| label.contains(w.as_str()))).then_some(2)
    }
}

/// A window, tab or page title, which ranks below every other element.
fn is_title<Id>(info: &Info<Id>, role: &str) -> bool {
    role.is_empty() && TITLE_ROLES.contains(&info.role.as_str())
}

/// Rank of a match, lower first: exact (by name, then by text) and
/// partial matches of other elements, then of titles, then loose ones
/// (other elements first).
fn rank(hit: Hit, title: bool) -> u8 {
    match (hit, title) {
        (Hit::Exact, false) => 0,
        (Hit::TextExact, false) => 1,
        (Hit::Partial, false) => 2,
        (Hit::Exact, true) => 3,
        (Hit::TextExact, true) => 4,
        (Hit::Partial, true) => 5,
        (Hit::Loose, false) => LOOSE_RANK,
        (Hit::Loose, true) => LOOSE_RANK + 1,
    }
}

/// The rank of a loose match (`rank`): those count only without others.
const LOOSE_RANK: u8 = 6;

/// Number of ranks `rank` gives.
const RANKS: usize = LOOSE_RANK as usize + 2;

/// Python `find`: depth-first, hidden subtrees skipped, case-insensitive
/// substring match over name and text (and role, when `role` is given).
/// Window and tab titles come after all other hits; loose matches
/// (`Hit::Loose`) only when there is nothing else.
pub fn find<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    query: &str,
    role: &str,
    max_results: usize,
) -> Result<Vec<Id>, Vec<Id>> {
    let q = Query::new(query);
    // Hits by rank: exact or partial ones, titles, loose ones, loose titles;
    // each with the index of its root and where it sits (as `locate_all`).
    let mut tiers: [Vec<(Id, usize, u8)>; 4] = Default::default();
    let mut missing = Vec::new();
    // Per root: it shows a tab strip outside its pages (a browser).
    let mut tabbed = vec![false; roots.len()];
    let chrome = |tabbed: &[bool], w: usize, at: u8| tabbed[w] && at & (IN_PAGE | IN_DIALOG) == 0;
    // Exact or partial matches outside a browser's chrome so far.
    let mut firsts = 0;
    // None is the synthetic root whose children are `roots`.
    let mut stack: Vec<(Option<&Id>, usize, u8)> = vec![(None, 0, 0)];
    let mut seen = 0;
    while let Some((node, w, at)) = stack.pop() {
        if firsts >= max_results || seen >= FIND_MAX_SEEN {
            break;
        }
        seen += 1;
        let tier_of = |info: &Info<Id>| {
            matches(info, &q, role).map(|hit| match rank(hit, is_title(info, role)) {
                0..=2 => 0,
                3..=5 => 1,
                r => (r - LOOSE_RANK) as usize + 2,
            })
        };
        let (kids, parent_tier): (&[Id], _) = match node {
            None => (roots, None),
            Some(o) => (&cache[o].children, tier_of(&cache[o])),
        };
        let mut below = at & (IN_PAGE | IN_DIALOG);
        if let Some(o) = node {
            let info = &cache[o];
            if info.role == TAB_STRIP_ROLE && at & IN_PAGE == 0 {
                tabbed[w] = true;
            }
            if info.role == PAGE_ROLE {
                below |= IN_PAGE;
            }
            if is_dialog(info) && *o != roots[w] {
                below |= IN_DIALOG;
            }
        }
        let kids: Vec<_> = get(cache, kids, &mut missing)
            .into_iter()
            .filter(|(_, i)| i.showing)
            .collect();
        let infos: Vec<&Info<Id>> = kids.iter().map(|k| k.1).collect();
        let parent_role = node.map_or("", |o| cache[o].role.as_str());
        let own = window_buttons(parent_role, &infos);
        for ((c, info), own) in kids.into_iter().zip(own).rev() {
            let w = match node {
                None => roots.iter().position(|r| r == c).unwrap_or(0),
                Some(_) => w,
            };
            let mut bits = below;
            if own {
                bits |= WINDOW_BUTTON;
            }
            if parent_role != "page tab" && button_named(info, &WINDOW_BUTTON_NAMES[..2]) {
                bits |= CLOSE_NAMED;
            }
            stack.push((Some(c), w, bits));
            if let Some(tier) = tier_of(info) {
                // A text leaf repeating its parent, which is listed as
                // high: the parent's line says it all.
                let echo = parent_tier.is_some_and(|t| t <= tier)
                    && info.children.is_empty()
                    && node.is_some_and(|o| echoes_parent(info, &cache[o]));
                if !echo {
                    if tier == 0 && !chrome(&tabbed, w, bits) {
                        firsts += 1;
                    }
                    tiers[tier].push((c.clone(), w, bits));
                }
            }
        }
    }
    // A browser's page before its chrome, the window's own buttons last.
    for tier in &mut tiers {
        tier.sort_by_key(|&(_, w, at)| {
            let own = at & WINDOW_BUTTON != 0 || (at & CLOSE_NAMED != 0 && chrome(&tabbed, w, at));
            (own, chrome(&tabbed, w, at))
        });
    }
    let [hits, titles, loose, loose_titles] = tiers.map(|t| t.into_iter().map(|h| h.0));
    let mut hits: Vec<Id> = hits.take(max_results).collect();
    let room = max_results.saturating_sub(hits.len());
    hits.extend(titles.take(room));
    if hits.is_empty() {
        hits.extend(loose.chain(loose_titles).take(max_results));
    }
    done(hits, missing)
}

/// The visible children of a node (or the visible `roots`), reversed so
/// that popping a stack visits them in document order.
fn push_showing<'a, Id: Clone + Eq + Hash>(
    cache: &'a Cache<Id>,
    ids: &'a [Id],
    stack: &mut Vec<&'a Id>,
    missing: &mut Vec<Id>,
) {
    stack.extend(
        get(cache, ids, missing)
            .into_iter()
            .filter(|(_, i)| i.showing)
            .map(|(c, _)| c)
            .rev(),
    );
}

/// Roles of a window that is a dialog: its elements beat those of the
/// app's other windows (see `locate_all`).
const DIALOG_ROLES: [&str; 4] = ["dialog", "alert", "file chooser", "color chooser"];

/// Whether `info` is a field one types into: its text is what it holds,
/// not a label.
fn editable<Id>(info: &Info<Id>) -> bool {
    info.states.contains(&"editable")
        || ["entry", "password text", "edit"].contains(&info.role.as_str())
}

/// Whether `info` is a dialog window (DIALOG_ROLES).
pub fn is_dialog<Id>(info: &Info<Id>) -> bool {
    DIALOG_ROLES.contains(&info.role.as_str())
}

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

/// Roles of a browser's page, whose elements beat the browser's own
/// (`locate_all`), and of the tab strip that marks a window as a browser's.
/// AT-SPI names only: UIA calls an office document and a ribbon the same
/// as a page and a tab strip.
const PAGE_ROLE: &str = "document web";
const TAB_STRIP_ROLE: &str = "page tab list";

/// Where a match sits (`locate_all`): bits of these.
const IN_PAGE: u8 = 1;
const IN_DIALOG: u8 = 2;
/// One of a window's own buttons (`window_buttons`).
const WINDOW_BUTTON: u8 = 4;
/// A button named like a window's close button, not in a tab: one of the
/// window's own when it sits in a browser's chrome (Firefox draws its
/// title bar's buttons beside the tab strip, often only "Close").
const CLOSE_NAMED: u8 = 8;

/// Names of a window's own buttons (close, minimize, maximize, restore)
/// as KWin, GTK, Firefox and Windows give them, in English and Turkish;
/// the close button's first.
const WINDOW_BUTTON_NAMES: [&str; 17] = [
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
fn button_named<Id>(info: &Info<Id>, names: &[&str]) -> bool {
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
fn window_buttons<Id>(parent_role: &str, kids: &[&Info<Id>]) -> Vec<bool> {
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

/// Elements of `roots` that match `query` (and `role`) but are not
/// showing: scrolled out of view. Depth-first in document order over
/// what is in `cache` (nodes not fetched are skipped), best rank first.
pub fn find_offscreen<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    query: &str,
    role: &str,
    max_results: usize,
) -> Vec<Id> {
    let q = Query::new(query);
    let mut hits: Vec<(u8, usize, &Id)> = Vec::new();
    let mut stack: Vec<&Id> = roots.iter().rev().collect();
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let Some(info) = cache.get(id) else { continue };
        if !info.showing
            && let Some(hit) = matches(info, &q, role)
        {
            hits.push((rank(hit, is_title(info, role)), hits.len(), id));
        }
        stack.extend(info.children.iter().rev());
    }
    // Loose matches only when there is nothing better.
    let best = hits.iter().map(|h| h.0.min(LOOSE_RANK)).min();
    hits.retain(|h| Some(h.0.min(LOOSE_RANK)) == best);
    hits.sort_by_key(|h| (h.0, h.1));
    hits.into_iter()
        .take(max_results)
        .map(|(_, _, id)| id.clone())
        .collect()
}

/// The showing documents (DOCUMENT_ROLES) below `roots`, among the nodes
/// in `cache`.
pub fn showing_documents<Id: Clone + Eq + Hash>(cache: &Cache<Id>, roots: &[Id]) -> Vec<Id> {
    let mut out = Vec::new();
    let mut stack: Vec<&Id> = roots.iter().rev().collect();
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let Some(info) = cache.get(id) else { continue };
        if !info.showing {
            continue;
        }
        if DOCUMENT_ROLES.contains(&info.role.as_str()) {
            out.push(id.clone());
            continue;
        }
        stack.extend(info.children.iter().rev());
    }
    out
}

/// Similarity of two words, 0 to 1: one minus their edit distance over the
/// longer length.
fn word_similarity(a: &str, b: &str) -> f32 {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let longest = a.len().max(b.len());
    if longest == 0 {
        return 1.0;
    }
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let next = (diag + usize::from(ca != cb))
                .min(row[j] + 1)
                .min(row[j + 1] + 1);
            diag = row[j + 1];
            row[j + 1] = next;
        }
    }
    1.0 - row[b.len()] as f32 / longest as f32
}

/// How close `hay` (`fold`ed and `unaccent`ed) comes to the query words:
/// the mean over the words of the best similarity to a word of `hay`.
fn closeness(words: &[String], hay: &str) -> f32 {
    if words.is_empty() {
        return 0.0;
    }
    let hay: Vec<&str> = hay.split(' ').filter(|w| w.chars().count() > 1).collect();
    let total: f32 = words
        .iter()
        .map(|w| {
            hay.iter()
                .map(|h| word_similarity(w, h))
                .fold(0.0, f32::max)
        })
        .sum();
    total / words.len() as f32
}

/// Characters of an unnamed element's text `closest` compares.
const CLOSEST_TEXT: usize = 200;

/// Lowest `closeness` worth suggesting: one typo in a five-letter word.
const CLOSE_ENOUGH: f32 = 0.6;

/// For a query nothing matches: the visible elements whose name (or text,
/// for elements without one) comes closest, best first, at most `n`.
/// `role` is not applied, so an element of another role than the one asked
/// for is offered too. Window, tab and page titles are left out.
pub fn closest<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    query: &str,
    n: usize,
) -> Vec<Id> {
    let words = Query::new(query).words;
    let mut scored: Vec<(f32, usize, &Id)> = Vec::new();
    let mut stack: Vec<&Id> = Vec::new();
    let mut missing = Vec::new();
    push_showing(cache, roots, &mut stack, &mut missing);
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let info = &cache[id];
        push_showing(cache, &info.children, &mut stack, &mut missing);
        if is_title(info, "") {
            continue;
        }
        let label = if info.name.trim().is_empty() {
            text_preview(info, CLOSEST_TEXT)
        } else {
            info.name.clone()
        };
        let score = closeness(&words, &unaccent(&fold(&label)));
        if score >= CLOSE_ENOUGH {
            scored.push((score, scored.len(), id));
        }
    }
    scored.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));
    scored
        .into_iter()
        .take(n)
        .map(|(_, _, id)| id.clone())
        .collect()
}

/// A hash of the visible elements below `roots` (role, name, states,
/// text), in document order, for telling whether a window changed. Nodes
/// not fetched are left out.
pub fn fingerprint<Id: Clone + Eq + Hash>(cache: &Cache<Id>, roots: &[Id]) -> u64 {
    hash_showing(cache, roots, false).0
}

/// Roles whose content changes on its own, not because a page is still
/// building: live regions (a log, a ticker, a status line), media,
/// progress and clocks.
pub const RESTLESS_ROLES: [&str; 8] = [
    "log",
    "marquee",
    "timer",
    "status bar",
    "progress bar",
    "animation",
    "video",
    "audio",
];

/// `fingerprint` without what changes on its own: the subtrees of
/// `RESTLESS_ROLES` are left out, and each run of digits in names and text
/// counts as one digit (a clock, a counter, "3 s ago"), so a page whose
/// only changes are those hashes the same. Err: the hash, and the elements
/// it would read that `cache` lacks.
pub fn steady_fingerprint<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
) -> Result<u64, (u64, Vec<Id>)> {
    match hash_showing(cache, roots, true) {
        (h, missing) if missing.is_empty() => Ok(h),
        out => Err(out),
    }
}

/// `s` with each run of digits as a single "0".
fn digits_folded(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut digit = false;
    for c in s.chars() {
        let d = c.is_ascii_digit();
        if !(d && digit) {
            out.push(if d { '0' } else { c });
        }
        digit = d;
    }
    out
}

/// The hash, and the elements it would have read that `cache` lacks.
fn hash_showing<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    steady: bool,
) -> (u64, Vec<Id>) {
    use std::hash::Hasher;
    let mut h = std::collections::hash_map::DefaultHasher::new();
    let mut stack: Vec<&Id> = roots.iter().rev().collect();
    let mut seen = 0;
    let mut missing = Vec::new();
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let Some(info) = cache.get(id) else {
            missing.push(id.clone());
            continue;
        };
        if !info.showing {
            continue;
        }
        if steady {
            if RESTLESS_ROLES.contains(&info.role.as_str()) {
                // Where it is still counts: one coming or going changes the page.
                info.role.hash(&mut h);
                continue;
            }
            let text = info.text.as_deref().map(digits_folded);
            (&info.role, digits_folded(&info.name), &info.states, text).hash(&mut h);
        } else {
            (&info.role, &info.name, &info.states, &info.text).hash(&mut h);
        }
        // Where a subtree ends, so moving a node changes the hash.
        info.children.len().hash(&mut h);
        stack.extend(info.children.iter().rev());
    }
    (h.finish(), missing)
}

/// Roles of the page or document inside an app window: a browser tab's web
/// page, an office document.
pub const DOCUMENT_ROLES: [&str; 3] = ["document web", "document frame", "document"];

/// The first visible element whose role is one of `roles`, depth-first in
/// document order. Ok(None) when there is none.
pub fn first_with_role<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
    roles: &[&str],
) -> Result<Option<Id>, Vec<Id>> {
    let mut missing = Vec::new();
    let mut stack: Vec<&Id> = Vec::new();
    push_showing(cache, roots, &mut stack, &mut missing);
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let info = &cache[id];
        if roles.contains(&info.role.as_str()) {
            return done(Some(id.clone()), missing);
        }
        push_showing(cache, &info.children, &mut stack, &mut missing);
    }
    done(None, missing)
}

/// The window of `windows` a capture titled `caption` shows (`front`: the
/// capture is of the window in front).
pub fn window_titled<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    windows: &[Id],
    caption: &str,
    front: bool,
) -> Option<Id> {
    let shown: Vec<(&Id, &Info<Id>)> = windows
        .iter()
        .filter_map(|w| cache.get(w).map(|i| (w, i)))
        .filter(|(_, i)| i.showing)
        .collect();
    pick_window(&shown, caption, front)
}

/// Of an app's shown windows, the one a capture titled `caption` shows:
/// in front, its active window (unless another has that title); behind,
/// the one of that title (else the only one) that is not active. None
/// when that is not one window: two of the same title, say, where one's
/// element boxes would be placed on the other's pixels.
pub fn pick_window<Id: Clone>(
    shown: &[(&Id, &Info<Id>)],
    caption: &str,
    front: bool,
) -> Option<Id> {
    let caption = caption.trim();
    let active = |i: &Info<Id>| i.states.contains(&"active");
    let by_name = |exact: bool| -> Vec<usize> {
        (0..shown.len())
            .filter(|&k| {
                let name = shown[k].1.name.trim();
                !name.is_empty()
                    && if exact {
                        name == caption
                    } else {
                        caption.starts_with(name)
                    }
            })
            .collect()
    };
    let mut named = by_name(true);
    if named.is_empty() {
        named = by_name(false);
    }
    let only = |v: Vec<usize>| (v.len() == 1).then(|| shown[v[0]].0.clone());
    match front {
        true => match (0..shown.len()).find(|&k| active(shown[k].1)) {
            Some(k) => (named.is_empty() || named.contains(&k)).then(|| shown[k].0.clone()),
            None if named.is_empty() => only((0..shown.len()).collect()),
            None => only(named),
        },
        false if named.is_empty() => {
            only((0..shown.len()).filter(|&k| !active(shown[k].1)).collect())
                .filter(|_| shown.len() == 1)
        }
        false => only(named.into_iter().filter(|&k| !active(shown[k].1)).collect()),
    }
}

/// The visible interactive elements below `root` (as `tree(interactive=true)`
/// lists them; title roles aside: a browser's dozens of tabs would crowd
/// out the page and its toolbar, and find names them) in document order,
/// each with whether it lies in a document (a web page). Stops after
/// `max_seen` nodes; what is missing then is not asked for.
pub fn mark_candidates<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    root: &Id,
    max_seen: usize,
) -> Result<Vec<(Id, bool)>, Vec<Id>> {
    let mut missing = Vec::new();
    let mut out = Vec::new();
    let Some(info) = cache.get(root) else {
        return Err(vec![root.clone()]);
    };
    // (node, in a document); the stack pops in document order.
    let mut stack: Vec<(&Id, bool)> = Vec::new();
    fn push<'a, Id: Clone + Eq + Hash>(
        cache: &'a Cache<Id>,
        kids: &'a [Id],
        doc: bool,
        stack: &mut Vec<(&'a Id, bool)>,
        missing: &mut Vec<Id>,
    ) {
        let mut ids = Vec::new();
        push_showing(cache, kids, &mut ids, missing);
        stack.extend(ids.into_iter().map(|c| (c, doc)));
    }
    push(cache, &info.children, false, &mut stack, &mut missing);
    let mut seen = 0;
    while let Some((id, doc)) = stack.pop() {
        seen += 1;
        if seen > max_seen {
            return Ok(out);
        }
        let info = &cache[id];
        let doc = doc || DOCUMENT_ROLES.contains(&info.role.as_str());
        if !TITLE_ROLES.contains(&info.role.as_str()) && interactive(info) {
            out.push((id.clone(), doc));
        }
        push(cache, &info.children, doc, &mut stack, &mut missing);
    }
    done(out, missing)
}

/// Roles whose content starts on a line of its own in `container_text`.
const BLOCK_ROLES: [&str; 30] = [
    "paragraph",
    "heading",
    "section",
    "article",
    "block quote",
    "landmark",
    "form",
    "list",
    "list item",
    "description list",
    "description term",
    "description value",
    "table",
    "table row",
    "caption",
    "header",
    "footer",
    "document web",
    "document frame",
    "internal frame",
    "dialog",
    "alert",
    "panel",
    "grouping",
    "tool bar",
    "page tab list",
    "page tab panel",
    "separator",
    "figure",
    "math",
];

/// Whether `container_text` should read `text` (from `full_text`) through
/// the children: a web container's own text has U+FFFC where each child
/// element goes, so a page reads as "￼".
pub fn has_embedded_objects(text: &str) -> bool {
    text.contains(EMBEDDED_OBJECT)
}

/// The text of `root` and its descendants in reading order, at most `limit`
/// characters: each U+FFFC in an element's text is replaced by the text of
/// the child it stands for (children in order), block elements (paragraphs,
/// headings, list items, sections) on lines of their own. An element without
/// text reads as its children, or as its name when it has none (an image's
/// alt text). Nodes need their text read with a limit of at least `limit`.
pub fn container_text<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    root: &Id,
    limit: usize,
) -> Result<String, Vec<Id>> {
    let mut out = String::new();
    let mut missing = Vec::new();
    let mut seen = 0;
    // Reading stops past twice the limit: tidying below drops blank runs,
    // and a text cut at the limit must still be seen to go on.
    let stop = limit.saturating_mul(2);
    match cache.get(root) {
        Some(info) => read_into(cache, info, stop, &mut out, &mut missing, &mut seen),
        None => missing.push(root.clone()),
    }
    // Tidy: no blank runs, no spaces at line ends, no empty lines.
    let text = out
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    done(first_chars(text.trim_start(), limit), missing)
}

fn new_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn read_into<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    info: &Info<Id>,
    limit: usize,
    out: &mut String,
    missing: &mut Vec<Id>,
    seen: &mut usize,
) {
    *seen += 1;
    if *seen > FIND_MAX_SEEN || (out.len() > limit && out.chars().count() > limit) {
        return;
    }
    // A password field in a form reads as nothing.
    if is_protected_role(&info.role) {
        return;
    }
    let mut kids = info.children.iter();
    // A child goes inline unless its role is a block; between two inline
    // children with nothing in between, a space.
    let mut child = |out: &mut String, id: &Id, after_child: bool| match cache.get(id) {
        Some(k) => {
            let block = BLOCK_ROLES.contains(&k.role.as_str());
            if block {
                new_line(out);
            } else if after_child && !out.ends_with(char::is_whitespace) {
                out.push(' ');
            }
            read_into(cache, k, limit, out, missing, seen);
            if block {
                new_line(out);
            }
        }
        None => missing.push(id.clone()),
    };
    match info.text.as_deref() {
        Some(text) if !text.is_empty() => {
            // Chromium writes its text leaves' words into the parent's text
            // and gives only the other children a U+FFFC; Firefox gives
            // every child one. A text leaf whose words the text already
            // holds is not read again, and takes no U+FFFC while there are
            // fewer of them than children (a row's name, avatar and time
            // read "Arda ￼03:05": the U+FFFC is the avatar's).
            let folded = fold(text);
            let given = |id: &Id| {
                cache.get(id).is_some_and(|k| {
                    k.children.is_empty() && LABEL_ROLES.contains(&k.role.as_str()) && {
                        let own = fold(k.text.as_deref().unwrap_or(&k.name));
                        !own.is_empty() && folded.contains(&own)
                    }
                })
            };
            let inline =
                text.chars().filter(|&c| c == EMBEDDED_OBJECT).count() < info.children.len();
            // An object read as its name (an image's alt text) is a word of
            // its own, even where the text has no space around it.
            let name_only = |id: &Id| {
                cache.get(id).is_some_and(|k| {
                    k.children.is_empty() && k.text.as_deref().is_none_or(str::is_empty)
                })
            };
            let word_end = |out: &String| out.ends_with(char::is_alphanumeric);
            let (mut after_child, mut pad) = (false, false);
            for ch in text.chars() {
                if ch == EMBEDDED_OBJECT {
                    if let Some(id) = kids.by_ref().find(|id| !(inline && given(id))) {
                        pad = name_only(id);
                        if pad && word_end(out) {
                            out.push(' ');
                        }
                        child(out, id, after_child);
                    }
                    after_child = true;
                } else {
                    if pad && ch.is_alphanumeric() && word_end(out) {
                        out.push(' ');
                    }
                    out.push(ch);
                    (after_child, pad) = (false, false);
                }
            }
            // Children the text did not place: it was cut at the limit, or
            // (Chromium) it holds their words itself.
            for id in kids {
                if !given(id) {
                    child(out, id, true);
                }
            }
        }
        _ if info.children.is_empty() => out.push_str(info.name.trim()),
        _ => {
            for id in kids {
                child(out, id, true);
            }
        }
    }
}

/// Python `repr()` of a str, for window titles in `apps`.
pub fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

// ---------------------------------------------------------------- menus

/// Roles of a menu entry. A named "menu" is a submenu entry (GTK, Firefox);
/// an unnamed one only holds entries.
pub const MENU_ITEM_ROLES: [&str; 5] = [
    "menu item",
    "menu",
    "check menu item",
    "radio menu item",
    "tearoff menu item",
];

/// Roles that only hold menu entries: the popup under a Qt or Firefox
/// entry, and unnamed menus or fillers.
const MENU_HOLDER_ROLES: [&str; 4] = ["popup menu", "menu", "filler", "panel"];

/// Where `menu_bars` does not look (nor fetch below): menus, documents and
/// big views, none of which holds an app's menu bar.
pub const MENU_BAR_STOP: [&str; 12] = [
    "menu bar",
    "menu",
    "popup menu",
    "document web",
    "document frame",
    "document",
    "list",
    "table",
    "tree table",
    "tree",
    "terminal",
    "text",
];

/// The menu bars below `roots` (hidden ones too: Dolphin and Kate keep
/// theirs in the tree when the hamburger menu replaces it), in document
/// order, the showing ones first. Children of MENU_BAR_STOP roles are not
/// visited.
pub fn menu_bars<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    roots: &[Id],
) -> Result<Vec<Id>, Vec<Id>> {
    let mut missing = Vec::new();
    let mut stack: Vec<&Id> = get(cache, roots, &mut missing)
        .into_iter()
        .map(|(c, _)| c)
        .rev()
        .collect();
    let mut found = Vec::new();
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let info = &cache[id];
        if role_in(&info.role, &["menu bar"]) {
            found.push(id.clone());
        }
        if role_in(&info.role, &MENU_BAR_STOP) {
            continue;
        }
        stack.extend(
            get(cache, &info.children, &mut missing)
                .into_iter()
                .map(|(c, _)| c)
                .rev(),
        );
    }
    found.sort_by_key(|id| !cache[id].showing);
    done(found, missing)
}

/// The entries of a menu bar or submenu entry `node`: its children of the
/// MENU_ITEM_ROLES with a name, looking through holders (a Qt entry's popup
/// menu); separators and the like are left out.
pub fn menu_items<Id: Clone + Eq + Hash>(cache: &Cache<Id>, node: &Id) -> Result<Vec<Id>, Vec<Id>> {
    let mut missing = Vec::new();
    let mut items = Vec::new();
    let Some(info) = cache.get(node) else {
        return Err(vec![node.clone()]);
    };
    let mut stack: Vec<&Id> = get(cache, &info.children, &mut missing)
        .into_iter()
        .map(|(c, _)| c)
        .rev()
        .collect();
    while let Some(id) = stack.pop() {
        let info = &cache[id];
        let role = info.role.as_str();
        if role_in(role, &MENU_ITEM_ROLES) && !info.name.trim().is_empty() {
            items.push(id.clone());
        } else if role_in(role, &MENU_HOLDER_ROLES) {
            stack.extend(
                get(cache, &info.children, &mut missing)
                    .into_iter()
                    .map(|(c, _)| c)
                    .rev(),
            );
        }
    }
    done(items, missing)
}

/// Whether a menu entry opens a submenu rather than doing something: a
/// named "menu" (GTK, Firefox), an entry with a popup below it, Qt's
/// "Show Menu" action or UIA's "expand" (a leaf entry has none).
pub fn is_submenu<Id: Clone + Eq + Hash>(cache: &Cache<Id>, info: &Info<Id>) -> bool {
    info.role == "menu"
        || info
            .actions
            .iter()
            .any(|a| a.eq_ignore_ascii_case("show menu") || a.eq_ignore_ascii_case("expand"))
        || info
            .children
            .iter()
            .filter_map(|c| cache.get(c))
            .any(|c| role_in(&c.role, &["popup menu", "menu"]))
}

/// Whether `node` is `root` or below it in `cache`: a menu holding the
/// entry that opened a submenu is not that submenu.
pub fn holds<Id: Clone + Eq + Hash>(cache: &Cache<Id>, root: &Id, node: &Id) -> bool {
    let mut stack = vec![root];
    let mut seen = 0;
    while let Some(id) = stack.pop() {
        if id == node {
            return true;
        }
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        if let Some(info) = cache.get(id) {
            stack.extend(info.children.iter());
        }
    }
    false
}

/// A menu label as compared: without accelerator markers (`&`, `_`; doubled
/// ones stand for the character), a shortcut after a tab, or trailing
/// ellipses; case and Turkish dotted/dotless i folded, spaces collapsed.
pub fn menu_norm(label: &str) -> String {
    let label = label.split('\t').next().unwrap_or("");
    let mut out = String::new();
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '&' || c == '_' {
            if chars.peek() == Some(&c) {
                out.push(c);
                chars.next();
            }
            continue;
        }
        out.push(c);
    }
    let mut s = out.trim().to_string();
    loop {
        let t = s
            .trim_end_matches('…')
            .trim_end_matches("...")
            .trim_end()
            .to_string();
        if t == s {
            break;
        }
        s = t;
    }
    let folded: String = s
        .chars()
        .flat_map(char::to_lowercase)
        .filter(|c| *c != '\u{307}')
        .map(|c| if c == 'ı' { 'i' } else { c })
        .collect();
    folded.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The entry of `items` that `want` names: the first whose label equals it
/// (see `menu_norm`), else the only one containing it. Err lists the labels
/// to choose from.
pub fn pick_menu_item<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    items: &[Id],
    want: &str,
) -> Result<Id, String> {
    let w = menu_norm(want);
    let label = |id: &Id| menu_norm(&cache[id].name);
    if let Some(id) = items.iter().find(|id| label(id) == w) {
        return Ok(id.clone());
    }
    let partial: Vec<&Id> = items
        .iter()
        .filter(|id| !w.is_empty() && label(id).contains(&w))
        .collect();
    if let [one] = partial.as_slice() {
        return Ok((*one).clone());
    }
    let names = |ids: &mut dyn Iterator<Item = &Id>| {
        ids.map(|id| json_str(cache[id].name.trim()))
            .collect::<Vec<_>>()
            .join(", ")
    };
    if partial.is_empty() {
        Err(format!(
            "no entry {} here; there are: {}",
            json_str(want),
            names(&mut items.iter())
        ))
    } else {
        Err(format!(
            "{} matches several entries: {}",
            json_str(want),
            names(&mut partial.into_iter())
        ))
    }
}

/// The entry whose toolkit object name `want` names, for a path written in
/// another language than the UI: KDE names its standard actions in English
/// (`file`, `file_save_as`, `edit_copy`, `options_configure`). `ids` pairs
/// each entry with its object id (dot-separated); `want` as a slug
/// ("Save As…" → `save_as`) must equal the id's last part or end it after
/// an underscore. None unless exactly one entry fits.
pub fn pick_by_object_name<Id: Clone>(ids: &[(Id, String)], want: &str) -> Option<Id> {
    let slug: String = menu_norm(want)
        .chars()
        .map(|c| if c.is_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    if slug.is_empty() || !slug.is_ascii() {
        return None;
    }
    let fits: Vec<&Id> = ids
        .iter()
        .filter(|(_, oid)| {
            let last = oid.rsplit('.').next().unwrap_or("").to_lowercase();
            last == slug || last.ends_with(&format!("_{slug}"))
        })
        .map(|(id, _)| id)
        .collect();
    match fits.as_slice() {
        [one] => Some((*one).clone()),
        _ => None,
    }
}

/// A menu `path`: a list of labels, or one string split at `>`; empty for
/// none.
pub fn menu_path(path: Option<&Json>) -> Result<Vec<String>, String> {
    let bad =
        || "path must be a list of menu labels or one string like \"File > Save As\"".to_string();
    match path {
        None | Some(Json::Null) => Ok(Vec::new()),
        Some(Json::String(s)) => Ok(s
            .split('>')
            .map(str::trim)
            .filter(|p| !p.is_empty())
            .map(str::to_string)
            .collect()),
        Some(Json::Array(list)) => list
            .iter()
            .map(|v| {
                v.as_str()
                    .map(str::trim)
                    .filter(|p| !p.is_empty())
                    .map(str::to_string)
                    .ok_or_else(bad)
            })
            .collect(),
        Some(_) => Err(bad()),
    }
}

// ---------------------------------------------------------------- surfaces

/// What an input opened that the reply lists with its entries: a menu or
/// popup menu, a combo box's list, or a dialog or alert.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Surface {
    Menu,
    List,
    Dialog,
}

/// Roles of a list that is a surface only when a combo box holds it.
pub const SURFACE_LIST_ROLES: [&str; 2] = ["list", "list box"];

/// The kind of surface an element of `role` is, if any. A list only
/// counts under a combo box: the caller checks its parent.
pub fn surface_kind(role: &str) -> Option<Surface> {
    match role {
        r if role_in(r, &["menu", "popup menu"]) => Some(Surface::Menu),
        r if SURFACE_LIST_ROLES.contains(&r) => Some(Surface::List),
        r if DIALOG_ROLES.contains(&r) => Some(Surface::Dialog),
        _ => None,
    }
}

/// Roles of a list's entries.
const LIST_ENTRY_ROLES: [&str; 6] = [
    "list item",
    "menu item",
    "check menu item",
    "radio menu item",
    "tree item",
    "table cell",
];

/// Roles of a dialog's buttons, listed before its other controls.
/// AT-SPI 2.5x names a push button's role "button" (Qt 6 dialogs).
const DIALOG_BUTTON_ROLES: [&str; 3] = ["push button", "button", "toggle button"];

/// Roles of a dialog's other controls listed after its buttons.
const DIALOG_CONTROL_ROLES: [&str; 10] = [
    "check box",
    "radio button",
    "combo box",
    "text",
    "entry",
    "password text",
    "spin button",
    "link",
    "page tab",
    "slider",
];

/// Roles below which a dialog's read and its entries stop: views (a file
/// dialog's file list, a settings page's list), documents and tool bars
/// (a file dialog's Back/Up/Reload). Their contents are no entries, and
/// reading them would take most of a read's nodes.
pub const DIALOG_STOP: [&str; 9] = [
    "list",
    "list box",
    "table",
    "tree",
    "tree table",
    "tool bar",
    "document web",
    "document frame",
    "document",
];

/// The views among DIALOG_STOP: a dialog holding one may be a file dialog.
const DIALOG_VIEW_ROLES: [&str; 5] = ["list", "list box", "table", "tree", "tree table"];

/// What a surface lists: its entries (a dialog's buttons first), and for
/// a dialog the first label that is not its title (the question it asks).
pub struct SurfaceEntries<Id> {
    pub entries: Vec<Id>,
    pub message: Option<String>,
    /// A dialog holds a showing list, table or tree view (DIALOG_VIEW_ROLES).
    pub views: bool,
}

impl<Id> SurfaceEntries<Id> {
    /// Whether the dialog `root` may be a file dialog (a file chooser, or
    /// one with a view): the backend has the last word
    /// (`Backend::fills_file_dialog`).
    pub fn maybe_file_dialog(&self, root: &Info<Id>) -> bool {
        self.views || root.role == "file chooser"
    }
}

/// The entries of the surface `root` of `kind`, in document order, from
/// the showing nodes below it, and the nodes still to fetch for the rest.
/// A dialog's buttons come first, those of its last button group (the
/// one holding the last button: OK, Save, Cancel) before the others; its
/// DIALOG_STOP nodes are not looked into. An entry's own children are not
/// looked into (a submenu's entries), nor are hidden nodes'.
pub fn surface_entries<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    root: &Id,
    kind: Surface,
) -> (SurfaceEntries<Id>, Vec<Id>) {
    let mut missing = Vec::new();
    let Some(info) = cache.get(root) else {
        let none = SurfaceEntries {
            entries: Vec::new(),
            message: None,
            views: false,
        };
        return (none, vec![root.clone()]);
    };
    let title = fold(&info.name);
    // Each button with the node holding it.
    let mut buttons: Vec<(Id, &Id)> = Vec::new();
    let mut others = Vec::new();
    let mut message = None;
    let mut views = false;
    let mut stack: Vec<(&Id, &Id)> = get(cache, &info.children, &mut missing)
        .into_iter()
        .map(|(c, _)| (c, root))
        .rev()
        .collect();
    let mut seen = 0;
    while let Some((id, parent)) = stack.pop() {
        seen += 1;
        if seen > FIND_MAX_SEEN {
            break;
        }
        let info = &cache[id];
        if !info.showing {
            continue;
        }
        let role = info.role.as_str();
        let named = !info.name.trim().is_empty();
        let entry = match kind {
            Surface::Menu => role_in(role, &MENU_ITEM_ROLES) && named,
            Surface::List => role_in(role, &LIST_ENTRY_ROLES) && named,
            Surface::Dialog => {
                if DIALOG_BUTTON_ROLES.contains(&role) && named {
                    buttons.push((id.clone(), parent));
                    continue;
                }
                if DIALOG_STOP.contains(&role) {
                    views |= DIALOG_VIEW_ROLES.contains(&role);
                    continue;
                }
                if message.is_none()
                    && LABEL_ROLES.contains(&role)
                    && named
                    && fold(&info.name) != title
                {
                    message = Some(info.name.trim().to_string());
                }
                DIALOG_CONTROL_ROLES.contains(&role) && (named || info.states.contains(&"editable"))
            }
        };
        if entry {
            others.push(id.clone());
            continue;
        }
        stack.extend(
            get(cache, &info.children, &mut missing)
                .into_iter()
                .map(|(c, _)| (c, id))
                .rev(),
        );
    }
    // The last button group first (stable: document order within each).
    let last = buttons.last().map(|(_, p)| (*p).clone());
    buttons.sort_by_key(|(_, p)| Some(*p) != last.as_ref());
    let mut entries: Vec<Id> = buttons.into_iter().map(|(b, _)| b).collect();
    entries.extend(others);
    let listed = SurfaceEntries {
        entries,
        message,
        views,
    };
    (listed, missing)
}

/// The line for a file dialog, which `file_dialog` fills in one call: its
/// entries are not listed.
pub fn file_dialog_line<Id>(root: &Info<Id>) -> String {
    let name = first_chars(&root.name.replace('\n', " "), 80);
    match name.trim() {
        "" => "file dialog (use file_dialog)".into(),
        t => format!("file dialog {} (use file_dialog)", py_repr(t)),
    }
}

/// Most entries a surface line lists, and characters it takes.
pub const SURFACE_ENTRIES: usize = 12;
pub const SURFACE_CHARS: usize = 600;

/// The role an entry of `kind` has unless its line says otherwise.
fn default_entry_role(kind: Surface) -> &'static str {
    match kind {
        Surface::Menu => "menu item",
        Surface::List => "list item",
        Surface::Dialog => "",
    }
}

/// One line for a surface, after "opened: ": its role and title, the
/// number of entries (menus, lists), a dialog's message, and the entries
/// with their ids, `[51] "Copy" [52] check menu item "Wrap" {checked}`:
/// a role is named where it differs from the entry before (from the
/// usual one, for the first). At most SURFACE_ENTRIES entries and about
/// SURFACE_CHARS characters; the rest is counted.
pub fn surface_line<Id>(
    root: &Info<Id>,
    kind: Surface,
    message: Option<&str>,
    entries: &[(u64, &Info<Id>)],
) -> String {
    // A dialog whose role does not say so (UIA's "window") is called one.
    let mut out = match kind == Surface::Dialog && !DIALOG_ROLES.contains(&root.role.as_str()) {
        true => "dialog".to_string(),
        false => root.role.clone(),
    };
    let name = first_chars(&root.name.replace('\n', " "), 80);
    if !name.trim().is_empty() {
        out.push(' ');
        out.push_str(&py_repr(name.trim()));
    }
    if kind != Surface::Dialog {
        let n = entries.len();
        out.push_str(&format!(
            " ({n} {})",
            if n == 1 { "entry" } else { "entries" }
        ));
    }
    out.push(':');
    if let Some(m) = message {
        let m = m.replace('\n', " ");
        let short = first_chars(&m, 120);
        let cut = if short.len() < m.len() { "…" } else { "" };
        out.push_str(&format!(" {}{cut}", json_str(&short)));
    }
    if entries.is_empty() {
        out.push_str(" (no entries listed)");
        return out;
    }
    let mut role = default_entry_role(kind);
    for (i, (rid, info)) in entries.iter().enumerate() {
        let mut item = format!(" [{rid}]");
        if !role_in(&info.role, &[role]) {
            role = info.role.as_str();
            item.push(' ');
            item.push_str(role);
        }
        let name = first_chars(&info.name.trim().replace('\n', " "), 60);
        if !name.is_empty() {
            item.push(' ');
            item.push_str(&json_str(&name));
        }
        let states: Vec<&str> = info
            .states
            .iter()
            .copied()
            .filter(|s| ["checked", "selected", "disabled"].contains(s))
            .collect();
        if !states.is_empty() {
            item.push_str(&format!(" {{{}}}", states.join(",")));
        }
        let left = entries.len() - i;
        if i >= SURFACE_ENTRIES || out.chars().count() + item.chars().count() > SURFACE_CHARS {
            out.push_str(&format!(" … +{left} more"));
            break;
        }
        out.push_str(&item);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const BORING: &[&str] = &["filler", "panel"];

    fn node(
        role: &str,
        name: &str,
        showing: bool,
        states: &[&'static str],
        kids: &[&'static str],
    ) -> Info<&'static str> {
        Info {
            role: role.into(),
            name: name.into(),
            states: states.to_vec(),
            showing,
            children: kids.to_vec(),
            ..Default::default()
        }
    }

    fn menu_cache() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert(
            "/w",
            node(
                "frame",
                "notes.txt — Kate",
                true,
                &["active"],
                &["/doc", "/tb", "/mb"],
            ),
        );
        c.insert("/doc", node("text", "notes", true, &[], &["/ignored"]));
        c.insert("/tb", node("tool bar", "", true, &[], &["/hb"]));
        c.insert("/hb", node("push button", "Menüyü Aç", true, &[], &[]));
        // Hidden, as with the hamburger menu: still found.
        c.insert(
            "/mb",
            node("menu bar", "", false, &[], &["/file", "/sep", "/edit"]),
        );
        let mut file = node("menu item", "&Dosya", false, &[], &["/pop"]);
        file.actions = vec!["Show Menu".into()];
        c.insert("/file", file);
        c.insert("/sep", node("separator", "", false, &["disabled"], &[]));
        c.insert("/edit", node("menu", "Düzen", false, &[], &[]));
        c.insert(
            "/pop",
            node(
                "popup menu",
                "",
                false,
                &[],
                &["/new", "/s1", "/saveas", "/savecopy", "/quit"],
            ),
        );
        c.insert("/new", node("menu item", "Yeni", false, &[], &[]));
        c.insert("/s1", node("separator", "", false, &[], &[]));
        c.insert(
            "/saveas",
            node("menu item", "Farklı Kaydet…", false, &[], &[]),
        );
        c.insert(
            "/savecopy",
            node(
                "menu item",
                "Kopyayı Farklı Kaydet…\tCtrl+Shift+S",
                false,
                &[],
                &[],
            ),
        );
        c.insert("/quit", node("menu item", "Çık", false, &["disabled"], &[]));
        c
    }

    #[test]
    fn menu_labels_compare_without_markers_case_or_ellipses() {
        assert_eq!(menu_norm("&Dosya"), "dosya");
        assert_eq!(menu_norm("Save _As..."), "save as");
        assert_eq!(menu_norm("Farklı Kaydet…"), menu_norm("farkli kaydet"));
        assert_eq!(menu_norm("İPTAL"), menu_norm("iptal"));
        assert_eq!(menu_norm("Rock && Roll"), "rock & roll");
        assert_eq!(menu_norm("Print\tCtrl+P"), "print");
        assert_eq!(menu_norm("  Open   Recent … "), "open recent");
    }

    #[test]
    fn menu_bars_include_hidden_ones_and_skip_documents() {
        let c = menu_cache();
        assert_eq!(menu_bars(&c, &["/w"]).unwrap(), vec!["/mb"]);
        let mut shown = c.clone();
        shown.insert("/mb2", node("menu bar", "", true, &[], &[]));
        shown.get_mut("/tb").unwrap().children.push("/mb2");
        assert_eq!(menu_bars(&shown, &["/w"]).unwrap(), vec!["/mb2", "/mb"]);
        // "/ignored" below the text is never asked for.
        let mut gap = c.clone();
        gap.remove("/hb");
        assert_eq!(menu_bars(&gap, &["/w"]), Err(vec!["/hb"]));
    }

    #[test]
    fn menu_items_look_through_popups_and_skip_separators() {
        let c = menu_cache();
        assert_eq!(menu_items(&c, &"/mb").unwrap(), vec!["/file", "/edit"]);
        assert_eq!(
            menu_items(&c, &"/file").unwrap(),
            vec!["/new", "/saveas", "/savecopy", "/quit"]
        );
        assert!(menu_items(&c, &"/edit").unwrap().is_empty());
        assert!(is_submenu(&c, &c["/file"]) && is_submenu(&c, &c["/edit"]));
        assert!(!is_submenu(&c, &c["/saveas"]));
        let mut gap = c.clone();
        gap.remove("/pop");
        assert_eq!(menu_items(&gap, &"/file"), Err(vec!["/pop"]));
    }

    /// Win11 Notepad as UIA shows it: the menu bar's entries expand, and
    /// the open flyout is a "menu" in a popup window of its own, not below
    /// the entry.
    fn uia_menu_cache() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert(
            "/w",
            node(
                "window",
                "a.txt",
                true,
                &["active"],
                &["/host", "/doc", "/site"],
            ),
        );
        c.insert("/host", node("pane", "PopupHost", true, &[], &["/popup"]));
        c.insert("/popup", node("window", "Açılan", true, &[], &["/flyout"]));
        c.insert(
            "/flyout",
            node(
                "menu",
                "",
                true,
                &[],
                &["/new", "/sep", "/recent", "/saveas"],
            ),
        );
        c.insert("/new", node("menuitem", "Yeni sekme", true, &[], &[]));
        c.insert("/sep", node("separator", "", true, &[], &[]));
        let mut recent = node("menuitem", "En Son", true, &[], &[]);
        recent.actions = vec!["expand".into(), "collapse".into()];
        c.insert("/recent", recent);
        let mut saveas = node("menuitem", "Farklı kaydet", true, &[], &[]);
        saveas.actions = vec!["invoke".into()];
        c.insert("/saveas", saveas);
        c.insert(
            "/doc",
            node("document", "Metin düzenleyici", true, &[], &[]),
        );
        c.insert("/site", node("pane", "", true, &[], &["/mb"]));
        c.insert("/mb", node("menubar", "", true, &[], &["/file", "/edit"]));
        let mut file = node("menuitem", "Dosya", true, &["expanded"], &["/filebtn"]);
        file.actions = vec!["expand".into(), "collapse".into(), "invoke".into()];
        c.insert("/file", file);
        c.insert("/filebtn", node("button", "Dosya", true, &[], &[]));
        let mut edit = node("menuitem", "Düzenle", true, &[], &[]);
        edit.actions = vec!["expand".into(), "collapse".into(), "invoke".into()];
        c.insert("/edit", edit);
        c
    }

    #[test]
    fn uia_menu_roles_count_as_their_at_spi_spellings() {
        let c = uia_menu_cache();
        assert_eq!(menu_bars(&c, &["/w"]).unwrap(), vec!["/mb"]);
        assert_eq!(menu_items(&c, &"/mb").unwrap(), vec!["/file", "/edit"]);
        // The entry holds only its own button: the flyout is elsewhere.
        assert!(menu_items(&c, &"/file").unwrap().is_empty());
        assert_eq!(
            menu_items(&c, &"/flyout").unwrap(),
            vec!["/new", "/recent", "/saveas"]
        );
        assert!(is_submenu(&c, &c["/file"]) && is_submenu(&c, &c["/recent"]));
        assert!(!is_submenu(&c, &c["/saveas"]) && !is_submenu(&c, &c["/new"]));
        assert_eq!(surface_kind("menu"), Some(Surface::Menu));
        assert!(role_in("menuitem", &MENU_ITEM_ROLES));
        assert!(role_in("menubar", &MENU_BAR_STOP));
        assert!(!role_in("menuitem", &["menu"]));
        // The flyout holds "En Son", whose submenu is another flyout.
        assert!(holds(&c, &"/flyout", &"/recent") && holds(&c, &"/w", &"/saveas"));
        assert!(!holds(&c, &"/flyout", &"/file"));
        let entries: Vec<(u64, &Info<&str>)> = ["/new", "/recent"]
            .iter()
            .enumerate()
            .map(|(i, id)| (i as u64 + 1, &c[id]))
            .collect();
        let line = surface_line(&c["/flyout"], Surface::Menu, None, &entries);
        assert_eq!(line, "menu (2 entries): [1] \"Yeni sekme\" [2] \"En Son\"");
        // The entry, not the button inside it that shows its label.
        let mut c = c;
        c.get_mut("/filebtn").unwrap().actions = vec!["invoke".into()];
        let m = locate_all(&c, &["/w"], "Dosya", "", true, "")
            .unwrap()
            .unwrap();
        assert_eq!(m.picked, vec![("/file", "/w")]);
    }

    #[test]
    fn menu_entries_are_picked_exactly_then_by_a_unique_part() {
        let c = menu_cache();
        let items = menu_items(&c, &"/file").unwrap();
        assert_eq!(pick_menu_item(&c, &items, "farklı kaydet"), Ok("/saveas"));
        assert_eq!(
            pick_menu_item(&c, &items, "FARKLI KAYDET..."),
            Ok("/saveas")
        );
        assert_eq!(pick_menu_item(&c, &items, "kopya"), Ok("/savecopy"));
        let err = pick_menu_item(&c, &items, "kaydet").unwrap_err();
        assert!(
            err.contains("several") && err.contains("\"Farklı Kaydet…\""),
            "{err}"
        );
        let err = pick_menu_item(&c, &items, "Save As").unwrap_err();
        assert!(
            err.contains("there are: \"Yeni\", \"Farklı Kaydet…\""),
            "{err}"
        );
        let top = menu_items(&c, &"/mb").unwrap();
        assert_eq!(pick_menu_item(&c, &top, "dosya"), Ok("/file"));
    }

    #[test]
    fn english_paths_find_kde_entries_by_object_name() {
        let bar = "QApplication.MainWindow#1.QMenuBar";
        let top = vec![(1, format!("{bar}.file")), (2, format!("{bar}.edit"))];
        assert_eq!(pick_by_object_name(&top, "File"), Some(1));
        assert_eq!(pick_by_object_name(&top, "Edit"), Some(2));
        assert_eq!(pick_by_object_name(&top, "View"), None);
        let file = vec![
            (3, format!("{bar}.file.file.file_save")),
            (4, format!("{bar}.file.file.file_save_as")),
            (5, format!("{bar}.file.file.file_save_as_with_encoding")),
            (6, format!("{bar}.file.file.file_close")),
            (7, format!("{bar}.file.file.file_close_other")),
        ];
        assert_eq!(pick_by_object_name(&file, "Save As..."), Some(4));
        assert_eq!(pick_by_object_name(&file, "Save As…"), Some(4));
        assert_eq!(pick_by_object_name(&file, "save"), Some(3));
        assert_eq!(pick_by_object_name(&file, "Close"), Some(6));
        // Not ASCII: a translated label, never matched against object names.
        assert_eq!(pick_by_object_name(&file, "Kaydet"), None);
    }

    #[test]
    fn menu_paths_are_lists_or_split_at_arrows() {
        let p = |v: Json| menu_path(Some(&v));
        assert_eq!(
            p(Json::from("Dosya > Farklı Kaydet…")).unwrap(),
            vec!["Dosya", "Farklı Kaydet…"]
        );
        assert_eq!(
            p(serde_json::json!(["A > B", " C "])).unwrap(),
            vec!["A > B", "C"]
        );
        assert!(p(Json::from("")).unwrap().is_empty());
        assert!(menu_path(None).unwrap().is_empty());
        assert!(p(serde_json::json!(["A", 3])).is_err());
        assert!(p(serde_json::json!(["A", " "])).is_err());
        assert!(p(serde_json::json!(5)).is_err());
    }

    fn sample() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert("/w", node("frame", "Win", true, &["active"], &["/p"]));
        c.insert("/p", node("panel", "", true, &[], &["/b1", "/b2", "/h"]));
        let mut b1 = node("push button", "Kaydet", true, &[], &[]);
        b1.actions = vec!["Press".into(), "".into()];
        c.insert("/b1", b1);
        let mut b2 = node("text", "line\nbreak", true, &["focused", "disabled"], &[]);
        b2.text = Some("içerik \"x\"".into());
        c.insert("/b2", b2);
        c.insert("/h", node("push button", "hidden", false, &[], &[]));
        c
    }

    fn opts(budget: usize) -> WalkOpts {
        WalkOpts {
            max_depth: 12,
            budget,
            only_showing: true,
            boring_roles: BORING,
            interactive: false,
        }
    }

    #[test]
    fn embedded_object_placeholders_are_not_text() {
        let mut n = node("section", "", true, &[], &[]);
        n.text = Some("\u{FFFC}\u{FFFC}".into());
        assert_eq!(text_preview(&n, 80), "");
        assert_eq!(describe(&n, 4), "[4] section");
        n.text = Some("Prime\u{FFFC} Video".into());
        assert_eq!(text_preview(&n, 80), "Prime Video");
    }

    #[test]
    fn walk_lifts_boring_nodes_and_skips_hidden() {
        let cache = sample();
        let mut lines = Vec::new();
        walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap();
        let got: Vec<(usize, &str)> = lines
            .iter()
            .map(|l| match l {
                Line::Node { depth, id } => (*depth, *id),
                _ => (0, "raw"),
            })
            .collect();
        assert_eq!(got, vec![(1, "/w"), (2, "/b1"), (2, "/b2")]);
    }

    #[test]
    fn walk_reports_missing_nodes_and_truncates() {
        let mut cache = sample();
        cache.remove("/b2");
        let missing = walk(&cache, &["/w"], 1, &opts(300), None, &mut Vec::new()).unwrap_err();
        assert_eq!(missing, vec!["/b2"]);

        let cache = sample();
        let mut lines = Vec::new();
        let walked = walk(&cache, &["/w"], 1, &opts(2), None, &mut lines).unwrap();
        assert!(walked.truncated);
        assert_eq!(lines.len(), 2);
        let walked = walk(&cache, &["/w"], 1, &opts(300), None, &mut Vec::new()).unwrap();
        assert_eq!(
            walked,
            Walked {
                truncated: false,
                after_found: true
            }
        );
    }

    #[test]
    fn text_keeps_lines_and_marks_a_cut() {
        // Kate's document: the lines and the final newline stay visible.
        let mut doc = node("text", "notes.txt", true, &["editable"], &[]);
        doc.text = Some("Shopping list\nmilk\nbread\n".into());
        assert_eq!(
            describe(&doc, 3),
            "[3] text \"notes.txt\" text=\"Shopping list\\nmilk\\nbread\\n\" {editable}"
        );
        // Searches still see the lines as words.
        let mut c = Cache::new();
        c.insert("/d", doc.clone());
        assert_eq!(find(&c, &["/d"], "milk bread", "", 5).unwrap(), vec!["/d"]);
        // Exactly PREVIEW_CHARS characters: complete, no mark.
        doc.text = Some("x".repeat(PREVIEW_CHARS));
        assert!(describe(&doc, 3).ends_with(&format!("text=\"{}\" {{editable}}", "x".repeat(80))));
        // One more (as a tree fetch reads at most): cut, marked after the quote.
        doc.text = Some(format!("{}yz", "x".repeat(PREVIEW_CHARS)));
        assert!(describe(&doc, 3).ends_with(&format!("text=\"{}\"… {{editable}}", "x".repeat(80))));
        // A text that only repeats the (cut) name adds nothing: still plain.
        doc.states.clear();
        doc.name = "x".repeat(PREVIEW_CHARS);
        assert!(plain(&doc));
    }

    #[test]
    fn describe_matches_python_format() {
        let cache = sample();
        // Press is what a push button does: not listed.
        assert_eq!(describe(&cache["/b1"], 7), "[7] push button \"Kaydet\"");
        assert_eq!(
            describe(&cache["/b2"], 8),
            "[8] text \"line break\" text=\"içerik \\\"x\\\"\" {focused,disabled}"
        );
        assert_eq!(describe(&cache["/w"], 1), "[1] frame \"Win\" {active}");
        let mut f = node("filler", "", true, &[], &[]);
        f.actions = vec!["Set Focus".into()];
        assert_eq!(describe(&f, 2), "[2] filler");
        f.actions = vec!["clickAncestor".into()];
        assert_eq!(describe(&f, 2), "[2] filler");
        f.actions = vec!["clickAncestor".into(), "click".into()];
        assert_eq!(describe(&f, 2), "[2] filler actions=click");
    }

    #[test]
    fn set_focus_alone_does_not_make_a_container_interesting() {
        let mut cache = sample();
        cache.get_mut("/p").unwrap().actions = vec!["Set Focus".into()];
        let mut lines = Vec::new();
        walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap();
        assert_eq!(lines.len(), 3); // /w, /b1, /b2: the panel is still lifted
    }

    #[test]
    fn format_folds_runs_of_plain_sibling_leaves() {
        let items: Vec<Info<&str>> = ["a", "b", "c", "d"]
            .iter()
            .map(|n| node("list item", n, true, &[], &[]))
            .collect();
        let focused = node("list item", "e", true, &["focused"], &[]);
        let list = node("list", "files", true, &[], &[]);
        let printed = vec![
            Printed::Raw("dolphin".into()),
            Printed::Node {
                depth: 1,
                rid: 1,
                info: &list,
            },
            Printed::Node {
                depth: 2,
                rid: 2,
                info: &focused,
            },
            Printed::Node {
                depth: 2,
                rid: 3,
                info: &items[0],
            },
            Printed::Node {
                depth: 2,
                rid: 4,
                info: &items[1],
            },
            Printed::Node {
                depth: 2,
                rid: 5,
                info: &items[2],
            },
            Printed::Node {
                depth: 1,
                rid: 6,
                info: &items[3],
            },
        ];
        assert_eq!(
            format(&printed),
            "dolphin\n [1] list \"files\"\n  [2] list item \"e\" {focused}\n  \
             list item ×3: [3] \"a\" [4] \"b\" [5] \"c\"\n [6] list item \"d\""
        );
        // Same role and actions fold too, unnamed members as bare ids.
        let boxes: Vec<Info<&str>> = ["Bold", "", "Italic"]
            .iter()
            .map(|n| {
                let mut b = node("check box", n, true, &[], &[]);
                b.actions = vec!["Toggle".into(), "Set Focus".into()];
                b
            })
            .collect();
        let printed: Vec<Printed<&str>> = boxes
            .iter()
            .enumerate()
            .map(|(k, info)| Printed::Node {
                depth: 0,
                rid: k as u64 + 1,
                info,
            })
            .collect();
        assert_eq!(
            format(&printed),
            "check box ×3: [1] \"Bold\" [2] [3] \"Italic\""
        );
        // Two in a row stay separate lines; a node with children is no leaf.
        let printed = vec![
            Printed::Node {
                depth: 0,
                rid: 1,
                info: &items[0],
            },
            Printed::Node {
                depth: 0,
                rid: 2,
                info: &items[1],
            },
            Printed::Node {
                depth: 0,
                rid: 3,
                info: &items[2],
            },
            Printed::Node {
                depth: 1,
                rid: 4,
                info: &list,
            },
        ];
        assert_eq!(
            format(&printed),
            "[1] list item \"a\"\n[2] list item \"b\"\n[3] list item \"c\"\n [4] list \"files\""
        );
    }

    #[test]
    fn find_is_depth_first_with_reversed_siblings() {
        let cache = sample();
        // The frame is a window title: after every other hit.
        let hits = find(&cache, &["/w"], "", "", 10).unwrap();
        assert_eq!(hits, vec!["/p", "/b2", "/b1", "/w"]);
        let hits = find(&cache, &["/w"], "KAYDET", "push button", 10).unwrap();
        assert_eq!(hits, vec!["/b1"]);
    }

    #[test]
    fn roles_compare_without_case_spaces_or_dashes() {
        assert!(role_matches("push button", ""));
        assert!(role_matches("push button", "push button"));
        assert!(role_matches("push button", "Push_Button"));
        assert!(role_matches("push button", "pushbutton"));
        assert!(role_matches("checkbox", "check box"));
        assert!(role_matches("table row", "list item|table row"));
        assert!(!role_matches("table row", "row"));
        assert!(!role_matches("push button", "button"));
    }

    #[test]
    fn role_synonyms_name_the_platform_roles() {
        let set = |r: &str| role_synonyms(r).unwrap_or_default();
        assert_eq!(set("row"), "table row|list item|tree item|dataitem");
        assert!(set("cell").starts_with("table cell"));
        assert!(set("gridcell").starts_with("table cell"));
        // "button" itself is a role (Qt 6): its set leaves it out.
        assert_eq!(
            set("button"),
            "push button|toggle button|splitbutton|push button menu"
        );
        assert!(set("Push Button").contains("toggle button"));
        for r in ["textbox", "input", "entry", "field"] {
            let s = set(r);
            assert!(
                s.contains("text") && s.contains("password text"),
                "{r}: {s}"
            );
        }
        assert!(set("entry").starts_with("text|"), "{}", set("entry"));
        assert_eq!(set("link"), "hyperlink");
        assert_eq!(set("checkbox"), "check menu item|switch|toggle button");
        assert_eq!(set("dropdown"), "combo box|combobox");
        assert_eq!(set("select"), "combo box|combobox");
        assert_eq!(set("tab"), "page tab|tabitem");
        // "menuitem" is "menu item" already (`role_key`): the others.
        assert!(set("menuitem").starts_with("check menu item|"));
        assert!(role_matches("menu item", "menuitem"));
        assert_eq!(set("heading"), "");
        assert_eq!(set("h2"), "heading");
        assert!(set("listitem").starts_with("table row|tree item|"));
        let option = set("option");
        assert!(option.contains("list item") && option.contains("menu item"));
        assert_eq!(role_synonyms(""), None);
        assert_eq!(role_synonyms("frobnicator"), None);
    }

    #[test]
    fn a_role_that_matches_nothing_is_tried_as_its_synonyms() {
        let mut c = Cache::new();
        c.insert("/w", node("frame", "Inbox", true, &["active"], &["/t"]));
        c.insert("/t", node("table", "", true, &[], &["/r1", "/r2"]));
        c.insert(
            "/r1",
            node("table row", "Invoice March", true, &[], &["/c1"]),
        );
        c.insert("/c1", node("table cell", "Invoice March", true, &[], &[]));
        c.insert("/r2", node("table row", "Lunch", true, &[], &[]));
        let roots = ["/w"];
        let locate = |role: &str| {
            with_role_synonyms(role, Option::is_some, |r| {
                locate_all(&c, &roots, "invoice", r, true, "")
            })
            .unwrap()
        };
        // The role as given first: an exact hit is no synonym.
        let (m, syn) = locate("table cell");
        assert_eq!((m.unwrap().first(), syn), (&"/c1", false));
        let (m, syn) = locate("Table_Row");
        assert_eq!((m.unwrap().first(), syn), (&"/r1", false));
        let (m, syn) = locate("row");
        let m = m.unwrap();
        assert_eq!((m.first(), syn), (&"/r1", true));
        assert_eq!(
            synonym_note("row", syn, &["table row"]),
            "role 'row' matched as 'table row'"
        );
        let (m, syn) = locate("gridcell");
        assert_eq!((m.unwrap().first(), syn), (&"/c1", true));
        // Nothing in the synonyms either: no match, no note.
        let (m, syn) = locate("button");
        assert!(m.is_none() && !syn);
        assert_eq!(synonym_note("button", syn, &[]), "");
        // find: every synonym role in one pass (its usual order).
        let (hits, syn) = with_role_synonyms(
            "row",
            |h: &Vec<_>| !h.is_empty(),
            |r| find(&c, &roots, "", r, 10),
        )
        .unwrap();
        assert_eq!((hits, syn), (vec!["/r2", "/r1"], true));
    }

    #[test]
    fn locate_prefers_exact_names_in_document_order() {
        let mut cache = sample();
        cache.insert("/b3", node("push button", "Farklı Kaydet", true, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/b3", "/b1", "/b2", "/h"];
        assert_eq!(
            locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
            Some("/b1")
        );
        assert_eq!(
            locate(&cache, &["/w"], "farklı", "", true).unwrap(),
            Some("/b3")
        );
        assert_eq!(
            locate(&cache, &["/w"], "kaydet", "text", true).unwrap(),
            None
        );
        assert_eq!(locate(&cache, &["/w"], "hidden", "", true).unwrap(), None);
        cache.remove("/b2");
        assert_eq!(
            locate(&cache, &["/w"], "x", "", true).unwrap_err(),
            vec!["/b2"]
        );
    }

    /// Ids of what `locate_all` picked, with their windows.
    fn picked(
        cache: &Cache<&'static str>,
        roots: &[&'static str],
        query: &str,
        role: &str,
        window: &str,
    ) -> Vec<(&'static str, &'static str)> {
        let m = locate_all(cache, roots, query, role, true, window)
            .unwrap()
            .unwrap();
        m.picked
    }

    #[test]
    fn locate_all_returns_every_tie_of_the_best_rank() {
        let mut cache = sample();
        cache.insert("/b3", node("push button", "Kaydet", true, &[], &[]));
        cache.insert("/b4", node("push button", "Farklı Kaydet", true, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/b4", "/b1", "/h", "/b3"];
        // Exact names tie; the partial match and the hidden one do not count.
        assert_eq!(
            picked(&cache, &["/w"], "kaydet", "", ""),
            vec![("/b1", "/w"), ("/b3", "/w")]
        );
        assert_eq!(
            picked(&cache, &["/w"], "farklı", "", ""),
            vec![("/b4", "/w")]
        );
        // Partial matches tie when nothing matches exactly.
        assert_eq!(picked(&cache, &["/w"], "kayde", "", "").len(), 3);
    }

    #[test]
    fn a_name_equal_to_the_query_beats_a_text_equal_to_it() {
        let mut cache = sample();
        // A page's icon button named "close Kapat" showing "Kapat", and a
        // button named "Kapat": no tie.
        let mut icon = node("push button", "close Kapat", true, &[], &[]);
        icon.text = Some("Kapat".into());
        cache.insert("/icon", icon);
        cache.insert("/b3", node("push button", "Kapat", true, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/icon", "/b3"];
        assert_eq!(
            picked(&cache, &["/w"], "kapat", "", ""),
            vec![("/b3", "/w")]
        );
        // The text still beats a name that only contains the query.
        cache.get_mut("/b3").unwrap().name = "Kapat ve çık".into();
        assert_eq!(
            picked(&cache, &["/w"], "kapat", "", ""),
            vec![("/icon", "/w")]
        );
        // Two texts equal to the query still tie.
        cache.get_mut("/b3").unwrap().name = "x Kapat".into();
        cache.get_mut("/b3").unwrap().text = Some("Kapat".into());
        assert_eq!(picked(&cache, &["/w"], "kapat", "", "").len(), 2);
        // find lists both kinds with the other exact and partial matches.
        assert_eq!(find(&cache, &["/w"], "kapat", "", 10).unwrap().len(), 2);
    }

    /// A browser window as Firefox shows it: tool bars with the tab strip
    /// (a close button per tab), a disabled "İleri", the new-tab and
    /// bookmark buttons, then the page with its own buttons.
    fn browser() -> Cache<&'static str> {
        let mut c = Cache::new();
        let w = node(
            "frame",
            "Ödeme — Mozilla Firefox",
            true,
            &["active"],
            &["/bar", "/if"],
        );
        c.insert("/w", w);
        let bar = &["/tabs", "/back", "/fwd0", "/new", "/mark"];
        c.insert("/bar", node("tool bar", "Gezinme", true, &[], bar));
        c.insert(
            "/tabs",
            node("page tab list", "", true, &[], &["/t1", "/t2"]),
        );
        c.insert("/t1", node("page tab", "Ödeme", true, &[], &["/x1"]));
        c.insert("/x1", node("push button", "Kapat", true, &[], &[]));
        c.insert("/t2", node("page tab", "İzinler", true, &[], &["/x2"]));
        c.insert("/x2", node("push button", "Kapat", true, &[], &[]));
        c.insert("/back", node("push button", "Geri", true, &[], &[]));
        c.insert(
            "/fwd0",
            node("push button", "İleri", true, &["disabled"], &[]),
        );
        c.insert(
            "/new",
            node("push button", "Yeni sekme aç (Ctrl+T)", true, &[], &[]),
        );
        let mark = node(
            "push button",
            "Bu sayfayı yer imlerine ekle (Ctrl+D)",
            true,
            &[],
            &[],
        );
        c.insert("/mark", mark);
        c.insert("/if", node("internal frame", "", true, &[], &["/doc"]));
        let page = &["/plus", "/fwd", "/close"];
        c.insert("/doc", node("document web", "Ödeme", true, &[], page));
        let mut plus = node("push button", "Artır", true, &[], &[]);
        plus.text = Some("+".into());
        c.insert("/plus", plus);
        let mut fwd = node("push button", "İleri", true, &[], &[]);
        fwd.text = Some("İleri ".into());
        c.insert("/fwd", fwd);
        c.insert("/close", node("push button", "Kapat", true, &[], &[]));
        c
    }

    fn located(c: &Cache<&'static str>, query: &str, role: &str) -> Matches<&'static str> {
        locate_all(c, &["/w"], query, role, true, "")
            .unwrap()
            .unwrap()
    }

    #[test]
    fn a_browser_page_beats_its_chrome_and_says_how_many_it_left_out() {
        let mut c = browser();
        // "+" is the text of the page's "Artır": exact, against the
        // chrome's "(Ctrl+T)" and "(Ctrl+D)".
        let m = located(&c, "+", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/plus", "/w")], 0));
        // The chrome's "İleri" is disabled; the page's has a trailing space.
        let m = located(&c, "İleri", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/fwd", "/w")], 0));
        // Two tabs' close buttons and the page's.
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 2));
        // Only chrome matches: still a tie, nothing left out.
        c.get_mut("/close").unwrap().name = "Tamam".into();
        let m = located(&c, "Kapat", "push button");
        assert_eq!(m.picked.len(), 2);
        assert_eq!(m.over_chrome, 0);
        // A window without a tab strip has no chrome: an app whose own
        // tool bar and document both have "Kapat".
        let mut c = browser();
        c.get_mut("/tabs").unwrap().role = "panel".into();
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked.len(), m.over_chrome), (3, 0));
    }

    /// `browser()` with Firefox's title bar buttons beside its tabs, and
    /// the page's "Kapat" an icon button named "close Kapat".
    fn browser_with_window_buttons() -> Cache<&'static str> {
        let mut c = browser();
        c.get_mut("/bar")
            .unwrap()
            .children
            .extend(["/min", "/max", "/wclose"]);
        let min = node("push button", "Simge durumuna küçült", true, &[], &[]);
        c.insert("/min", min);
        c.insert("/max", node("push button", "Ekranı kapla", true, &[], &[]));
        c.insert("/wclose", node("push button", "Kapat", true, &[], &[]));
        let mut close = node("push button", "close Kapat", true, &[], &[]);
        close.text = Some("close Kapat".into());
        c.insert("/close", close);
        c
    }

    #[test]
    fn the_windows_own_buttons_and_the_chrome_lose_to_a_page_match_of_lower_rank() {
        let mut c = browser_with_window_buttons();
        // The window's "Kapat" and the tabs' match exactly, the page's
        // button only partly: the page's still wins, over the tabs' two
        // and the window's one.
        for role in ["push button", ""] {
            let m = located(&c, "Kapat", role);
            assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 3));
        }
        // Its text equal to the query: the same.
        c.get_mut("/close").unwrap().text = Some("Kapat".into());
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 3));
        // Without the page's button the tabs' tie; the window's is never
        // among them.
        c.get_mut("/close").unwrap().name = "Tamam".into();
        c.get_mut("/close").unwrap().text = None;
        let m = located(&c, "Kapat", "push button");
        assert_eq!(m.picked, vec![("/x1", "/w"), ("/x2", "/w")]);
        // Nothing else matches: the window's own button is found.
        let m = located(&c, "Ekranı kapla", "");
        assert_eq!((m.picked, m.over_chrome), (vec![("/max", "/w")], 0));
        c.get_mut("/t1").unwrap().children.clear();
        c.get_mut("/t2").unwrap().children.clear();
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/wclose", "/w")], 0));
        // A focused chrome button is still not taken over by the page.
        let mut c = browser_with_window_buttons();
        c.get_mut("/x1").unwrap().states = vec!["focused"];
        let m = located(&c, "Kapat", "push button");
        assert_eq!(m.picked, vec![("/x1", "/w")]);
    }

    #[test]
    fn a_lone_close_button_beside_the_tabs_is_the_windows_own() {
        // GNOME's default: Firefox shows only "Kapat" beside its tabs.
        let mut c = browser();
        c.get_mut("/bar").unwrap().children.push("/wclose");
        c.insert("/wclose", node("push button", "Kapat", true, &[], &[]));
        c.get_mut("/t1").unwrap().children.clear();
        c.get_mut("/t2").unwrap().children.clear();
        c.get_mut("/close").unwrap().name = "close Kapat".into();
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 1));
        // Outside a browser a lone "Kapat" is an ordinary button: it wins
        // by its exact name.
        c.get_mut("/tabs").unwrap().role = "panel".into();
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/wclose", "/w")], 0));
    }

    #[test]
    fn a_title_bars_buttons_lose_to_anything_else_that_matches() {
        let mut c = Cache::new();
        c.insert(
            "/w",
            node("frame", "Belge", true, &["active"], &["/tb", "/p"]),
        );
        c.insert(
            "/tb",
            node("title bar", "", true, &[], &["/min", "/max", "/x"]),
        );
        c.insert("/min", node("button", "Minimize", true, &[], &[]));
        c.insert("/max", node("button", "Maximize", true, &[], &[]));
        c.insert("/x", node("button", "Close", true, &[], &[]));
        c.insert("/p", node("panel", "", true, &[], &["/ct"]));
        c.insert("/ct", node("button", "Close tab", true, &[], &[]));
        assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/ct", "/w")]);
        assert_eq!(
            picked(&c, &["/w"], "close", "button", ""),
            vec![("/ct", "/w")]
        );
        // find lists the window's own last.
        assert_eq!(
            find(&c, &["/w"], "close", "", 10).unwrap(),
            vec!["/ct", "/x"]
        );
        // Only they match: found.
        assert_eq!(
            picked(&c, &["/w"], "maximize", "", ""),
            vec![("/max", "/w")]
        );
        // Two buttons named so side by side outside a title bar (KWin's
        // decoration as an app draws it): the same.
        c.get_mut("/tb").unwrap().role = "panel".into();
        c.get_mut("/max").unwrap().name = "Restore".into();
        assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/ct", "/w")]);
        // One alone is an ordinary button.
        c.get_mut("/min").unwrap().name = "Yeni".into();
        c.get_mut("/max").unwrap().name = "Aç".into();
        assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/x", "/w")]);
    }

    #[test]
    fn find_lists_a_browsers_page_before_its_chrome() {
        let c = browser_with_window_buttons();
        assert_eq!(
            find(&c, &["/w"], "kapat", "", 10).unwrap(),
            vec!["/close", "/x1", "/x2", "/wclose"]
        );
        // A plain app's matches stay in document order.
        let mut c = browser();
        c.get_mut("/tabs").unwrap().role = "panel".into();
        assert_eq!(
            find(&c, &["/w"], "kapat", "", 10).unwrap(),
            vec!["/x1", "/x2", "/close"]
        );
    }

    #[test]
    fn the_focused_element_then_one_in_a_page_dialog_break_ties() {
        let mut c = browser();
        // The page's "Kapat" twice: in a modal dialog and on the page.
        c.get_mut("/doc").unwrap().children = vec!["/close", "/dlg"];
        c.insert(
            "/dlg",
            node("dialog", "İzin talebi", true, &[], &["/close2"]),
        );
        c.insert("/close2", node("push button", "Kapat", true, &[], &[]));
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/close2", "/w")], 2));
        // The focused one wins over the dialog's.
        c.get_mut("/close").unwrap().states = vec!["focused"];
        let m = located(&c, "Kapat", "push button");
        assert_eq!(m.picked, vec![("/close", "/w")]);
        // A focused chrome button is not taken over by the page.
        c.get_mut("/close").unwrap().states.clear();
        c.get_mut("/x1").unwrap().states = vec!["focused"];
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/x1", "/w")], 0));
        c.get_mut("/x1").unwrap().states.clear();
        // Without the dialog, two plain page buttons still tie.
        c.get_mut("/dlg").unwrap().role = "section".into();
        assert_eq!(located(&c, "Kapat", "push button").picked.len(), 2);
    }

    #[test]
    fn a_dialog_in_the_browsers_window_beats_the_page_behind_it() {
        // Firefox's confirm(): a dialog beside the page, outside it.
        let mut c = browser();
        c.get_mut("/w").unwrap().children.push("/prompt");
        c.insert("/prompt", node("dialog", "", true, &[], &["/cancel"]));
        c.insert("/cancel", node("push button", "Kapat", true, &[], &[]));
        let m = located(&c, "Kapat", "push button");
        assert_eq!((m.picked, m.over_chrome), (vec![("/cancel", "/w")], 2));
    }

    /// `browser()` with its first tab selected and an address bar.
    fn browser_with_address_bar() -> Cache<&'static str> {
        let mut c = browser();
        c.get_mut("/t1").unwrap().states = vec!["selected"];
        let bar = c.get_mut("/bar").unwrap();
        bar.children.push("/url");
        c.insert("/url", node("entry", "Adres", true, &["editable"], &[]));
        c
    }

    /// The walk's lines as (depth, id), a chrome line as (depth, "chrome:
    /// <bar>=<counts> ...").
    fn chrome_walk(
        c: &Cache<&'static str>,
        roots: &[&'static str],
        o: &WalkOpts,
        after: Option<&'static str>,
    ) -> Vec<(usize, String)> {
        let mut lines = Vec::new();
        walk(c, roots, 1, o, after.as_ref(), &mut lines).unwrap();
        lines
            .into_iter()
            .filter_map(|l| match l {
                Line::Node { depth, id } => Some((depth, id.to_string())),
                Line::Chrome { depth, bars } => {
                    let bars: Vec<String> =
                        bars.iter().map(|(id, n)| format!("{id}={n}")).collect();
                    Some((depth, format!("chrome: {}", bars.join(" "))))
                }
                Line::Raw(_) => None,
            })
            .collect()
    }

    fn lines(want: &[(usize, &str)]) -> Vec<(usize, String)> {
        want.iter().map(|(d, s)| (*d, s.to_string())).collect()
    }

    #[test]
    fn a_browsers_tool_bars_share_a_line_but_the_tab_and_address_bar() {
        let c = browser_with_address_bar();
        let page = [
            (2, "/if"),
            (3, "/doc"),
            (4, "/plus"),
            (4, "/fwd"),
            (4, "/close"),
        ];
        let mut want = vec![
            (1, "/w"),
            (2, "chrome: /bar=page tab ×2, push button ×5, entry ×1"),
            (2, "/t1"),
            (2, "/url"),
        ];
        want.extend(page);
        assert_eq!(chrome_walk(&c, &["/w"], &opts(300), None), lines(&want));
        // From the window as root (observe=tree), the same; from the bar,
        // all of it.
        assert_eq!(
            chrome_walk(&c, &["/bar", "/if"], &opts(300), None)[0],
            (
                1,
                "chrome: /bar=page tab ×2, push button ×5, entry ×1".into()
            )
        );
        let bar = chrome_walk(&c, &c["/bar"].children, &opts(300), None);
        assert_eq!(bar.len(), 10);
        // Interactive: the chrome line stays, with the window as context.
        let o = WalkOpts {
            interactive: true,
            ..opts(300)
        };
        let got = chrome_walk(&c, &["/w"], &o, None);
        assert_eq!(got[..4], lines(&want[..4])[..]);
        // A page cut after the address bar goes on with the page.
        assert_eq!(
            chrome_walk(&c, &["/w"], &opts(300), Some("/url")),
            lines(&page)
        );
    }

    #[test]
    fn a_browsers_tool_bars_collapse_through_nameless_wrappers() {
        let mut c = browser_with_address_bar();
        c.get_mut("/w").unwrap().children = vec!["/p1", "/if"];
        c.insert("/p1", node("panel", "", true, &[], &["/bar"]));
        c.get_mut("/if").unwrap().children = vec!["/f1"];
        c.insert("/f1", node("filler", "", true, &[], &["/doc"]));
        let got = chrome_walk(&c, &["/w"], &opts(300), None);
        assert_eq!(
            got[..3],
            lines(&[
                (1, "/w"),
                (2, "chrome: /bar=page tab ×2, push button ×5, entry ×1"),
                (2, "/t1"),
            ])[..]
        );
    }

    #[test]
    fn tool_bars_print_in_full_without_a_page_or_with_the_focus() {
        // Focus in a bar: it is in use.
        let mut c = browser_with_address_bar();
        c.get_mut("/url").unwrap().states = vec!["focused", "editable"];
        let got = chrome_walk(&c, &["/w"], &opts(300), None);
        assert!(got.iter().all(|(_, l)| !l.starts_with("chrome")));
        assert_eq!(got[1], (2, "/bar".into()));
        // No web page next to the bars: an app's own tool bars.
        let mut c = browser_with_address_bar();
        c.get_mut("/doc").unwrap().role = "text".into();
        let got = chrome_walk(&c, &["/w"], &opts(300), None);
        assert_eq!(got[1], (2, "/bar".into()));
        // An empty bar is dropped as before, not summed up.
        let mut c = browser_with_address_bar();
        c.get_mut("/w").unwrap().children.insert(0, "/empty");
        c.insert("/empty", node("tool bar", "", true, &[], &[]));
        let got = chrome_walk(&c, &["/w"], &opts(300), None);
        assert_eq!(
            got[1],
            (
                2,
                "chrome: /bar=page tab ×2, push button ×5, entry ×1".into()
            )
        );
    }

    #[test]
    fn the_chrome_line_names_each_bar_by_id() {
        let named = node("tool bar", "Gezinme", true, &[], &[]);
        let nameless = node("tool bar", "", true, &[], &[]);
        assert_eq!(
            chrome_line(
                1,
                &[(6, &named, "page tab ×11, button ×3"), (25, &nameless, "")]
            ),
            " browser tool bars, tree(root_id=<id>) lists one: \
             [6] \"Gezinme\": page tab ×11, button ×3; [25]"
        );
    }

    #[test]
    fn the_page_never_takes_a_field_of_the_browser() {
        // A page's look-alike of the address bar: a tie, refused.
        let mut c = browser();
        c.get_mut("/w").unwrap().children.push("/url");
        let bar = "Search or enter address";
        c.insert("/url", node("entry", bar, true, &["editable"], &[]));
        c.get_mut("/doc").unwrap().children.push("/fake");
        c.insert("/fake", node("entry", bar, true, &["editable"], &[]));
        let m = located(&c, bar, "");
        assert_eq!((m.picked.len(), m.over_chrome), (2, 0));
    }

    #[test]
    fn a_field_holding_the_query_does_not_tie_with_the_button_named_so() {
        let mut c = browser();
        c.get_mut("/doc").unwrap().children = vec!["/q", "/go"];
        let mut q = node("entry", "Arama", true, &["focused", "editable"], &[]);
        q.text = Some("Ara".into());
        c.insert("/q", q);
        c.insert("/go", node("push button", "Ara", true, &[], &[]));
        assert_eq!(located(&c, "ara", "").picked, vec![("/go", "/w")]);
    }

    #[test]
    fn an_empty_query_does_not_match_text_exactly() {
        // `role` alone names the first element of the role: a named one
        // without text is no exact hit of "".
        let c = browser();
        let m = located(&c, "", "document web");
        assert_eq!(m.picked, vec![("/doc", "/w")]);
    }

    /// Two windows of an app, each with a push button "OK": "/w1" (`r1`)
    /// and "/w2" (`r2`, with `states`).
    fn two_windows(r1: &str, r2: &str, states: &[&'static str]) -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert("/w1", node(r1, "notes.txt — Kate", true, &[], &["/a"]));
        c.insert("/a", node("push button", "OK", true, &[], &[]));
        c.insert("/w2", node(r2, "todo.txt — Kate", true, states, &["/b"]));
        c.insert("/b", node("push button", "OK", true, &[], &[]));
        c
    }

    #[test]
    fn the_window_hint_then_the_active_window_break_ties_between_windows() {
        let roots = ["/w1", "/w2"];
        let cache = two_windows("frame", "frame", &["active"]);
        assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
        // Neither active: a tie, unless the window argument names one.
        let cache = two_windows("frame", "frame", &[]);
        assert_eq!(picked(&cache, &roots, "ok", "", "").len(), 2);
        assert_eq!(
            picked(&cache, &roots, "ok", "", "NOTES"),
            vec![("/a", "/w1")]
        );
        // A hint every window matches decides nothing.
        assert_eq!(picked(&cache, &roots, "ok", "", "kate").len(), 2);
        // The hint beats the active window (whose ACTIVE state may be left
        // over from before `window` raised the other one), and that a
        // dialog.
        let mut cache = two_windows("frame", "dialog", &[]);
        cache.get_mut("/w1").unwrap().states = vec!["active"];
        assert_eq!(
            picked(&cache, &roots, "ok", "", "todo"),
            vec![("/b", "/w2")]
        );
        // Without a hint, or one every window matches, the active window
        // beats the dialog.
        for hint in ["", "kate"] {
            assert_eq!(
                picked(&cache, &roots, "ok", "", hint),
                vec![("/a", "/w1")],
                "{hint}"
            );
        }
    }

    #[test]
    fn a_dialog_and_then_the_last_dialog_break_ties_between_windows() {
        let roots = ["/w1", "/w2"];
        let cache = two_windows("frame", "dialog", &[]);
        assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
        let cache = two_windows("dialog", "frame", &[]);
        assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/a", "/w1")]);
        // Stacked dialogs: the one listed (opened) last.
        let cache = two_windows("dialog", "dialog", &[]);
        assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
    }

    #[test]
    fn an_element_one_operates_beats_one_that_only_shows_the_name() {
        let mut c = Cache::new();
        c.insert("/w", node("frame", "Win", true, &[], &["/l", "/e", "/s"]));
        c.insert("/l", node("label", "Ad", true, &[], &[]));
        c.insert("/e", node("entry", "Ad", true, &["editable"], &[]));
        c.insert("/s", node("section", "Ad", true, &[], &[]));
        assert_eq!(picked(&c, &["/w"], "ad", "", ""), vec![("/e", "/w")]);
        // Without one, they all stay.
        c.remove("/e");
        c.get_mut("/w").unwrap().children = vec!["/l", "/s"];
        assert_eq!(picked(&c, &["/w"], "ad", "", "").len(), 2);
    }

    #[test]
    fn queries_do_not_match_role_names_unless_role_is_given() {
        let cache = sample();
        // "a" is in "frame" and "panel"; only names and text count.
        assert_eq!(
            find(&cache, &["/w"], "a", "", 10).unwrap(),
            vec!["/b2", "/b1"]
        );
        assert_eq!(
            find(&cache, &["/w"], "pan", "", 10).unwrap(),
            Vec::<&str>::new()
        );
        assert_eq!(locate(&cache, &["/w"], "pan", "", true).unwrap(), None);
        // With `role`, the role filter is exact and the role is searched.
        assert_eq!(
            find(&cache, &["/w"], "pan", "panel", 10).unwrap(),
            vec!["/p"]
        );
        assert_eq!(
            find(&cache, &["/w"], "button", "push button", 10).unwrap(),
            vec!["/b1"]
        );
        assert_eq!(
            find(&cache, &["/w"], "butt", "", 10).unwrap(),
            Vec::<&str>::new()
        );
    }

    /// A web page: the window holds a document named after the page, a
    /// heading, a link whose name has a no-break space, a paragraph with
    /// text only and a button scrolled out of view.
    fn page() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert(
            "/w",
            node("frame", "Çözüm Yöntemleri — Firefox", true, &[], &["/d"]),
        );
        c.insert(
            "/d",
            node(
                "document web",
                "Çözüm Yöntemleri",
                true,
                &[],
                &["/h", "/l", "/para", "/off"],
            ),
        );
        c.insert(
            "/h",
            node("heading", "İKİNCİ Derece Denklemler", true, &[], &[]),
        );
        c.insert(
            "/l",
            node("link", "\u{a0}Sık Sorulan\u{a0} Sorular ", true, &[], &[]),
        );
        let mut para = node("paragraph", "", true, &[], &[]);
        para.text = Some("Bu bölümde \u{fffc} ikinci  dereceden\u{ad} denklemlerin çözümü".into());
        c.insert("/para", para);
        c.insert("/off", node("push button", "13 yanıt", false, &[], &[]));
        c
    }

    #[test]
    fn fold_ignores_case_turkish_i_whitespace_and_invisible_characters() {
        assert_eq!(fold("  İKİNCİ\u{a0}\u{a0}Derece\n"), "ikinci derece");
        assert_eq!(fold("Işık"), "işik");
        assert_eq!(
            fold("a\u{fffc}b soft\u{ad}hy\u{200b}phen"),
            "a b softhyphen"
        );
        assert_eq!(fold("Don\u{2019}t \u{201c}x\u{201d}"), "don't \"x\"");
        assert_eq!(
            unaccent(&fold("Çözüm Yöntemleri ĞÜŞ")),
            "cozum yontemleri gus"
        );
    }

    #[test]
    fn web_names_match_across_case_turkish_i_and_no_break_spaces() {
        let cache = page();
        // Turkish İ lower-cases to i plus a combining dot: still "ikinci".
        assert_eq!(
            locate(&cache, &["/w"], "ikinci derece", "", true).unwrap(),
            Some("/h")
        );
        // No-break spaces and padding do not keep a name from being exact.
        assert_eq!(
            locate(&cache, &["/w"], "sık sorulan sorular", "link", true).unwrap(),
            Some("/l")
        );
        assert_eq!(
            find(&cache, &["/w"], "SIK SORULAN", "", 10).unwrap(),
            vec!["/l"]
        );
        // Text of a paragraph, past its child placeholders and soft hyphens.
        assert_eq!(
            find(&cache, &["/w"], "ikinci dereceden denklemlerin", "", 10).unwrap(),
            vec!["/para"]
        );
    }

    #[test]
    fn page_documents_rank_as_titles() {
        let cache = page();
        // The document is named after the page, like its tab: content first.
        assert_eq!(
            find(&cache, &["/w"], "çözüm", "", 10).unwrap(),
            vec!["/para", "/w", "/d"]
        );
        assert_eq!(
            locate(&cache, &["/w"], "çözüm yöntemleri", "", true).unwrap(),
            Some("/d")
        );
        assert_eq!(
            locate(&cache, &["/w"], "çözüm yöntemleri", "", false).unwrap(),
            None
        );
        assert_eq!(
            locate(&cache, &["/w"], "çözüm", "document web", false).unwrap(),
            Some("/d")
        );
    }

    #[test]
    fn loose_matches_count_only_when_nothing_else_does() {
        let cache = page();
        // Words in any order, accents aside (siblings come reversed, see
        // find_is_depth_first_with_reversed_siblings).
        assert_eq!(
            find(&cache, &["/w"], "denklemler ikinci", "", 10).unwrap(),
            vec!["/para", "/h"]
        );
        assert_eq!(
            locate(&cache, &["/w"], "cozumu", "", true).unwrap(),
            Some("/para")
        );
        // A title's plain match beats a loose match of content.
        assert_eq!(
            find(&cache, &["/w"], "yöntemleri", "", 10).unwrap(),
            vec!["/w", "/d"]
        );
        assert_eq!(
            locate(&cache, &["/w"], "yontemleri", "", true).unwrap(),
            Some("/w")
        );
        // An empty word list matches nothing loosely.
        assert_eq!(
            find(&cache, &["/w"], "zzz", "", 10).unwrap(),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn offscreen_search_reports_only_elements_out_of_view() {
        let mut cache = page();
        assert_eq!(locate(&cache, &["/w"], "13 yanıt", "", true).unwrap(), None);
        // "/gone" was never fetched (hidden): skipped, not asked for.
        cache.get_mut("/d").unwrap().children.push("/gone");
        assert_eq!(
            find_offscreen(&cache, &["/d"], "13 yanit", "", 5),
            vec!["/off"]
        );
        assert_eq!(
            find_offscreen(&cache, &["/d"], "yanıt", "push button", 5),
            vec!["/off"]
        );
        assert!(find_offscreen(&cache, &["/d"], "yanıt", "link", 5).is_empty());
        // Showing matches are not off-screen ones.
        assert!(find_offscreen(&cache, &["/d"], "ikinci", "", 5).is_empty());
        assert_eq!(showing_documents(&cache, &["/w"]), vec!["/d"]);
    }

    #[test]
    fn closest_offers_similar_names_best_first() {
        assert_eq!(
            word_similarity("diferansyel", "diferansiyel"),
            1.0 - 1.0 / 12.0
        );
        assert_eq!(word_similarity("", ""), 1.0);
        let cache = page();
        // Typos: the heading comes closest; titles are left out.
        assert_eq!(
            closest(&cache, &["/w"], "ikinci dereceli denklemlr", 5),
            vec!["/h", "/para"]
        );
        // `role` is not applied: a link offered to a query for a button.
        assert_eq!(closest(&cache, &["/w"], "sorular", 5), vec!["/l"]);
        // Nothing similar: nothing offered.
        assert!(closest(&cache, &["/w"], "watch later", 5).is_empty());
        assert_eq!(closest(&cache, &["/w"], "", 5), Vec::<&str>::new());
    }

    #[test]
    fn window_and_tab_titles_rank_last() {
        let mut cache = sample();
        cache.insert("/t", node("page tab", "Kaydet", true, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/t", "/b1", "/b2", "/h"];
        // find lists titles after the rest, and drops them first.
        assert_eq!(
            find(&cache, &["/w"], "kaydet", "", 10).unwrap(),
            vec!["/b1", "/t"]
        );
        assert_eq!(find(&cache, &["/w"], "kaydet", "", 1).unwrap(), vec!["/b1"]);
        assert_eq!(
            find(&cache, &["/w"], "kaydet", "page tab", 10).unwrap(),
            vec!["/t"]
        );
        // locate takes a content match over an exact title, a title only
        // when nothing else matches, and no title at all with `titles` off.
        assert_eq!(
            locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
            Some("/b1")
        );
        assert_eq!(
            locate(&cache, &["/w"], "ayde", "", true).unwrap(),
            Some("/b1")
        );
        assert_eq!(
            locate(&cache, &["/w"], "win", "", true).unwrap(),
            Some("/w")
        );
        assert_eq!(locate(&cache, &["/w"], "win", "", false).unwrap(), None);
        assert_eq!(
            locate(&cache, &["/w"], "win", "frame", false).unwrap(),
            Some("/w")
        );
        assert_eq!(
            locate(&cache, &["/w"], "kaydet", "page tab", false).unwrap(),
            Some("/t")
        );
        // An exact title beats a partial one.
        cache.insert("/t2", node("page tab", "Kaydet sekmesi", true, &[], &[]));
        cache.insert("/t3", node("page tab", "Sekme", true, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/t2", "/t3"];
        assert_eq!(
            locate(&cache, &["/w"], "sekme", "", true).unwrap(),
            Some("/t3")
        );
    }

    #[test]
    fn every_missing_node_is_reported_in_one_pass() {
        let mut cache = sample();
        cache.insert("/q", node("panel", "", true, &[], &["/c"]));
        cache.get_mut("/w").unwrap().children = vec!["/p", "/q"];
        cache.remove("/b2");
        // Two branches, each with a node not fetched yet.
        let mut lines = Vec::new();
        let missing = walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap_err();
        assert_eq!(missing, vec!["/b2", "/c"]);
        let mut missing = find(&cache, &["/w"], "zz", "", 10).unwrap_err();
        missing.sort();
        assert_eq!(missing, vec!["/b2", "/c"]);
        let mut missing = locate(&cache, &["/w"], "zz", "", true).unwrap_err();
        missing.sort();
        assert_eq!(missing, vec!["/b2", "/c"]);
        let mut missing = first_with_role(&cache, &["/w"], &DOCUMENT_ROLES).unwrap_err();
        missing.sort();
        assert_eq!(missing, vec!["/b2", "/c"]);
        // A match found while nodes are missing is not final yet.
        assert!(locate(&cache, &["/w"], "kaydet", "", true).is_err());
        cache.insert("/b2", node("text", "b2", true, &[], &[]));
        cache.insert("/c", node("push button", "Kaydet", true, &[], &[]));
        assert_eq!(
            locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
            Some("/b1")
        );
    }

    #[test]
    fn first_with_role_finds_the_document_in_document_order() {
        let mut cache = sample();
        cache.insert("/d1", node("document web", "page", true, &[], &[]));
        cache.insert("/d2", node("document web", "hidden page", false, &[], &[]));
        cache.get_mut("/p").unwrap().children = vec!["/b1", "/d2", "/d1"];
        assert_eq!(
            first_with_role(&cache, &["/w"], &DOCUMENT_ROLES).unwrap(),
            Some("/d1")
        );
        assert_eq!(first_with_role(&cache, &["/w"], &["table"]).unwrap(), None);
    }

    #[test]
    fn marks_are_a_windows_interactive_elements_page_ones_flagged() {
        let mut c = Cache::new();
        c.insert(
            "/w",
            node("frame", "Inbox — Firefox", true, &[], &["/tb", "/doc"]),
        );
        c.insert(
            "/w2",
            node("frame", "Other — Firefox", true, &["active"], &[]),
        );
        c.insert("/tb", node("tool bar", "", true, &[], &["/back", "/gone"]));
        let back = with_actions(node("push button", "Back", true, &[], &[]), &["press"]);
        c.insert("/back", back);
        let gone = with_actions(node("push button", "Hidden", false, &[], &[]), &["press"]);
        c.insert("/gone", gone);
        c.insert(
            "/doc",
            node("document web", "Inbox", true, &[], &["/p", "/link"]),
        );
        c.insert(
            "/p",
            node("paragraph", "", true, &[], &["/entry", "/missing"]),
        );
        c.insert("/entry", node("entry", "Search", true, &["editable"], &[]));
        let link = with_actions(node("link", "Home", true, &[], &[]), &["jump"]);
        c.insert("/link", link);
        // "/missing" is not read yet: asked for, with nothing else.
        assert_eq!(mark_candidates(&c, &"/w", 100), Err(vec!["/missing"]));
        c.insert("/missing", node("static", "text", true, &[], &[]));
        assert_eq!(
            mark_candidates(&c, &"/w", 100).unwrap(),
            vec![("/back", false), ("/entry", true), ("/link", true)]
        );
        // Past the nodes it may look through: what it saw, nothing asked.
        c.remove("/missing");
        assert_eq!(
            mark_candidates(&c, &"/w", 2).unwrap(),
            vec![("/back", false)]
        );
        // The window a capture shows: in front, the active one; behind,
        // the one of its title that is not.
        let ws = ["/w", "/w2"];
        assert_eq!(window_titled(&c, &ws, "Inbox — Firefox", false), Some("/w"));
        assert_eq!(window_titled(&c, &ws, "Inbox — Firefox", true), None);
        assert_eq!(
            window_titled(&c, &ws, "Other — Firefox x", true),
            Some("/w2")
        );
        assert_eq!(window_titled(&c, &ws, "Other — Firefox x", false), None);
        assert_eq!(window_titled(&c, &ws, "Settings", true), Some("/w2"));
        assert_eq!(window_titled(&c, &ws, "Settings", false), None);
        assert_eq!(window_titled(&c, &["/w"], "Settings", false), Some("/w"));
        assert_eq!(window_titled(&c, &["/w"], "Settings", true), Some("/w"));
        assert_eq!(window_titled(&c, &["/gone", "/x"], "Settings", true), None);
        // Two of the same title: the active one in front; behind, unsure.
        c.insert("/w3", node("frame", "Other — Firefox", true, &[], &[]));
        let ws = ["/w", "/w2", "/w3"];
        assert_eq!(window_titled(&c, &ws, "Other — Firefox", true), Some("/w2"));
        assert_eq!(
            window_titled(&c, &ws, "Other — Firefox", false),
            Some("/w3")
        );
        c.get_mut("/w2").unwrap().states.clear();
        assert_eq!(window_titled(&c, &ws, "Other — Firefox", false), None);
        assert_eq!(window_titled(&c, &ws, "Other — Firefox", true), None);
    }

    fn with_actions(mut n: Info<&'static str>, actions: &[&str]) -> Info<&'static str> {
        n.actions = actions.iter().map(|a| a.to_string()).collect();
        n
    }

    #[test]
    fn actions_a_role_implies_are_not_listed() {
        let link = with_actions(node("link", "Home", true, &[], &[]), &["jump"]);
        assert_eq!(describe(&link, 1), "[1] link \"Home\"");
        let tab = with_actions(node("page tab", "A", true, &["selected"], &[]), &["switch"]);
        assert_eq!(describe(&tab, 2), "[2] page tab \"A\" {selected}");
        let sec = with_actions(node("section", "", true, &[], &[]), &["click"]);
        assert_eq!(describe(&sec, 3), "[3] section");
        let boxed = with_actions(node("check box", "Bold", true, &[], &[]), &["Toggle"]);
        assert_eq!(describe(&boxed, 4), "[4] check box \"Bold\"");
        // Any other action and the whole list is shown, in order, so the
        // default (the first) stays visible.
        let menu = with_actions(
            node("push button", "Back", true, &[], &[]),
            &["Show Menu", "Press"],
        );
        assert_eq!(
            describe(&menu, 5),
            "[5] push button \"Back\" actions=Show Menu,Press"
        );
        let both = with_actions(
            node("check box", "Edit", true, &[], &[]),
            &["Toggle", "Press"],
        );
        assert_eq!(
            describe(&both, 6),
            "[6] check box \"Edit\" actions=Toggle,Press"
        );
        // Roles that imply nothing list theirs; a label's click is listed.
        let combo = with_actions(node("combo box", "URL", true, &[], &[]), &["activate"]);
        assert_eq!(
            describe(&combo, 7),
            "[7] combo box \"URL\" actions=activate"
        );
        let label = with_actions(node("label", "Share", true, &[], &[]), &["click"]);
        assert_eq!(describe(&label, 8), "[8] label \"Share\" actions=click");
        // A button without any action says so; a section never does.
        let dead = with_actions(node("button", "Menu", true, &[], &[]), &["Set Focus"]);
        assert_eq!(describe(&dead, 9), "[9] button \"Menu\" actions=none");
        let named = node("section", "Player", true, &[], &[]);
        assert_eq!(describe(&named, 10), "[10] section \"Player\"");
    }

    #[test]
    fn text_leaves_repeating_their_parent_are_left_out() {
        let mut c = Cache::new();
        c.insert(
            "/d",
            node(
                "document web",
                "Page",
                true,
                &[],
                &["/h", "/l", "/bar", "/n", "/s"],
            ),
        );
        c.insert("/h", node("heading", "Ölüm Gemisi", true, &[], &["/hs"]));
        let mut hs = node("static", "", true, &[], &[]);
        hs.text = Some("ölüm  gemisi".into());
        c.insert("/hs", hs);
        // A link named after its title and duration: the title node goes.
        c.insert(
            "/l",
            node("link", "MIXXY 1 saat 5 dakika", true, &[], &["/ls"]),
        );
        c.insert("/ls", node("static", "MIXXY", true, &[], &[]));
        // A status bar's count, through a nameless panel the walk lifts.
        let mut bar = node("status bar", "", true, &[], &["/p"]);
        bar.text = Some("3".into());
        c.insert("/bar", bar);
        c.insert("/p", node("panel", "", true, &[], &["/3"]));
        c.insert("/3", node("static", "3", true, &[], &[]));
        // A number inside a longer one is not a repeat; nor is a label
        // with states or actions.
        c.insert("/n", node("button", "13 mesaj", true, &[], &["/1", "/st"]));
        c.insert("/1", node("static", "3", true, &[], &[]));
        c.insert("/st", node("label", "mesaj", true, &["selected"], &[]));
        c.insert("/s", node("section", "Kanal", true, &[], &["/k"]));
        c.insert(
            "/k",
            with_actions(node("static", "Kanal", true, &[], &[]), &["jump"]),
        );
        let got: Vec<&str> = walked(&c, &["/d"], &opts(300))
            .iter()
            .map(|l| l.1)
            .collect();
        assert_eq!(
            got,
            vec!["/d", "/h", "/l", "/bar", "/n", "/1", "/st", "/s", "/k"]
        );
        // find lists the parent alone when both match.
        assert_eq!(find(&c, &["/d"], "ölüm", "", 10).unwrap(), vec!["/h"]);
        assert_eq!(find(&c, &["/d"], "mixxy", "", 10).unwrap(), vec!["/l"]);
        // Asked for by role, the text node is what was asked for.
        assert_eq!(
            find(&c, &["/d"], "mixxy", "static", 10).unwrap(),
            vec!["/ls"]
        );
        // A title parent ranks below other hits: its text node stays.
        let mut c = Cache::new();
        c.insert("/t", node("page tab", "Tümü", true, &[], &["/ts"]));
        c.insert("/ts", node("static", "Tümü", true, &[], &[]));
        assert_eq!(
            find(&c, &["/t"], "tümü", "", 10).unwrap(),
            vec!["/ts", "/t"]
        );
    }

    #[test]
    fn chromium_context_menus_and_do_default_do_not_bloat_the_tree() {
        let mut c = Cache::new();
        let chrome = |n: Info<&'static str>, a: &[&str]| {
            let mut a = a.to_vec();
            a.push("showContextMenu");
            with_actions(n, &a)
        };
        c.insert(
            "/f",
            chrome(node("frame", "App", true, &[], &["/p1"]), &["doDefault"]),
        );
        c.insert(
            "/p1",
            chrome(node("panel", "", true, &[], &["/p2"]), &["doDefault"]),
        );
        c.insert(
            "/p2",
            chrome(node("panel", "", true, &[], &["/d"]), &["doDefault"]),
        );
        c.insert(
            "/d",
            chrome(
                node("document web", "Chat", true, &[], &["/s", "/b"]),
                &["doDefault"],
            ),
        );
        c.insert("/s", chrome(node("section", "", true, &[], &["/t"]), &[]));
        c.insert(
            "/t",
            chrome(
                node("toggle button", "Kanallar", true, &[], &[]),
                &["check"],
            ),
        );
        c.insert(
            "/b",
            chrome(node("button", "Menü", true, &[], &[]), &["press"]),
        );
        // Nameless sections are boring on Linux too.
        let o = WalkOpts {
            boring_roles: &["filler", "panel", "section"],
            ..opts(300)
        };
        assert_eq!(
            walked(&c, &["/f"], &o),
            vec![(1, "/f"), (2, "/d"), (3, "/t"), (3, "/b")]
        );
        assert_eq!(describe(&c["/f"], 1), "[1] frame \"App\"");
        assert_eq!(describe(&c["/d"], 2), "[2] document web \"Chat\"");
        assert_eq!(
            describe(&c["/t"], 3),
            "[3] toggle button \"Kanallar\" actions=check"
        );
        assert_eq!(describe(&c["/b"], 4), "[4] button \"Menü\"");
    }

    #[test]
    fn focus_lines_leave_out_the_focused_state() {
        let n = node("entry", "To", true, &["focused", "editable"], &[]);
        assert_eq!(describe_focused(&n, 3), "[3] entry \"To\" {editable}");
        assert_eq!(describe(&n, 3), "[3] entry \"To\" {focused,editable}");
        let only = node("document web", "Page", true, &["focused"], &[]);
        assert_eq!(describe_focused(&only, 4), "[4] document web \"Page\"");
    }

    #[test]
    fn long_titles_are_cut_in_notes() {
        assert_eq!(short_title("Kate"), "'Kate'");
        let long = "x".repeat(100);
        assert_eq!(short_title(&long), format!("'{}'…", "x".repeat(80)));
        // The quoted part of a cut title is a substring of it, so it can
        // be passed back as `window`.
        let title = format!("{} — Mozilla Firefox", "Jahrein ChatGPT ".repeat(6));
        let note = short_title(&title);
        let quoted = note.strip_suffix('…').unwrap();
        let quoted = &quoted[1..quoted.len() - 1];
        assert!(title.to_lowercase().contains(&quoted.to_lowercase()));
        assert_eq!(
            short_title(&"ı".repeat(80)),
            format!("'{}'", "ı".repeat(80))
        );
    }

    /// (depth, id) of the walk's node lines.
    fn walked(
        cache: &Cache<&'static str>,
        roots: &[&'static str],
        o: &WalkOpts,
    ) -> Vec<(usize, &'static str)> {
        let mut lines = Vec::new();
        walk(cache, roots, 1, o, None, &mut lines).unwrap();
        lines
            .iter()
            .filter_map(|l| match l {
                Line::Node { depth, id } => Some((*depth, *id)),
                _ => None,
            })
            .collect()
    }

    /// A Firefox page in miniature: nameless landmarks and forms around
    /// content, labels around same-named buttons, nameless images inside
    /// buttons, empty scroll panes.
    fn web_page() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert(
            "/doc",
            with_actions(
                node("document web", "Page", true, &[], &["/lm", "/sp", "/nav"]),
                &["click"],
            ),
        );
        c.insert(
            "/lm",
            node("landmark", "", true, &[], &["/form", "/lab2", "/sec"]),
        );
        c.insert("/form", node("form", "", true, &[], &["/lab"]));
        c.insert("/lab", node("label", "Like", true, &[], &["/btn"]));
        c.insert(
            "/btn",
            with_actions(node("button", "Like", true, &[], &["/img"]), &["press"]),
        );
        c.insert("/img", node("image", "", true, &[], &[]));
        c.insert(
            "/lab2",
            with_actions(node("label", "Share", true, &[], &["/btn2"]), &["click"]),
        );
        c.insert(
            "/btn2",
            with_actions(node("button", "Share", true, &[], &[]), &["press"]),
        );
        c.insert(
            "/sec",
            with_actions(node("section", "", true, &[], &["/sep"]), &["click"]),
        );
        c.insert("/sep", node("separator", "", true, &[], &[]));
        c.insert("/sp", node("scroll pane", "", true, &[], &[]));
        c.insert("/nav", node("landmark", "Navigation", true, &[], &["/p"]));
        c.insert("/p", node("paragraph", "", true, &[], &["/link"]));
        c.insert(
            "/link",
            with_actions(node("link", "Home", true, &[], &[]), &["jump"]),
        );
        c
    }

    #[test]
    fn walk_folds_wrappers_and_drops_empty_leaves() {
        let cache = web_page();
        let o = WalkOpts {
            boring_roles: &["section", "panel"],
            ..opts(300)
        };
        assert_eq!(
            walked(&cache, &["/doc"], &o),
            vec![
                (1, "/doc"),
                // landmark and form lifted; the label merged into its button;
                // the nameless image inside it dropped.
                (2, "/btn"),
                // A label with an action of its own stays.
                (2, "/lab2"),
                (3, "/btn2"),
                // A section with an action stays; its empty separator goes.
                (2, "/sec"),
                // The empty scroll pane is gone; a named landmark stays,
                // the text-free paragraph in it is lifted.
                (2, "/nav"),
                (3, "/link"),
            ]
        );
    }

    #[test]
    fn wrappers_with_something_to_show_are_kept() {
        let mut cache = web_page();
        // Text, states or a differently named child keep them.
        cache.get_mut("/lm").unwrap().text = Some("Intro \u{FFFC}".into());
        cache.get_mut("/form").unwrap().states = vec!["focused"];
        cache.get_mut("/lab").unwrap().name = "Like this".into();
        cache.get_mut("/sp").unwrap().states = vec!["focused"];
        let o = WalkOpts {
            boring_roles: &["section", "panel"],
            ..opts(300)
        };
        let got = walked(&cache, &["/doc"], &o);
        for id in ["/lm", "/form", "/lab", "/btn", "/sp"] {
            assert!(got.iter().any(|(_, i)| *i == id), "{id} missing: {got:?}");
        }
        assert!(!got.iter().any(|(_, i)| *i == "/img"));
    }

    #[test]
    fn empty_leaves_are_kept_when_their_children_were_not_walked() {
        let mut cache = web_page();
        cache.get_mut("/sep").unwrap().children = vec!["/link"];
        // At the depth limit its child is not walked: the separator stays,
        // so its subtree can still be expanded by id.
        let shallow = WalkOpts {
            max_depth: 1,
            ..opts(300)
        };
        assert_eq!(walked(&cache, &["/sep"], &shallow), vec![(1, "/sep")]);
        // Same when the budget ran out on it.
        assert_eq!(walked(&cache, &["/sep"], &opts(1)), vec![(1, "/sep")]);
        assert_eq!(
            walked(&cache, &["/sep"], &opts(300)),
            vec![(1, "/sep"), (2, "/link")]
        );
        cache.get_mut("/sep").unwrap().children = vec![];
        assert_eq!(walked(&cache, &["/sep"], &shallow), vec![]);
    }

    #[test]
    fn find_output_uses_the_same_action_rules() {
        let cache = web_page();
        let printed: Vec<Printed<&str>> = ["/link", "/lab2", "/btn2"]
            .iter()
            .enumerate()
            .map(|(k, id)| Printed::Node {
                depth: 0,
                rid: k as u64 + 1,
                info: &cache[id],
            })
            .collect();
        assert_eq!(
            format(&printed),
            "[1] link \"Home\"\n[2] label \"Share\" actions=click\n[3] button \"Share\""
        );
    }

    fn texted(
        role: &str,
        name: &str,
        text: Option<&str>,
        kids: &[&'static str],
    ) -> Info<&'static str> {
        let mut n = node(role, name, true, &[], kids);
        n.text = text.map(str::to_string);
        n
    }

    /// A page as Firefox exposes it: the document's text is one U+FFFC per
    /// child element; a paragraph's text has its links as U+FFFC.
    fn page_text() -> Cache<&'static str> {
        let mut c = Cache::new();
        c.insert(
            "/doc",
            texted(
                "document web",
                "Page",
                Some("\u{FFFC}\u{FFFC}\u{FFFC}"),
                &["/h", "/p", "/ul"],
            ),
        );
        c.insert("/h", texted("heading", "Title", Some("Title"), &[]));
        c.insert(
            "/p",
            texted(
                "paragraph",
                "",
                Some("Read \u{FFFC} or \u{FFFC}\u{FFFC}."),
                &["/a", "/b", "/img"],
            ),
        );
        c.insert("/a", texted("link", "the docs", Some("the docs"), &[]));
        c.insert("/b", texted("link", "", Some("\u{FFFC}"), &["/bimg"]));
        c.insert("/bimg", texted("image", "logo", None, &[]));
        c.insert("/img", texted("image", "star", None, &[]));
        c.insert(
            "/ul",
            texted("list", "", Some("\u{FFFC}\u{FFFC}"), &["/li1", "/li2"]),
        );
        c.insert("/li1", texted("list item", "", Some("• one"), &[]));
        c.insert("/li2", texted("list item", "", Some("• two"), &[]));
        c
    }

    #[test]
    fn password_fields_show_no_text_anywhere() {
        let mut c = Cache::new();
        c.insert(
            "/form",
            texted(
                "form",
                "",
                Some("User \u{FFFC} Pass \u{FFFC}"),
                &["/u", "/pw"],
            ),
        );
        c.insert("/u", texted("entry", "User", Some("ahmet"), &[]));
        c.insert("/pw", texted("password text", "Pass", Some("hunter2"), &[]));
        let pw = &c["/pw"];
        assert_eq!(describe(pw, 5), "[5] password text \"Pass\"");
        assert_eq!(text_preview(pw, 80), "");
        // A search for the secret does not find the field (no oracle).
        assert_eq!(
            find(&c, &["/form"], "hunter", "", 10).unwrap(),
            Vec::<&str>::new()
        );
        assert_eq!(
            find(&c, &["/form"], "pass", "", 10).unwrap(),
            vec!["/form", "/pw"]
        );
        assert_eq!(
            container_text(&c, &"/form", 1000).unwrap(),
            "User ahmet Pass"
        );
        // The ordinary field still shows its text.
        assert!(describe(&c["/u"], 4).contains("text=\"ahmet\""));
    }

    #[test]
    fn container_text_reads_children_in_place_of_placeholders() {
        let cache = page_text();
        assert!(has_embedded_objects(cache["/doc"].text.as_deref().unwrap()));
        assert_eq!(
            container_text(&cache, &"/doc", 1000).unwrap(),
            "Title\nRead the docs or logo star.\n• one\n• two"
        );
        // Cut at the limit.
        assert_eq!(container_text(&cache, &"/doc", 8).unwrap(), "Title\nRe");
        // A container without text reads as its children.
        let mut cache = page_text();
        cache.get_mut("/ul").unwrap().text = None;
        assert_eq!(
            container_text(&cache, &"/ul", 1000).unwrap(),
            "• one\n• two"
        );
    }

    #[test]
    fn chromium_text_leaves_its_text_already_holds_are_read_once() {
        let mut c = Cache::new();
        let mut row = node("section", "", true, &[], &["/name", "/time"]);
        // Chromium puts its text leaves' words in the parent's text.
        row.text = Some("Arda Atlı 03:05".into());
        c.insert("/row", row);
        let mut name = node("static", "", true, &[], &[]);
        name.text = Some("Arda Atlı".into());
        c.insert("/name", name);
        c.insert("/time", node("static", "03:05", true, &[], &[]));
        assert_eq!(
            container_text(&c, &"/row", 1000).unwrap(),
            "Arda Atlı 03:05"
        );
        // A leaf the text does not hold is still read.
        c.get_mut("/time").unwrap().name = "04:10".into();
        assert_eq!(
            container_text(&c, &"/row", 1000).unwrap(),
            "Arda Atlı 03:05 04:10"
        );
    }

    #[test]
    fn chromium_objects_take_the_embedded_characters_text_leaves_do_not() {
        // Chromium: the leaves' words are in the row's text, the avatar is
        // the one U+FFFC.
        let mut c = Cache::new();
        c.insert(
            "/row",
            texted(
                "section",
                "",
                Some("Arda Atl\u{FFFC}03:05"),
                &["/name", "/img", "/time"],
            ),
        );
        c.insert("/name", texted("static", "", Some("Arda Atl"), &[]));
        c.insert("/img", node("image", "avatar", true, &[], &[]));
        c.insert("/time", texted("static", "", Some("03:05"), &[]));
        assert_eq!(
            container_text(&c, &"/row", 1000).unwrap(),
            "Arda Atl avatar 03:05"
        );
        // Firefox: one U+FFFC per child, a label among them; its words
        // appearing in the text elsewhere do not move the others.
        let mut c = Cache::new();
        c.insert(
            "/p",
            texted(
                "paragraph",
                "",
                Some("Pass \u{FFFC} \u{FFFC}"),
                &["/l", "/e"],
            ),
        );
        c.insert("/l", texted("label", "", Some("Pass"), &[]));
        c.insert("/e", texted("entry", "", Some("secret-ish"), &[]));
        assert_eq!(
            container_text(&c, &"/p", 1000).unwrap(),
            "Pass Pass secret-ish"
        );
    }

    #[test]
    fn container_text_reports_missing_nodes() {
        let mut cache = page_text();
        cache.remove("/a");
        cache.remove("/li2");
        let mut missing = container_text(&cache, &"/doc", 1000).unwrap_err();
        missing.sort();
        assert_eq!(missing, vec!["/a", "/li2"]);
    }

    #[test]
    fn repr_matches_python() {
        assert_eq!(py_repr("a — b"), "'a — b'");
        assert_eq!(py_repr("it's"), "\"it's\"");
        assert_eq!(py_repr("a'b\"c"), "'a\\'b\"c'");
        assert_eq!(py_repr("x\ty"), "'x\\ty'");
    }

    /// (depth, id) of the node lines of a walk that may start `after`.
    fn walked_after(
        cache: &Cache<&'static str>,
        roots: &[&'static str],
        o: &WalkOpts,
        after: Option<&'static str>,
    ) -> (Vec<(usize, &'static str)>, Walked) {
        let mut lines = Vec::new();
        let w = walk(cache, roots, 1, o, after.as_ref(), &mut lines).unwrap();
        let nodes = lines
            .iter()
            .filter_map(|l| match l {
                Line::Node { depth, id } => Some((*depth, *id)),
                _ => None,
            })
            .collect();
        (nodes, w)
    }

    #[test]
    fn a_cut_walk_continues_after_its_last_element_to_the_end() {
        let cache = web_page();
        let o = |budget| WalkOpts {
            boring_roles: &["section", "panel"],
            ..opts(budget)
        };
        let (full, _) = walked_after(&cache, &["/doc"], &o(300), None);
        // Pages of two lines, each after the last element of the one before.
        let mut paged = Vec::new();
        let mut after = None;
        loop {
            let (page, w) = walked_after(&cache, &["/doc"], &o(2), after);
            assert!(w.after_found);
            paged.extend(page.iter().copied());
            if !w.truncated {
                break;
            }
            after = Some(page.last().unwrap().1);
        }
        assert_eq!(paged, full);
        // An element no longer in the tree is reported.
        let (page, w) = walked_after(&cache, &["/doc"], &o(2), Some("/gone"));
        assert!(page.is_empty() && !w.after_found);
    }

    #[test]
    fn interactive_walk_keeps_operable_elements_under_named_ancestors() {
        let mut c = web_page();
        // A named list item around one same-named link says nothing; a
        // named list with two items is context; a section's click is no
        // reason to list it.
        c.insert("/nav", node("landmark", "Navigation", true, &[], &["/l"]));
        c.insert("/l", node("list", "Menu", true, &[], &["/li", "/li2"]));
        c.insert("/li", node("list item", "Home", true, &[], &["/link"]));
        c.insert("/li2", node("list item", "", true, &[], &["/txt", "/chk"]));
        c.insert("/txt", node("static", "Plain text", true, &[], &[]));
        let mut chk = node("static", "Remember", true, &[], &[]);
        chk.operable = true;
        c.insert("/chk", chk);
        let o = WalkOpts {
            boring_roles: &["section", "panel"],
            interactive: true,
            ..opts(300)
        };
        assert_eq!(
            walked_after(&c, &["/doc"], &o, None).0,
            vec![
                (1, "/doc"),
                (2, "/btn"),
                (2, "/lab2"),
                (3, "/btn2"),
                (2, "/l"),
                (3, "/link"),
                (3, "/chk"),
            ]
        );
        assert!(!interactive(&c["/sec"]));
        assert!(interactive(&with_actions(
            node("section", "", true, &[], &[]),
            &["click", "expand"]
        )));
        assert!(interactive(&node("text", "", true, &["editable"], &[])));
    }

    fn printed_nodes<'a>(infos: &'a [Info<&'static str>]) -> Vec<Printed<'a, &'static str>> {
        let mut out = vec![Printed::Raw("app".into())];
        out.extend(infos.iter().enumerate().map(|(k, info)| Printed::Node {
            depth: 1,
            rid: k as u64 + 1,
            info,
        }));
        out
    }

    #[test]
    fn capped_format_cuts_at_whole_lines_and_names_the_last_element() {
        let infos: Vec<Info<&str>> = ["Alpha", "Beta", "Gamma", "Delta"]
            .iter()
            .enumerate()
            .map(|(k, n)| {
                node(
                    "label",
                    n,
                    true,
                    if k % 2 == 0 { &["focused"] } else { &[] },
                    &[],
                )
            })
            .collect();
        let items = printed_nodes(&infos);
        let all = format(&items);
        let c = format_capped(&items, 0);
        assert_eq!(
            (c.text.as_str(), c.last, c.left),
            (all.as_str(), Some(4), 0)
        );
        // "app" and the first two lines fit in 60 characters.
        let c = format_capped(&items, 60);
        assert_eq!(c.text.lines().count(), 3, "{}", c.text);
        assert!(c.text.chars().count() <= 60);
        assert_eq!((c.last, c.left), (Some(2), 2));
        // At least one element, however small the cap.
        let c = format_capped(&items, 1);
        assert_eq!((c.last, c.left), (Some(1), 3));
        // A folded run is one line: kept or cut whole.
        let plain: Vec<Info<&str>> = ["a", "b", "c"]
            .iter()
            .map(|n| node("list item", n, true, &[], &[]))
            .collect();
        let items = printed_nodes(&plain);
        let c = format_capped(&items, 5);
        assert_eq!((c.last, c.left), (Some(3), 0));
    }

    #[test]
    fn fingerprint_follows_visible_content_only() {
        let cache = sample();
        let fp = fingerprint(&cache, &["/w"]);
        assert_eq!(fp, fingerprint(&sample(), &["/w"]));
        let mut renamed = sample();
        renamed.get_mut("/b1").unwrap().name = "Save".into();
        assert_ne!(fp, fingerprint(&renamed, &["/w"]));
        let mut texted = sample();
        texted.get_mut("/b2").unwrap().text = Some("more".into());
        assert_ne!(fp, fingerprint(&texted, &["/w"]));
        // The hidden button may change freely.
        let mut hidden = sample();
        hidden.get_mut("/h").unwrap().name = "other".into();
        assert_eq!(fp, fingerprint(&hidden, &["/w"]));
    }

    #[test]
    fn steady_fingerprint_ignores_clocks_media_and_live_regions() {
        let page = |clock: &str, log: &str, heading: &str| {
            let mut c = Cache::new();
            c.insert(
                "/d",
                node(
                    "document web",
                    "News",
                    true,
                    &[],
                    &["/h", "/t", "/log", "/v"],
                ),
            );
            c.insert("/h", node("heading", heading, true, &[], &[]));
            let mut t = node("label", "", true, &[], &[]);
            t.text = Some(clock.into());
            c.insert("/t", t);
            c.insert("/log", node("log", "", true, &[], &["/e"]));
            c.insert("/e", node("paragraph", log, true, &[], &[]));
            c.insert("/v", node("video", "", true, &[], &[]));
            c
        };
        let sfp = |c: &Cache<&'static str>, r: &[&'static str]| steady_fingerprint(c, r).unwrap();
        let fp = sfp(&page("12:04:59", "a", "Top"), &["/d"]);
        // The clock ticked and the log grew: the same page.
        assert_eq!(fp, sfp(&page("12:05:00", "b", "Top"), &["/d"]));
        assert_ne!(
            fingerprint(&page("12:04:59", "a", "Top"), &["/d"]),
            fingerprint(&page("12:05:00", "b", "Top"), &["/d"])
        );
        // Its real content changed.
        assert_ne!(fp, sfp(&page("12:04:59", "a", "Bottom"), &["/d"]));
        // A live region going away changes it too.
        let mut gone = page("12:04:59", "a", "Top");
        gone.get_mut("/d").unwrap().children.pop();
        assert_ne!(fp, sfp(&gone, &["/d"]));
        // Elements not read yet are named, for reading them.
        let mut short = page("12:04:59", "a", "Top");
        short.remove("/h");
        assert_eq!(
            steady_fingerprint(&short, &["/d"]).unwrap_err().1,
            vec!["/h"]
        );
        assert_eq!(digits_folded("3 of 120, 4.5 s"), "0 of 0, 0.0 s");
    }

    #[test]
    fn dialog_buttons_named_button_are_listed() {
        // Kate's save prompt (Qt 6): "button" roles in a panel, a hidden tree.
        let mut c = Cache::new();
        c.insert(
            "/d",
            node("dialog", "Close — Kate", true, &[], &["/l", "/t", "/p"]),
        );
        c.insert("/l", node("label", "Save changes?", true, &[], &[]));
        c.insert("/t", node("tree", "", false, &[], &[]));
        c.insert("/p", node("panel", "", true, &[], &["/s", "/x", "/c"]));
        c.insert("/s", node("button", "Save", true, &[], &[]));
        c.insert("/x", node("button", "Discard", true, &[], &[]));
        c.insert("/c", node("button", "Cancel", true, &[], &[]));
        let (l, _) = surface_entries(&c, &"/d", Surface::Dialog);
        assert_eq!(l.entries, vec!["/s", "/x", "/c"]);
        assert_eq!(l.message.as_deref(), Some("Save changes?"));
    }

    #[test]
    fn surface_entries_skip_hidden_and_submenus_and_put_buttons_first() {
        let mut c = Cache::new();
        c.insert(
            "/m",
            node("popup menu", "", true, &[], &["/a", "/sep", "/sub", "/h"]),
        );
        c.insert("/a", node("menu item", "&Copy", true, &[], &[]));
        c.insert("/sep", node("separator", "", true, &[], &[]));
        c.insert("/sub", node("menu", "More", true, &[], &["/inner"]));
        c.insert("/h", node("menu item", "Hidden", false, &[], &[]));
        let (l, missing) = surface_entries(&c, &"/m", Surface::Menu);
        assert_eq!(l.entries, vec!["/a", "/sub"]);
        assert!(missing.is_empty());
        c.insert(
            "/d",
            node("dialog", "Quit?", true, &[], &["/q", "/f", "/box"]),
        );
        c.insert("/q", node("label", "Really quit?", true, &[], &[]));
        c.insert("/f", node("check box", "Don't ask again", true, &[], &[]));
        c.insert("/box", node("panel", "", true, &[], &["/ok", "/no"]));
        c.insert("/ok", node("push button", "Quit", true, &[], &[]));
        let (l, missing) = surface_entries(&c, &"/d", Surface::Dialog);
        assert_eq!(l.entries, vec!["/ok", "/f"]);
        assert_eq!(l.message.as_deref(), Some("Really quit?"));
        assert_eq!(missing, vec!["/no"]);
    }

    #[test]
    fn a_dialogs_last_button_group_comes_first_and_views_are_not_looked_into() {
        let mut c = Cache::new();
        c.insert(
            "/d",
            node(
                "dialog",
                "Open File",
                true,
                &[],
                &["/tb", "/crumbs", "/files", "/name", "/box"],
            ),
        );
        c.insert("/tb", node("tool bar", "", true, &[], &["/back"]));
        c.insert("/crumbs", node("panel", "", true, &[], &["/home", "/docs"]));
        c.insert("/home", node("push button", "home", true, &[], &[]));
        c.insert("/docs", node("push button", "docs", true, &[], &[]));
        c.insert("/files", node("list", "", true, &[], &["/f1", "/f2"]));
        c.insert("/name", node("text", "", true, &["editable"], &[]));
        c.insert("/box", node("panel", "", true, &[], &["/open", "/cancel"]));
        c.insert("/open", node("push button", "Open", true, &[], &[]));
        c.insert("/cancel", node("push button", "Cancel", true, &[], &[]));
        let (l, missing) = surface_entries(&c, &"/d", Surface::Dialog);
        // The tool bar's and the list's children are neither entries nor
        // missing: not read.
        assert!(missing.is_empty(), "{missing:?}");
        assert_eq!(
            l.entries,
            vec!["/open", "/cancel", "/home", "/docs", "/name"]
        );
        assert!(l.views && l.maybe_file_dialog(&c[&"/d"]));
        // Without a view, no file dialog; one button group keeps its order.
        c.get_mut("/d").unwrap().children = vec!["/box"];
        let (l, _) = surface_entries(&c, &"/d", Surface::Dialog);
        assert_eq!(l.entries, vec!["/open", "/cancel"]);
        assert!(!l.maybe_file_dialog(&c[&"/d"]));
        let chooser = node("file chooser", "Open", true, &[], &[]);
        assert!(l.maybe_file_dialog(&chooser));
        assert_eq!(
            file_dialog_line(&c[&"/d"]),
            "file dialog 'Open File' (use file_dialog)"
        );
    }

    #[test]
    fn a_surface_line_names_roles_once_and_is_capped() {
        let root = node("popup menu", "", true, &[], &[]);
        let items: Vec<Info<&str>> = (0..20)
            .map(|i| node("menu item", &format!("Entry {i}"), true, &[], &[]))
            .collect();
        let entries: Vec<(u64, &Info<&str>)> = items
            .iter()
            .enumerate()
            .map(|(i, n)| (i as u64 + 1, n))
            .collect();
        let line = surface_line(&root, Surface::Menu, None, &entries);
        assert!(
            line.starts_with("popup menu (20 entries): [1] \"Entry 0\" [2] \"Entry 1\""),
            "{line}"
        );
        assert!(line.ends_with("[12] \"Entry 11\" … +8 more"), "{line}");
        let long: Vec<Info<&str>> = (0..10)
            .map(|i| {
                node(
                    "push button",
                    &format!("{i}{}", "x".repeat(200)),
                    true,
                    &[],
                    &[],
                )
            })
            .collect();
        let entries: Vec<(u64, &Info<&str>)> = long.iter().map(|n| (1, n)).collect();
        let dialog = node("alert", "Error", true, &[], &[]);
        let line = surface_line(&dialog, Surface::Dialog, Some("Disk full"), &entries);
        assert!(
            line.starts_with("alert 'Error': \"Disk full\" [1] push button \"0x"),
            "{line}"
        );
        assert!(line.chars().count() < SURFACE_CHARS + 40, "{line}");
        assert!(line.ends_with("more"), "{line}");
    }
}
