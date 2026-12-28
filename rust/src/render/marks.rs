//! Elements a screenshot numbers.

use std::hash::Hash;

use crate::backend::Cache;
use crate::render::nodes::{done, push_showing};
use crate::render::roles::{DOCUMENT_ROLES, TITLE_ROLES, interactive};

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
