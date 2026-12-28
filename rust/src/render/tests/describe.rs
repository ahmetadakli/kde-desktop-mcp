//! Tests of `render::describe`.

use crate::backend::{Cache, Info};
use crate::render::container_text::container_text;
use crate::render::describe::{describe, describe_focused, short_title, text_preview};
use crate::render::find::find;
use crate::render::tests::support::{node, opts, sample, texted, walked, with_actions};
use crate::render::text::py_repr;
use crate::render::walk::WalkOpts;

#[test]
fn embedded_object_placeholders_are_not_text() {
    let mut n = node("section", "", true, &[], &[]);
    n.text = Some("\u{FFFC}\u{FFFC}".into());
    assert_eq!(text_preview(&n, 80), "");
    assert_eq!(describe(&n, 4), "[4] section");
    n.text = Some("Prime\u{FFFC} Video".into());
    assert_eq!(text_preview(&n, 80), "Prime Video");
}

#[test]
fn describe_matches_python_format() {
    let cache = sample();
    // Press is what a push button does: not listed.
    assert_eq!(describe(&cache["/b1"], 7), "[7] push button \"Kaydet\"");
    assert_eq!(
        describe(&cache["/b2"], 8),
        "[8] text \"line break\" text=\"içerik \\\"x\\\"\" {focused,disabled}"
    );
    assert_eq!(describe(&cache["/w"], 1), "[1] frame \"Win\" {active}");
    let mut f = node("filler", "", true, &[], &[]);
    f.actions = vec!["Set Focus".into()];
    assert_eq!(describe(&f, 2), "[2] filler");
    f.actions = vec!["clickAncestor".into()];
    assert_eq!(describe(&f, 2), "[2] filler");
    f.actions = vec!["clickAncestor".into(), "click".into()];
    assert_eq!(describe(&f, 2), "[2] filler actions=click");
}

#[test]
fn actions_a_role_implies_are_not_listed() {
    let link = with_actions(node("link", "Home", true, &[], &[]), &["jump"]);
    assert_eq!(describe(&link, 1), "[1] link \"Home\"");
    let tab = with_actions(node("page tab", "A", true, &["selected"], &[]), &["switch"]);
    assert_eq!(describe(&tab, 2), "[2] page tab \"A\" {selected}");
    let sec = with_actions(node("section", "", true, &[], &[]), &["click"]);
    assert_eq!(describe(&sec, 3), "[3] section");
    let boxed = with_actions(node("check box", "Bold", true, &[], &[]), &["Toggle"]);
    assert_eq!(describe(&boxed, 4), "[4] check box \"Bold\"");
    // Any other action and the whole list is shown, in order, so the
    // default (the first) stays visible.
    let menu = with_actions(
        node("push button", "Back", true, &[], &[]),
        &["Show Menu", "Press"],
    );
    assert_eq!(
        describe(&menu, 5),
        "[5] push button \"Back\" actions=Show Menu,Press"
    );
    let both = with_actions(
        node("check box", "Edit", true, &[], &[]),
        &["Toggle", "Press"],
    );
    assert_eq!(
        describe(&both, 6),
        "[6] check box \"Edit\" actions=Toggle,Press"
    );
    // Roles that imply nothing list theirs; a label's click is listed.
    let combo = with_actions(node("combo box", "URL", true, &[], &[]), &["activate"]);
    assert_eq!(
        describe(&combo, 7),
        "[7] combo box \"URL\" actions=activate"
    );
    let label = with_actions(node("label", "Share", true, &[], &[]), &["click"]);
    assert_eq!(describe(&label, 8), "[8] label \"Share\" actions=click");
    // A button without any action says so; a section never does.
    let dead = with_actions(node("button", "Menu", true, &[], &[]), &["Set Focus"]);
    assert_eq!(describe(&dead, 9), "[9] button \"Menu\" actions=none");
    let named = node("section", "Player", true, &[], &[]);
    assert_eq!(describe(&named, 10), "[10] section \"Player\"");
}

#[test]
fn text_leaves_repeating_their_parent_are_left_out() {
    let mut c = Cache::new();
    c.insert(
        "/d",
        node(
            "document web",
            "Page",
            true,
            &[],
            &["/h", "/l", "/bar", "/n", "/s"],
        ),
    );
    c.insert("/h", node("heading", "Ölüm Gemisi", true, &[], &["/hs"]));
    let mut hs = node("static", "", true, &[], &[]);
    hs.text = Some("ölüm  gemisi".into());
    c.insert("/hs", hs);
    // A link named after its title and duration: the title node goes.
    c.insert(
        "/l",
        node("link", "MIXXY 1 saat 5 dakika", true, &[], &["/ls"]),
    );
    c.insert("/ls", node("static", "MIXXY", true, &[], &[]));
    // A status bar's count, through a nameless panel the walk lifts.
    let mut bar = node("status bar", "", true, &[], &["/p"]);
    bar.text = Some("3".into());
    c.insert("/bar", bar);
    c.insert("/p", node("panel", "", true, &[], &["/3"]));
    c.insert("/3", node("static", "3", true, &[], &[]));
    // A number inside a longer one is not a repeat; nor is a label
    // with states or actions.
    c.insert("/n", node("button", "13 mesaj", true, &[], &["/1", "/st"]));
    c.insert("/1", node("static", "3", true, &[], &[]));
    c.insert("/st", node("label", "mesaj", true, &["selected"], &[]));
    c.insert("/s", node("section", "Kanal", true, &[], &["/k"]));
    c.insert(
        "/k",
        with_actions(node("static", "Kanal", true, &[], &[]), &["jump"]),
    );
    let got: Vec<&str> = walked(&c, &["/d"], &opts(300))
        .iter()
        .map(|l| l.1)
        .collect();
    assert_eq!(
        got,
        vec!["/d", "/h", "/l", "/bar", "/n", "/1", "/st", "/s", "/k"]
    );
    // find lists the parent alone when both match.
    assert_eq!(find(&c, &["/d"], "ölüm", "", 10).unwrap(), vec!["/h"]);
    assert_eq!(find(&c, &["/d"], "mixxy", "", 10).unwrap(), vec!["/l"]);
    // Asked for by role, the text node is what was asked for.
    assert_eq!(
        find(&c, &["/d"], "mixxy", "static", 10).unwrap(),
        vec!["/ls"]
    );
    // A title parent ranks below other hits: its text node stays.
    let mut c = Cache::new();
    c.insert("/t", node("page tab", "Tümü", true, &[], &["/ts"]));
    c.insert("/ts", node("static", "Tümü", true, &[], &[]));
    assert_eq!(
        find(&c, &["/t"], "tümü", "", 10).unwrap(),
        vec!["/ts", "/t"]
    );
}

#[test]
fn chromium_context_menus_and_do_default_do_not_bloat_the_tree() {
    let mut c = Cache::new();
    let chrome = |n: Info<&'static str>, a: &[&str]| {
        let mut a = a.to_vec();
        a.push("showContextMenu");
        with_actions(n, &a)
    };
    c.insert(
        "/f",
        chrome(node("frame", "App", true, &[], &["/p1"]), &["doDefault"]),
    );
    c.insert(
        "/p1",
        chrome(node("panel", "", true, &[], &["/p2"]), &["doDefault"]),
    );
    c.insert(
        "/p2",
        chrome(node("panel", "", true, &[], &["/d"]), &["doDefault"]),
    );
    c.insert(
        "/d",
        chrome(
            node("document web", "Chat", true, &[], &["/s", "/b"]),
            &["doDefault"],
        ),
    );
    c.insert("/s", chrome(node("section", "", true, &[], &["/t"]), &[]));
    c.insert(
        "/t",
        chrome(
            node("toggle button", "Kanallar", true, &[], &[]),
            &["check"],
        ),
    );
    c.insert(
        "/b",
        chrome(node("button", "Menü", true, &[], &[]), &["press"]),
    );
    // Nameless sections are boring on Linux too.
    let o = WalkOpts {
        boring_roles: &["filler", "panel", "section"],
        ..opts(300)
    };
    assert_eq!(
        walked(&c, &["/f"], &o),
        vec![(1, "/f"), (2, "/d"), (3, "/t"), (3, "/b")]
    );
    assert_eq!(describe(&c["/f"], 1), "[1] frame \"App\"");
    assert_eq!(describe(&c["/d"], 2), "[2] document web \"Chat\"");
    assert_eq!(
        describe(&c["/t"], 3),
        "[3] toggle button \"Kanallar\" actions=check"
    );
    assert_eq!(describe(&c["/b"], 4), "[4] button \"Menü\"");
}

#[test]
fn focus_lines_leave_out_the_focused_state() {
    let n = node("entry", "To", true, &["focused", "editable"], &[]);
    assert_eq!(describe_focused(&n, 3), "[3] entry \"To\" {editable}");
    assert_eq!(describe(&n, 3), "[3] entry \"To\" {focused,editable}");
    let only = node("document web", "Page", true, &["focused"], &[]);
    assert_eq!(describe_focused(&only, 4), "[4] document web \"Page\"");
}

#[test]
fn long_titles_are_cut_in_notes() {
    assert_eq!(short_title("Kate"), "'Kate'");
    let long = "x".repeat(100);
    assert_eq!(short_title(&long), format!("'{}'…", "x".repeat(80)));
    // The quoted part of a cut title is a substring of it, so it can
    // be passed back as `window`.
    let title = format!("{} — Mozilla Firefox", "Jahrein ChatGPT ".repeat(6));
    let note = short_title(&title);
    let quoted = note.strip_suffix('…').unwrap();
    let quoted = &quoted[1..quoted.len() - 1];
    assert!(title.to_lowercase().contains(&quoted.to_lowercase()));
    assert_eq!(
        short_title(&"ı".repeat(80)),
        format!("'{}'", "ı".repeat(80))
    );
}

#[test]
fn password_fields_show_no_text_anywhere() {
    let mut c = Cache::new();
    c.insert(
        "/form",
        texted(
            "form",
            "",
            Some("User \u{FFFC} Pass \u{FFFC}"),
            &["/u", "/pw"],
        ),
    );
    c.insert("/u", texted("entry", "User", Some("ahmet"), &[]));
    c.insert("/pw", texted("password text", "Pass", Some("hunter2"), &[]));
    let pw = &c["/pw"];
    assert_eq!(describe(pw, 5), "[5] password text \"Pass\"");
    assert_eq!(text_preview(pw, 80), "");
    // A search for the secret does not find the field (no oracle).
    assert_eq!(
        find(&c, &["/form"], "hunter", "", 10).unwrap(),
        Vec::<&str>::new()
    );
    assert_eq!(
        find(&c, &["/form"], "pass", "", 10).unwrap(),
        vec!["/form", "/pw"]
    );
    assert_eq!(
        container_text(&c, &"/form", 1000).unwrap(),
        "User ahmet Pass"
    );
    // The ordinary field still shows its text.
    assert!(describe(&c["/u"], 4).contains("text=\"ahmet\""));
}

#[test]
fn repr_matches_python() {
    assert_eq!(py_repr("a — b"), "'a — b'");
    assert_eq!(py_repr("it's"), "\"it's\"");
    assert_eq!(py_repr("a'b\"c"), "'a\\'b\"c'");
    assert_eq!(py_repr("x\ty"), "'x\\ty'");
}
