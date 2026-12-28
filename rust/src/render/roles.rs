//! Role names: groups of them, synonyms, comparing.

use crate::backend::Info;
use crate::render::describe::{IMPLIED_ACTIONS, listed_actions, shown_actions};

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

/// Roles of a window that is a dialog: its elements beat those of the
/// app's other windows (see `locate_all`).
pub(super) const DIALOG_ROLES: [&str; 4] = ["dialog", "alert", "file chooser", "color chooser"];

/// Whether `info` is a field one types into: its text is what it holds,
/// not a label.
pub(super) fn editable<Id>(info: &Info<Id>) -> bool {
    info.states.contains(&"editable")
        || ["entry", "password text", "edit"].contains(&info.role.as_str())
}

/// Whether `info` is a dialog window (DIALOG_ROLES).
pub fn is_dialog<Id>(info: &Info<Id>) -> bool {
    DIALOG_ROLES.contains(&info.role.as_str())
}

/// Roles of a browser's page, whose elements beat the browser's own
/// (`locate_all`), and of the tab strip that marks a window as a browser's.
/// AT-SPI names only: UIA calls an office document and a ribbon the same
/// as a page and a tab strip.
pub(super) const PAGE_ROLE: &str = "document web";

pub(super) const TAB_STRIP_ROLE: &str = "page tab list";

/// Roles of the page or document inside an app window: a browser tab's web
/// page, an office document.
pub const DOCUMENT_ROLES: [&str; 3] = ["document web", "document frame", "document"];

/// Roles of a dialog's buttons, listed before its other controls.
/// AT-SPI 2.5x names a push button's role "button" (Qt 6 dialogs).
pub(super) const DIALOG_BUTTON_ROLES: [&str; 3] = ["push button", "button", "toggle button"];
