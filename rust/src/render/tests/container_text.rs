//! Tests of `render::container_text`.

use crate::backend::Cache;
use crate::render::container_text::{container_text, has_embedded_objects};
use crate::render::tests::support::{node, texted};

/// A page as Firefox exposes it: the document's text is one U+FFFC per
/// child element; a paragraph's text has its links as U+FFFC.
fn page_text() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert(
        "/doc",
        texted(
            "document web",
            "Page",
            Some("\u{FFFC}\u{FFFC}\u{FFFC}"),
            &["/h", "/p", "/ul"],
        ),
    );
    c.insert("/h", texted("heading", "Title", Some("Title"), &[]));
    c.insert(
        "/p",
        texted(
            "paragraph",
            "",
            Some("Read \u{FFFC} or \u{FFFC}\u{FFFC}."),
            &["/a", "/b", "/img"],
        ),
    );
    c.insert("/a", texted("link", "the docs", Some("the docs"), &[]));
    c.insert("/b", texted("link", "", Some("\u{FFFC}"), &["/bimg"]));
    c.insert("/bimg", texted("image", "logo", None, &[]));
    c.insert("/img", texted("image", "star", None, &[]));
    c.insert(
        "/ul",
        texted("list", "", Some("\u{FFFC}\u{FFFC}"), &["/li1", "/li2"]),
    );
    c.insert("/li1", texted("list item", "", Some("• one"), &[]));
    c.insert("/li2", texted("list item", "", Some("• two"), &[]));
    c
}

#[test]
fn container_text_reads_children_in_place_of_placeholders() {
    let cache = page_text();
    assert!(has_embedded_objects(cache["/doc"].text.as_deref().unwrap()));
    assert_eq!(
        container_text(&cache, &"/doc", 1000).unwrap(),
        "Title\nRead the docs or logo star.\n• one\n• two"
    );
    // Cut at the limit.
    assert_eq!(container_text(&cache, &"/doc", 8).unwrap(), "Title\nRe");
    // A container without text reads as its children.
    let mut cache = page_text();
    cache.get_mut("/ul").unwrap().text = None;
    assert_eq!(
        container_text(&cache, &"/ul", 1000).unwrap(),
        "• one\n• two"
    );
}

#[test]
fn chromium_text_leaves_its_text_already_holds_are_read_once() {
    let mut c = Cache::new();
    let mut row = node("section", "", true, &[], &["/name", "/time"]);
    // Chromium puts its text leaves' words in the parent's text.
    row.text = Some("Arda Atlı 03:05".into());
    c.insert("/row", row);
    let mut name = node("static", "", true, &[], &[]);
    name.text = Some("Arda Atlı".into());
    c.insert("/name", name);
    c.insert("/time", node("static", "03:05", true, &[], &[]));
    assert_eq!(
        container_text(&c, &"/row", 1000).unwrap(),
        "Arda Atlı 03:05"
    );
    // A leaf the text does not hold is still read.
    c.get_mut("/time").unwrap().name = "04:10".into();
    assert_eq!(
        container_text(&c, &"/row", 1000).unwrap(),
        "Arda Atlı 03:05 04:10"
    );
}

#[test]
fn chromium_objects_take_the_embedded_characters_text_leaves_do_not() {
    // Chromium: the leaves' words are in the row's text, the avatar is
    // the one U+FFFC.
    let mut c = Cache::new();
    c.insert(
        "/row",
        texted(
            "section",
            "",
            Some("Arda Atl\u{FFFC}03:05"),
            &["/name", "/img", "/time"],
        ),
    );
    c.insert("/name", texted("static", "", Some("Arda Atl"), &[]));
    c.insert("/img", node("image", "avatar", true, &[], &[]));
    c.insert("/time", texted("static", "", Some("03:05"), &[]));
    assert_eq!(
        container_text(&c, &"/row", 1000).unwrap(),
        "Arda Atl avatar 03:05"
    );
    // Firefox: one U+FFFC per child, a label among them; its words
    // appearing in the text elsewhere do not move the others.
    let mut c = Cache::new();
    c.insert(
        "/p",
        texted(
            "paragraph",
            "",
            Some("Pass \u{FFFC} \u{FFFC}"),
            &["/l", "/e"],
        ),
    );
    c.insert("/l", texted("label", "", Some("Pass"), &[]));
    c.insert("/e", texted("entry", "", Some("secret-ish"), &[]));
    assert_eq!(
        container_text(&c, &"/p", 1000).unwrap(),
        "Pass Pass secret-ish"
    );
}

#[test]
fn container_text_reports_missing_nodes() {
    let mut cache = page_text();
    cache.remove("/a");
    cache.remove("/li2");
    let mut missing = container_text(&cache, &"/doc", 1000).unwrap_err();
    missing.sort();
    assert_eq!(missing, vec!["/a", "/li2"]);
}
