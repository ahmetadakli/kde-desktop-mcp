//! Tests of `render::format`.

use crate::backend::Info;
use crate::render::format::{Printed, format, format_capped};
use crate::render::tests::support::node;

#[test]
fn format_folds_runs_of_plain_sibling_leaves() {
    let items: Vec<Info<&str>> = ["a", "b", "c", "d"]
        .iter()
        .map(|n| node("list item", n, true, &[], &[]))
        .collect();
    let focused = node("list item", "e", true, &["focused"], &[]);
    let list = node("list", "files", true, &[], &[]);
    let printed = vec![
        Printed::Raw("dolphin".into()),
        Printed::Node {
            depth: 1,
            rid: 1,
            info: &list,
        },
        Printed::Node {
            depth: 2,
            rid: 2,
            info: &focused,
        },
        Printed::Node {
            depth: 2,
            rid: 3,
            info: &items[0],
        },
        Printed::Node {
            depth: 2,
            rid: 4,
            info: &items[1],
        },
        Printed::Node {
            depth: 2,
            rid: 5,
            info: &items[2],
        },
        Printed::Node {
            depth: 1,
            rid: 6,
            info: &items[3],
        },
    ];
    assert_eq!(
        format(&printed),
        "dolphin\n [1] list \"files\"\n  [2] list item \"e\" {focused}\n  \
         list item ×3: [3] \"a\" [4] \"b\" [5] \"c\"\n [6] list item \"d\""
    );
    // Same role and actions fold too, unnamed members as bare ids.
    let boxes: Vec<Info<&str>> = ["Bold", "", "Italic"]
        .iter()
        .map(|n| {
            let mut b = node("check box", n, true, &[], &[]);
            b.actions = vec!["Toggle".into(), "Set Focus".into()];
            b
        })
        .collect();
    let printed: Vec<Printed<&str>> = boxes
        .iter()
        .enumerate()
        .map(|(k, info)| Printed::Node {
            depth: 0,
            rid: k as u64 + 1,
            info,
        })
        .collect();
    assert_eq!(
        format(&printed),
        "check box ×3: [1] \"Bold\" [2] [3] \"Italic\""
    );
    // Two in a row stay separate lines; a node with children is no leaf.
    let printed = vec![
        Printed::Node {
            depth: 0,
            rid: 1,
            info: &items[0],
        },
        Printed::Node {
            depth: 0,
            rid: 2,
            info: &items[1],
        },
        Printed::Node {
            depth: 0,
            rid: 3,
            info: &items[2],
        },
        Printed::Node {
            depth: 1,
            rid: 4,
            info: &list,
        },
    ];
    assert_eq!(
        format(&printed),
        "[1] list item \"a\"\n[2] list item \"b\"\n[3] list item \"c\"\n [4] list \"files\""
    );
}

fn printed_nodes<'a>(infos: &'a [Info<&'static str>]) -> Vec<Printed<'a, &'static str>> {
    let mut out = vec![Printed::Raw("app".into())];
    out.extend(infos.iter().enumerate().map(|(k, info)| Printed::Node {
        depth: 1,
        rid: k as u64 + 1,
        info,
    }));
    out
}

#[test]
fn capped_format_cuts_at_whole_lines_and_names_the_last_element() {
    let infos: Vec<Info<&str>> = ["Alpha", "Beta", "Gamma", "Delta"]
        .iter()
        .enumerate()
        .map(|(k, n)| {
            node(
                "label",
                n,
                true,
                if k % 2 == 0 { &["focused"] } else { &[] },
                &[],
            )
        })
        .collect();
    let items = printed_nodes(&infos);
    let all = format(&items);
    let c = format_capped(&items, 0);
    assert_eq!(
        (c.text.as_str(), c.last, c.left),
        (all.as_str(), Some(4), 0)
    );
    // "app" and the first two lines fit in 60 characters.
    let c = format_capped(&items, 60);
    assert_eq!(c.text.lines().count(), 3, "{}", c.text);
    assert!(c.text.chars().count() <= 60);
    assert_eq!((c.last, c.left), (Some(2), 2));
    // At least one element, however small the cap.
    let c = format_capped(&items, 1);
    assert_eq!((c.last, c.left), (Some(1), 3));
    // A folded run is one line: kept or cut whole.
    let plain: Vec<Info<&str>> = ["a", "b", "c"]
        .iter()
        .map(|n| node("list item", n, true, &[], &[]))
        .collect();
    let items = printed_nodes(&plain);
    let c = format_capped(&items, 5);
    assert_eq!((c.last, c.left), (Some(3), 0));
}
