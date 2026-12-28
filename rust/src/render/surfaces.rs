//! An opened menu, list or dialog as a line with its entries.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::find::FIND_MAX_SEEN;
use crate::render::menu::MENU_ITEM_ROLES;
use crate::render::nodes::get;
use crate::render::roles::{DIALOG_BUTTON_ROLES, DIALOG_ROLES, role_in};
use crate::render::text::{first_chars, fold, json_str, py_repr};
use crate::render::walk::LABEL_ROLES;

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
