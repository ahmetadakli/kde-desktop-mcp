//! Tests of `render::walk`.

use crate::backend::Cache;
use crate::render::describe::{PREVIEW_CHARS, describe, plain};
use crate::render::find::find;
use crate::render::nodes::Line;
use crate::render::roles::interactive;
use crate::render::tests::support::{node, opts, sample, walked, web_page, with_actions};
use crate::render::walk::{WalkOpts, Walked, walk};

#[test]
fn walk_lifts_boring_nodes_and_skips_hidden() {
    let cache = sample();
    let mut lines = Vec::new();
    walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap();
    let got: Vec<(usize, &str)> = lines
        .iter()
        .map(|l| match l {
            Line::Node { depth, id } => (*depth, *id),
            _ => (0, "raw"),
        })
        .collect();
    assert_eq!(got, vec![(1, "/w"), (2, "/b1"), (2, "/b2")]);
}

#[test]
fn walk_reports_missing_nodes_and_truncates() {
    let mut cache = sample();
    cache.remove("/b2");
    let missing = walk(&cache, &["/w"], 1, &opts(300), None, &mut Vec::new()).unwrap_err();
    assert_eq!(missing, vec!["/b2"]);

    let cache = sample();
    let mut lines = Vec::new();
    let walked = walk(&cache, &["/w"], 1, &opts(2), None, &mut lines).unwrap();
    assert!(walked.truncated);
    assert_eq!(lines.len(), 2);
    let walked = walk(&cache, &["/w"], 1, &opts(300), None, &mut Vec::new()).unwrap();
    assert_eq!(
        walked,
        Walked {
            truncated: false,
            after_found: true
        }
    );
}

#[test]
fn text_keeps_lines_and_marks_a_cut() {
    // Kate's document: the lines and the final newline stay visible.
    let mut doc = node("text", "notes.txt", true, &["editable"], &[]);
    doc.text = Some("Shopping list\nmilk\nbread\n".into());
    assert_eq!(
        describe(&doc, 3),
        "[3] text \"notes.txt\" text=\"Shopping list\\nmilk\\nbread\\n\" {editable}"
    );
    // Searches still see the lines as words.
    let mut c = Cache::new();
    c.insert("/d", doc.clone());
    assert_eq!(find(&c, &["/d"], "milk bread", "", 5).unwrap(), vec!["/d"]);
    // Exactly PREVIEW_CHARS characters: complete, no mark.
    doc.text = Some("x".repeat(PREVIEW_CHARS));
    assert!(describe(&doc, 3).ends_with(&format!("text=\"{}\" {{editable}}", "x".repeat(80))));
    // One more (as a tree fetch reads at most): cut, marked after the quote.
    doc.text = Some(format!("{}yz", "x".repeat(PREVIEW_CHARS)));
    assert!(describe(&doc, 3).ends_with(&format!("text=\"{}\"… {{editable}}", "x".repeat(80))));
    // A text that only repeats the (cut) name adds nothing: still plain.
    doc.states.clear();
    doc.name = "x".repeat(PREVIEW_CHARS);
    assert!(plain(&doc));
}

#[test]
fn set_focus_alone_does_not_make_a_container_interesting() {
    let mut cache = sample();
    cache.get_mut("/p").unwrap().actions = vec!["Set Focus".into()];
    let mut lines = Vec::new();
    walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap();
    assert_eq!(lines.len(), 3); // /w, /b1, /b2: the panel is still lifted
}

#[test]
fn walk_folds_wrappers_and_drops_empty_leaves() {
    let cache = web_page();
    let o = WalkOpts {
        boring_roles: &["section", "panel"],
        ..opts(300)
    };
    assert_eq!(
        walked(&cache, &["/doc"], &o),
        vec![
            (1, "/doc"),
            // landmark and form lifted; the label merged into its button;
            // the nameless image inside it dropped.
            (2, "/btn"),
            // A label with an action of its own stays.
            (2, "/lab2"),
            (3, "/btn2"),
            // A section with an action stays; its empty separator goes.
            (2, "/sec"),
            // The empty scroll pane is gone; a named landmark stays,
            // the text-free paragraph in it is lifted.
            (2, "/nav"),
            (3, "/link"),
        ]
    );
}

#[test]
fn wrappers_with_something_to_show_are_kept() {
    let mut cache = web_page();
    // Text, states or a differently named child keep them.
    cache.get_mut("/lm").unwrap().text = Some("Intro \u{FFFC}".into());
    cache.get_mut("/form").unwrap().states = vec!["focused"];
    cache.get_mut("/lab").unwrap().name = "Like this".into();
    cache.get_mut("/sp").unwrap().states = vec!["focused"];
    let o = WalkOpts {
        boring_roles: &["section", "panel"],
        ..opts(300)
    };
    let got = walked(&cache, &["/doc"], &o);
    for id in ["/lm", "/form", "/lab", "/btn", "/sp"] {
        assert!(got.iter().any(|(_, i)| *i == id), "{id} missing: {got:?}");
    }
    assert!(!got.iter().any(|(_, i)| *i == "/img"));
}

#[test]
fn empty_leaves_are_kept_when_their_children_were_not_walked() {
    let mut cache = web_page();
    cache.get_mut("/sep").unwrap().children = vec!["/link"];
    // At the depth limit its child is not walked: the separator stays,
    // so its subtree can still be expanded by id.
    let shallow = WalkOpts {
        max_depth: 1,
        ..opts(300)
    };
    assert_eq!(walked(&cache, &["/sep"], &shallow), vec![(1, "/sep")]);
    // Same when the budget ran out on it.
    assert_eq!(walked(&cache, &["/sep"], &opts(1)), vec![(1, "/sep")]);
    assert_eq!(
        walked(&cache, &["/sep"], &opts(300)),
        vec![(1, "/sep"), (2, "/link")]
    );
    cache.get_mut("/sep").unwrap().children = vec![];
    assert_eq!(walked(&cache, &["/sep"], &shallow), vec![]);
}

/// (depth, id) of the node lines of a walk that may start `after`.
fn walked_after(
    cache: &Cache<&'static str>,
    roots: &[&'static str],
    o: &WalkOpts,
    after: Option<&'static str>,
) -> (Vec<(usize, &'static str)>, Walked) {
    let mut lines = Vec::new();
    let w = walk(cache, roots, 1, o, after.as_ref(), &mut lines).unwrap();
    let nodes = lines
        .iter()
        .filter_map(|l| match l {
            Line::Node { depth, id } => Some((*depth, *id)),
            _ => None,
        })
        .collect();
    (nodes, w)
}

#[test]
fn a_cut_walk_continues_after_its_last_element_to_the_end() {
    let cache = web_page();
    let o = |budget| WalkOpts {
        boring_roles: &["section", "panel"],
        ..opts(budget)
    };
    let (full, _) = walked_after(&cache, &["/doc"], &o(300), None);
    // Pages of two lines, each after the last element of the one before.
    let mut paged = Vec::new();
    let mut after = None;
    loop {
        let (page, w) = walked_after(&cache, &["/doc"], &o(2), after);
        assert!(w.after_found);
        paged.extend(page.iter().copied());
        if !w.truncated {
            break;
        }
        after = Some(page.last().unwrap().1);
    }
    assert_eq!(paged, full);
    // An element no longer in the tree is reported.
    let (page, w) = walked_after(&cache, &["/doc"], &o(2), Some("/gone"));
    assert!(page.is_empty() && !w.after_found);
}

#[test]
fn interactive_walk_keeps_operable_elements_under_named_ancestors() {
    let mut c = web_page();
    // A named list item around one same-named link says nothing; a
    // named list with two items is context; a section's click is no
    // reason to list it.
    c.insert("/nav", node("landmark", "Navigation", true, &[], &["/l"]));
    c.insert("/l", node("list", "Menu", true, &[], &["/li", "/li2"]));
    c.insert("/li", node("list item", "Home", true, &[], &["/link"]));
    c.insert("/li2", node("list item", "", true, &[], &["/txt", "/chk"]));
    c.insert("/txt", node("static", "Plain text", true, &[], &[]));
    let mut chk = node("static", "Remember", true, &[], &[]);
    chk.operable = true;
    c.insert("/chk", chk);
    let o = WalkOpts {
        boring_roles: &["section", "panel"],
        interactive: true,
        ..opts(300)
    };
    assert_eq!(
        walked_after(&c, &["/doc"], &o, None).0,
        vec![
            (1, "/doc"),
            (2, "/btn"),
            (2, "/lab2"),
            (3, "/btn2"),
            (2, "/l"),
            (3, "/link"),
            (3, "/chk"),
        ]
    );
    assert!(!interactive(&c["/sec"]));
    assert!(interactive(&with_actions(
        node("section", "", true, &[], &[]),
        &["click", "expand"]
    )));
    assert!(interactive(&node("text", "", true, &["editable"], &[])));
}
