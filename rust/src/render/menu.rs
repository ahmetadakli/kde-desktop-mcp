//! Menu bars, menu entries and paths.

use std::hash::Hash;

use serde_json::Value as Json;

use crate::backend::{Cache, Info};
use crate::render::find::FIND_MAX_SEEN;
use crate::render::nodes::{done, get};
use crate::render::roles::role_in;
use crate::render::text::json_str;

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
