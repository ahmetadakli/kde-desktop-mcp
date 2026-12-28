//! Tests of `render::windows`.

use crate::backend::Cache;
use crate::render::marks::mark_candidates;
use crate::render::roles::DOCUMENT_ROLES;
use crate::render::tests::support::{node, sample, with_actions};
use crate::render::windows::{first_with_role, window_titled};

#[test]
fn first_with_role_finds_the_document_in_document_order() {
    let mut cache = sample();
    cache.insert("/d1", node("document web", "page", true, &[], &[]));
    cache.insert("/d2", node("document web", "hidden page", false, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/b1", "/d2", "/d1"];
    assert_eq!(
        first_with_role(&cache, &["/w"], &DOCUMENT_ROLES).unwrap(),
        Some("/d1")
    );
    assert_eq!(first_with_role(&cache, &["/w"], &["table"]).unwrap(), None);
}

#[test]
fn marks_are_a_windows_interactive_elements_page_ones_flagged() {
    let mut c = Cache::new();
    c.insert(
        "/w",
        node("frame", "Inbox — Firefox", true, &[], &["/tb", "/doc"]),
    );
    c.insert(
        "/w2",
        node("frame", "Other — Firefox", true, &["active"], &[]),
    );
    c.insert("/tb", node("tool bar", "", true, &[], &["/back", "/gone"]));
    let back = with_actions(node("push button", "Back", true, &[], &[]), &["press"]);
    c.insert("/back", back);
    let gone = with_actions(node("push button", "Hidden", false, &[], &[]), &["press"]);
    c.insert("/gone", gone);
    c.insert(
        "/doc",
        node("document web", "Inbox", true, &[], &["/p", "/link"]),
    );
    c.insert(
        "/p",
        node("paragraph", "", true, &[], &["/entry", "/missing"]),
    );
    c.insert("/entry", node("entry", "Search", true, &["editable"], &[]));
    let link = with_actions(node("link", "Home", true, &[], &[]), &["jump"]);
    c.insert("/link", link);
    // "/missing" is not read yet: asked for, with nothing else.
    assert_eq!(mark_candidates(&c, &"/w", 100), Err(vec!["/missing"]));
    c.insert("/missing", node("static", "text", true, &[], &[]));
    assert_eq!(
        mark_candidates(&c, &"/w", 100).unwrap(),
        vec![("/back", false), ("/entry", true), ("/link", true)]
    );
    // Past the nodes it may look through: what it saw, nothing asked.
    c.remove("/missing");
    assert_eq!(
        mark_candidates(&c, &"/w", 2).unwrap(),
        vec![("/back", false)]
    );
    // The window a capture shows: in front, the active one; behind,
    // the one of its title that is not.
    let ws = ["/w", "/w2"];
    assert_eq!(window_titled(&c, &ws, "Inbox — Firefox", false), Some("/w"));
    assert_eq!(window_titled(&c, &ws, "Inbox — Firefox", true), None);
    assert_eq!(
        window_titled(&c, &ws, "Other — Firefox x", true),
        Some("/w2")
    );
    assert_eq!(window_titled(&c, &ws, "Other — Firefox x", false), None);
    assert_eq!(window_titled(&c, &ws, "Settings", true), Some("/w2"));
    assert_eq!(window_titled(&c, &ws, "Settings", false), None);
    assert_eq!(window_titled(&c, &["/w"], "Settings", false), Some("/w"));
    assert_eq!(window_titled(&c, &["/w"], "Settings", true), Some("/w"));
    assert_eq!(window_titled(&c, &["/gone", "/x"], "Settings", true), None);
    // Two of the same title: the active one in front; behind, unsure.
    c.insert("/w3", node("frame", "Other — Firefox", true, &[], &[]));
    let ws = ["/w", "/w2", "/w3"];
    assert_eq!(window_titled(&c, &ws, "Other — Firefox", true), Some("/w2"));
    assert_eq!(
        window_titled(&c, &ws, "Other — Firefox", false),
        Some("/w3")
    );
    c.get_mut("/w2").unwrap().states.clear();
    assert_eq!(window_titled(&c, &ws, "Other — Firefox", false), None);
    assert_eq!(window_titled(&c, &ws, "Other — Firefox", true), None);
}
