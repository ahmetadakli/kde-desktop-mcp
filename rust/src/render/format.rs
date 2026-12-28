//! Printed lines as one text: runs of siblings on a line, cut to a size.

use crate::backend::Info;
use crate::render::describe::{describe, listed_actions, plain, short_name};
use crate::render::text::json_str;

pub const TRUNCATED: &str = "… truncated; narrow with find or a deeper root id";

/// One line of tree/find output, with its id assigned.
pub enum Printed<'a, Id> {
    Raw(String),
    Node {
        depth: usize,
        rid: u64,
        info: &'a Info<Id>,
    },
}

/// Shortest run of plain sibling leaves printed on one line.
const MIN_RUN: usize = 3;

/// Join printed lines, one space of indent per level. Runs of plain sibling
/// leaves of one role and the same actions (long file lists, menus, rows of
/// check boxes) share a line:
/// `list item ×3: [8] "a" [9] "b" [10] "c"`,
/// `check box ×2 actions=Toggle: [11] "Bold" [12]`.
pub fn format<Id>(items: &[Printed<Id>]) -> String {
    format_lines(items)
        .into_iter()
        .map(|(line, _)| line)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The lines `format` joins, each with the number of `items` it covers.
fn format_lines<Id>(items: &[Printed<Id>]) -> Vec<(String, usize)> {
    // A node is a leaf here when the next line is not deeper.
    let leaf = |i: usize, depth: usize| match items.get(i + 1) {
        Some(Printed::Node { depth: d, .. }) => *d <= depth,
        _ => true,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < items.len() {
        let (depth, rid, info) = match &items[i] {
            Printed::Raw(s) => {
                out.push((s.clone(), 1));
                i += 1;
                continue;
            }
            Printed::Node { depth, rid, info } => (*depth, *rid, *info),
        };
        let mut j = i;
        while let Some(Printed::Node {
            depth: d,
            info: next,
            ..
        }) = items.get(j)
        {
            if *d != depth
                || next.role != info.role
                || !plain(next)
                || !leaf(j, depth)
                || listed_actions(next) != listed_actions(info)
            {
                break;
            }
            j += 1;
        }
        let indent = " ".repeat(depth);
        if j - i >= MIN_RUN {
            let role = if info.role.is_empty() {
                "?"
            } else {
                &info.role
            };
            let actions = listed_actions(info);
            let actions = if actions.is_empty() {
                String::new()
            } else {
                format!(" actions={}", actions.join(","))
            };
            let members: Vec<String> = items[i..j]
                .iter()
                .map(|it| match it {
                    Printed::Node { rid, info, .. } => match short_name(info) {
                        n if n.is_empty() => format!("[{rid}]"),
                        n => format!("[{rid}] {}", json_str(&n)),
                    },
                    Printed::Raw(_) => unreachable!(),
                })
                .collect();
            out.push((
                format!("{indent}{role} ×{}{actions}: {}", j - i, members.join(" ")),
                j - i,
            ));
            i = j;
        } else {
            out.push((format!("{indent}{}", describe(info, rid)), 1));
            i += 1;
        }
    }
    out
}

/// What `format_capped` printed.
pub struct Capped {
    pub text: String,
    /// Id of the last element printed, where a continuation starts after.
    pub last: Option<u64>,
    /// Elements among `items` left out.
    pub left: usize,
}

/// `format` cut to whole lines of at most `max_chars` characters in all
/// (0: no cap). At least one element line is kept, so paging always moves on.
pub fn format_capped<Id>(items: &[Printed<Id>], max_chars: usize) -> Capped {
    let mut text = String::new();
    let mut chars = 0;
    let mut used = 0;
    let mut nodes = false;
    for (line, n) in format_lines(items) {
        let len = line.chars().count() + usize::from(!text.is_empty());
        if max_chars > 0 && nodes && chars + len > max_chars {
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&line);
        chars += len;
        nodes |= items[used..used + n]
            .iter()
            .any(|it| matches!(it, Printed::Node { .. }));
        used += n;
    }
    let last = items[..used].iter().rev().find_map(|it| match it {
        Printed::Node { rid, .. } => Some(*rid),
        Printed::Raw(_) => None,
    });
    let left = items[used..]
        .iter()
        .filter(|it| matches!(it, Printed::Node { .. }))
        .count();
    Capped { text, last, left }
}
