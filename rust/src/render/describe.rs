//! One element as a line: role, name, states, actions, text.

use crate::backend::Info;
use crate::render::text::{EMBEDDED_OBJECT, first_chars, fold, json_str, py_repr};
use crate::render::walk::LABEL_ROLES;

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
pub(super) struct Implied {
    pub(super) roles: &'static [&'static str],
    pub(super) actions: &'static [&'static str],
    pub(super) expected: bool,
}

pub(super) const IMPLIED_ACTIONS: [Implied; 8] = [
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

pub(super) fn short_name<Id>(info: &Info<Id>) -> String {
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
pub(super) fn plain<Id>(info: &Info<Id>) -> bool {
    let (txt, _) = line_text(info);
    info.states.is_empty() && (txt.is_empty() || txt == short_name(info))
}
