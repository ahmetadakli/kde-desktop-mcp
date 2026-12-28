//! Hashes of what an app shows, to tell whether it changed.

use std::hash::Hash;

use crate::backend::Cache;
use crate::render::find::FIND_MAX_SEEN;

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
pub(super) fn digits_folded(s: &str) -> String {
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
