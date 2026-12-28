//! Looking nodes up in the cache, and collecting the ones still to fetch.

use std::hash::Hash;

use crate::backend::{Cache, Info};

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
pub(super) fn get<'a, Id: Clone + Eq + Hash>(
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
pub(super) fn done<T, Id>(value: T, missing: Vec<Id>) -> Result<T, Vec<Id>> {
    if missing.is_empty() {
        Ok(value)
    } else {
        Err(missing)
    }
}

/// The visible children of a node (or the visible `roots`), reversed so
/// that popping a stack visits them in document order.
pub(super) fn push_showing<'a, Id: Clone + Eq + Hash>(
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
