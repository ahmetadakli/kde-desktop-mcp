//! Picking windows and documents among an app's roots.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::find::FIND_MAX_SEEN;
use crate::render::nodes::{done, push_showing};
use crate::render::roles::DOCUMENT_ROLES;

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
