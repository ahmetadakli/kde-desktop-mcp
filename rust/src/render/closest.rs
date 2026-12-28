//! Similar names to offer when nothing matches.

use std::hash::Hash;

use crate::backend::Cache;
use crate::render::describe::text_preview;
use crate::render::find::FIND_MAX_SEEN;
use crate::render::nodes::push_showing;
use crate::render::query::{Query, is_title};
use crate::render::text::{fold, unaccent};

/// Similarity of two words, 0 to 1: one minus their edit distance over the
/// longer length.
pub(super) fn word_similarity(a: &str, b: &str) -> f32 {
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
