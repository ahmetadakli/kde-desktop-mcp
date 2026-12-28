//! Whether an element matches a query, and how well.

use crate::backend::Info;
use crate::render::describe::text_preview;
use crate::render::find::FIND_TEXT_LIMIT;
use crate::render::roles::{TITLE_ROLES, editable, role_matches};
use crate::render::text::{fold, unaccent};

/// How an element matches a query, best first.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(super) enum Hit {
    /// The name equals the query (`fold`ed).
    Exact,
    /// The text, not the name, equals the query: below a name that does
    /// (a page's button named "close Kapat" showing "Kapat" against a
    /// button named "Kapat").
    TextExact,
    /// Name or text contains the query; with `role` given, the role too.
    Partial,
    /// Without accents, name or text contain every word of the query, in
    /// any order ("cozum yontemleri" for "Çözüm Yöntemleri"). Counts only
    /// when nothing matches otherwise.
    Loose,
}

/// A query as the matching compares it.
pub(super) struct Query {
    /// `fold`ed.
    pub(super) text: String,
    /// The words of `text`, `unaccent`ed, for `Hit::Loose`.
    pub(super) words: Vec<String>,
}

impl Query {
    pub(super) fn new(query: &str) -> Self {
        let text = fold(query);
        let words = unaccent(&text)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(str::to_string)
            .collect();
        Query { text, words }
    }
}

/// Whether `info` matches query `q` and the `role` filter (`role_matches`).
/// The role name is searched only when `role` is given: otherwise a short
/// query ("a") would match every frame, panel and alert.
pub(super) fn matches<Id>(info: &Info<Id>, q: &Query, role: &str) -> Option<Hit> {
    if !role_matches(&info.role, role) {
        return None;
    }
    let name = fold(&info.name);
    if name == q.text {
        return Some(Hit::Exact);
    }
    // A button showing "+" as its text, named "Artır": exact too. Not a
    // field holding the query: after typing "Ara" into a search box, the
    // button named "Ara" is still the one meant.
    let text = fold(&text_preview(info, FIND_TEXT_LIMIT));
    if !q.text.is_empty() && text == q.text && !editable(info) {
        return Some(Hit::TextExact);
    }
    let mut hay = name;
    hay.push(' ');
    hay.push_str(&text);
    if !role.is_empty() {
        hay.push(' ');
        hay.push_str(&info.role);
    }
    if hay.contains(&q.text) {
        return Some(Hit::Partial);
    }
    let hay = unaccent(&hay);
    (!q.words.is_empty() && q.words.iter().all(|w| hay.contains(w.as_str()))).then_some(Hit::Loose)
}

/// How well `label` (a field's label, placeholder or description) names
/// `query`, as `matches` compares a name: 0 equal, 1 containing it, 2 all
/// its words without accents; None when it does not.
pub fn label_rank(label: &str, query: &str) -> Option<u8> {
    let q = Query::new(query);
    if q.text.is_empty() {
        return None;
    }
    let label = fold(label);
    if label == q.text {
        Some(0)
    } else if label.contains(&q.text) {
        Some(1)
    } else {
        let label = unaccent(&label);
        (!q.words.is_empty() && q.words.iter().all(|w| label.contains(w.as_str()))).then_some(2)
    }
}

/// A window, tab or page title, which ranks below every other element.
pub(super) fn is_title<Id>(info: &Info<Id>, role: &str) -> bool {
    role.is_empty() && TITLE_ROLES.contains(&info.role.as_str())
}

/// Rank of a match, lower first: exact (by name, then by text) and
/// partial matches of other elements, then of titles, then loose ones
/// (other elements first).
pub(super) fn rank(hit: Hit, title: bool) -> u8 {
    match (hit, title) {
        (Hit::Exact, false) => 0,
        (Hit::TextExact, false) => 1,
        (Hit::Partial, false) => 2,
        (Hit::Exact, true) => 3,
        (Hit::TextExact, true) => 4,
        (Hit::Partial, true) => 5,
        (Hit::Loose, false) => LOOSE_RANK,
        (Hit::Loose, true) => LOOSE_RANK + 1,
    }
}

/// The rank of a loose match (`rank`): those count only without others.
pub(super) const LOOSE_RANK: u8 = 6;

/// Number of ranks `rank` gives.
pub(super) const RANKS: usize = LOOSE_RANK as usize + 2;
