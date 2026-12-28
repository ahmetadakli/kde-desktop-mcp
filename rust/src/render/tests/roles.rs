//! Tests of `render::roles`.

use crate::backend::Cache;
use crate::render::find::find;
use crate::render::locate::locate_all;
use crate::render::roles::{role_matches, role_synonyms, synonym_note, with_role_synonyms};
use crate::render::tests::support::node;

#[test]
fn roles_compare_without_case_spaces_or_dashes() {
    assert!(role_matches("push button", ""));
    assert!(role_matches("push button", "push button"));
    assert!(role_matches("push button", "Push_Button"));
    assert!(role_matches("push button", "pushbutton"));
    assert!(role_matches("checkbox", "check box"));
    assert!(role_matches("table row", "list item|table row"));
    assert!(!role_matches("table row", "row"));
    assert!(!role_matches("push button", "button"));
}

#[test]
fn role_synonyms_name_the_platform_roles() {
    let set = |r: &str| role_synonyms(r).unwrap_or_default();
    assert_eq!(set("row"), "table row|list item|tree item|dataitem");
    assert!(set("cell").starts_with("table cell"));
    assert!(set("gridcell").starts_with("table cell"));
    // "button" itself is a role (Qt 6): its set leaves it out.
    assert_eq!(
        set("button"),
        "push button|toggle button|splitbutton|push button menu"
    );
    assert!(set("Push Button").contains("toggle button"));
    for r in ["textbox", "input", "entry", "field"] {
        let s = set(r);
        assert!(
            s.contains("text") && s.contains("password text"),
            "{r}: {s}"
        );
    }
    assert!(set("entry").starts_with("text|"), "{}", set("entry"));
    assert_eq!(set("link"), "hyperlink");
    assert_eq!(set("checkbox"), "check menu item|switch|toggle button");
    assert_eq!(set("dropdown"), "combo box|combobox");
    assert_eq!(set("select"), "combo box|combobox");
    assert_eq!(set("tab"), "page tab|tabitem");
    // "menuitem" is "menu item" already (`role_key`): the others.
    assert!(set("menuitem").starts_with("check menu item|"));
    assert!(role_matches("menu item", "menuitem"));
    assert_eq!(set("heading"), "");
    assert_eq!(set("h2"), "heading");
    assert!(set("listitem").starts_with("table row|tree item|"));
    let option = set("option");
    assert!(option.contains("list item") && option.contains("menu item"));
    assert_eq!(role_synonyms(""), None);
    assert_eq!(role_synonyms("frobnicator"), None);
}

#[test]
fn a_role_that_matches_nothing_is_tried_as_its_synonyms() {
    let mut c = Cache::new();
    c.insert("/w", node("frame", "Inbox", true, &["active"], &["/t"]));
    c.insert("/t", node("table", "", true, &[], &["/r1", "/r2"]));
    c.insert(
        "/r1",
        node("table row", "Invoice March", true, &[], &["/c1"]),
    );
    c.insert("/c1", node("table cell", "Invoice March", true, &[], &[]));
    c.insert("/r2", node("table row", "Lunch", true, &[], &[]));
    let roots = ["/w"];
    let locate = |role: &str| {
        with_role_synonyms(role, Option::is_some, |r| {
            locate_all(&c, &roots, "invoice", r, true, "")
        })
        .unwrap()
    };
    // The role as given first: an exact hit is no synonym.
    let (m, syn) = locate("table cell");
    assert_eq!((m.unwrap().first(), syn), (&"/c1", false));
    let (m, syn) = locate("Table_Row");
    assert_eq!((m.unwrap().first(), syn), (&"/r1", false));
    let (m, syn) = locate("row");
    let m = m.unwrap();
    assert_eq!((m.first(), syn), (&"/r1", true));
    assert_eq!(
        synonym_note("row", syn, &["table row"]),
        "role 'row' matched as 'table row'"
    );
    let (m, syn) = locate("gridcell");
    assert_eq!((m.unwrap().first(), syn), (&"/c1", true));
    // Nothing in the synonyms either: no match, no note.
    let (m, syn) = locate("button");
    assert!(m.is_none() && !syn);
    assert_eq!(synonym_note("button", syn, &[]), "");
    // find: every synonym role in one pass (its usual order).
    let (hits, syn) = with_role_synonyms(
        "row",
        |h: &Vec<_>| !h.is_empty(),
        |r| find(&c, &roots, "", r, 10),
    )
    .unwrap();
    assert_eq!((hits, syn), (vec!["/r2", "/r1"], true));
}
