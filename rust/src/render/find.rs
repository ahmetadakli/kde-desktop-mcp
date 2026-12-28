//! find: every match, also those scrolled out of view.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::describe::echoes_parent;
use crate::render::locate::{
    CLOSE_NAMED, IN_DIALOG, IN_PAGE, WINDOW_BUTTON, WINDOW_BUTTON_NAMES, button_named,
    window_buttons,
};
use crate::render::nodes::{done, get};
use crate::render::query::{LOOSE_RANK, Query, is_title, matches, rank};
use crate::render::roles::{PAGE_ROLE, TAB_STRIP_ROLE, is_dialog};

/// Characters of an element's text a search reads (a paragraph's first few
/// sentences).
pub const FIND_TEXT_LIMIT: usize = 1000;

pub const FIND_MAX_SEEN: usize = 20000;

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
