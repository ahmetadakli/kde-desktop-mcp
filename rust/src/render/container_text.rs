//! The text of a container, its children in place.

use std::hash::Hash;

use crate::backend::{Cache, Info};
use crate::render::describe::is_protected_role;
use crate::render::find::FIND_MAX_SEEN;
use crate::render::nodes::done;
use crate::render::text::{EMBEDDED_OBJECT, first_chars, fold};
use crate::render::walk::LABEL_ROLES;

/// Roles whose content starts on a line of its own in `container_text`.
const BLOCK_ROLES: [&str; 30] = [
    "paragraph",
    "heading",
    "section",
    "article",
    "block quote",
    "landmark",
    "form",
    "list",
    "list item",
    "description list",
    "description term",
    "description value",
    "table",
    "table row",
    "caption",
    "header",
    "footer",
    "document web",
    "document frame",
    "internal frame",
    "dialog",
    "alert",
    "panel",
    "grouping",
    "tool bar",
    "page tab list",
    "page tab panel",
    "separator",
    "figure",
    "math",
];

/// Whether `container_text` should read `text` (from `full_text`) through
/// the children: a web container's own text has U+FFFC where each child
/// element goes, so a page reads as "￼".
pub fn has_embedded_objects(text: &str) -> bool {
    text.contains(EMBEDDED_OBJECT)
}

/// The text of `root` and its descendants in reading order, at most `limit`
/// characters: each U+FFFC in an element's text is replaced by the text of
/// the child it stands for (children in order), block elements (paragraphs,
/// headings, list items, sections) on lines of their own. An element without
/// text reads as its children, or as its name when it has none (an image's
/// alt text). Nodes need their text read with a limit of at least `limit`.
pub fn container_text<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    root: &Id,
    limit: usize,
) -> Result<String, Vec<Id>> {
    let mut out = String::new();
    let mut missing = Vec::new();
    let mut seen = 0;
    // Reading stops past twice the limit: tidying below drops blank runs,
    // and a text cut at the limit must still be seen to go on.
    let stop = limit.saturating_mul(2);
    match cache.get(root) {
        Some(info) => read_into(cache, info, stop, &mut out, &mut missing, &mut seen),
        None => missing.push(root.clone()),
    }
    // Tidy: no blank runs, no spaces at line ends, no empty lines.
    let text = out
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    done(first_chars(text.trim_start(), limit), missing)
}

fn new_line(out: &mut String) {
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
}

fn read_into<Id: Clone + Eq + Hash>(
    cache: &Cache<Id>,
    info: &Info<Id>,
    limit: usize,
    out: &mut String,
    missing: &mut Vec<Id>,
    seen: &mut usize,
) {
    *seen += 1;
    if *seen > FIND_MAX_SEEN || (out.len() > limit && out.chars().count() > limit) {
        return;
    }
    // A password field in a form reads as nothing.
    if is_protected_role(&info.role) {
        return;
    }
    let mut kids = info.children.iter();
    // A child goes inline unless its role is a block; between two inline
    // children with nothing in between, a space.
    let mut child = |out: &mut String, id: &Id, after_child: bool| match cache.get(id) {
        Some(k) => {
            let block = BLOCK_ROLES.contains(&k.role.as_str());
            if block {
                new_line(out);
            } else if after_child && !out.ends_with(char::is_whitespace) {
                out.push(' ');
            }
            read_into(cache, k, limit, out, missing, seen);
            if block {
                new_line(out);
            }
        }
        None => missing.push(id.clone()),
    };
    match info.text.as_deref() {
        Some(text) if !text.is_empty() => {
            // Chromium writes its text leaves' words into the parent's text
            // and gives only the other children a U+FFFC; Firefox gives
            // every child one. A text leaf whose words the text already
            // holds is not read again, and takes no U+FFFC while there are
            // fewer of them than children (a row's name, avatar and time
            // read "Arda ￼03:05": the U+FFFC is the avatar's).
            let folded = fold(text);
            let given = |id: &Id| {
                cache.get(id).is_some_and(|k| {
                    k.children.is_empty() && LABEL_ROLES.contains(&k.role.as_str()) && {
                        let own = fold(k.text.as_deref().unwrap_or(&k.name));
                        !own.is_empty() && folded.contains(&own)
                    }
                })
            };
            let inline =
                text.chars().filter(|&c| c == EMBEDDED_OBJECT).count() < info.children.len();
            // An object read as its name (an image's alt text) is a word of
            // its own, even where the text has no space around it.
            let name_only = |id: &Id| {
                cache.get(id).is_some_and(|k| {
                    k.children.is_empty() && k.text.as_deref().is_none_or(str::is_empty)
                })
            };
            let word_end = |out: &String| out.ends_with(char::is_alphanumeric);
            let (mut after_child, mut pad) = (false, false);
            for ch in text.chars() {
                if ch == EMBEDDED_OBJECT {
                    if let Some(id) = kids.by_ref().find(|id| !(inline && given(id))) {
                        pad = name_only(id);
                        if pad && word_end(out) {
                            out.push(' ');
                        }
                        child(out, id, after_child);
                    }
                    after_child = true;
                } else {
                    if pad && ch.is_alphanumeric() && word_end(out) {
                        out.push(' ');
                    }
                    out.push(ch);
                    (after_child, pad) = (false, false);
                }
            }
            // Children the text did not place: it was cut at the limit, or
            // (Chromium) it holds their words itself.
            for id in kids {
                if !given(id) {
                    child(out, id, true);
                }
            }
        }
        _ if info.children.is_empty() => out.push_str(info.name.trim()),
        _ => {
            for id in kids {
                child(out, id, true);
            }
        }
    }
}
