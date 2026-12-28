//! Tests of `render::surfaces`.

use crate::backend::{Cache, Info};
use crate::render::surfaces::{
    SURFACE_CHARS, Surface, file_dialog_line, surface_entries, surface_line,
};
use crate::render::tests::support::node;

#[test]
fn dialog_buttons_named_button_are_listed() {
    // Kate's save prompt (Qt 6): "button" roles in a panel, a hidden tree.
    let mut c = Cache::new();
    c.insert(
        "/d",
        node("dialog", "Close — Kate", true, &[], &["/l", "/t", "/p"]),
    );
    c.insert("/l", node("label", "Save changes?", true, &[], &[]));
    c.insert("/t", node("tree", "", false, &[], &[]));
    c.insert("/p", node("panel", "", true, &[], &["/s", "/x", "/c"]));
    c.insert("/s", node("button", "Save", true, &[], &[]));
    c.insert("/x", node("button", "Discard", true, &[], &[]));
    c.insert("/c", node("button", "Cancel", true, &[], &[]));
    let (l, _) = surface_entries(&c, &"/d", Surface::Dialog);
    assert_eq!(l.entries, vec!["/s", "/x", "/c"]);
    assert_eq!(l.message.as_deref(), Some("Save changes?"));
}

#[test]
fn surface_entries_skip_hidden_and_submenus_and_put_buttons_first() {
    let mut c = Cache::new();
    c.insert(
        "/m",
        node("popup menu", "", true, &[], &["/a", "/sep", "/sub", "/h"]),
    );
    c.insert("/a", node("menu item", "&Copy", true, &[], &[]));
    c.insert("/sep", node("separator", "", true, &[], &[]));
    c.insert("/sub", node("menu", "More", true, &[], &["/inner"]));
    c.insert("/h", node("menu item", "Hidden", false, &[], &[]));
    let (l, missing) = surface_entries(&c, &"/m", Surface::Menu);
    assert_eq!(l.entries, vec!["/a", "/sub"]);
    assert!(missing.is_empty());
    c.insert(
        "/d",
        node("dialog", "Quit?", true, &[], &["/q", "/f", "/box"]),
    );
    c.insert("/q", node("label", "Really quit?", true, &[], &[]));
    c.insert("/f", node("check box", "Don't ask again", true, &[], &[]));
    c.insert("/box", node("panel", "", true, &[], &["/ok", "/no"]));
    c.insert("/ok", node("push button", "Quit", true, &[], &[]));
    let (l, missing) = surface_entries(&c, &"/d", Surface::Dialog);
    assert_eq!(l.entries, vec!["/ok", "/f"]);
    assert_eq!(l.message.as_deref(), Some("Really quit?"));
    assert_eq!(missing, vec!["/no"]);
}

#[test]
fn a_dialogs_last_button_group_comes_first_and_views_are_not_looked_into() {
    let mut c = Cache::new();
    c.insert(
        "/d",
        node(
            "dialog",
            "Open File",
            true,
            &[],
            &["/tb", "/crumbs", "/files", "/name", "/box"],
        ),
    );
    c.insert("/tb", node("tool bar", "", true, &[], &["/back"]));
    c.insert("/crumbs", node("panel", "", true, &[], &["/home", "/docs"]));
    c.insert("/home", node("push button", "home", true, &[], &[]));
    c.insert("/docs", node("push button", "docs", true, &[], &[]));
    c.insert("/files", node("list", "", true, &[], &["/f1", "/f2"]));
    c.insert("/name", node("text", "", true, &["editable"], &[]));
    c.insert("/box", node("panel", "", true, &[], &["/open", "/cancel"]));
    c.insert("/open", node("push button", "Open", true, &[], &[]));
    c.insert("/cancel", node("push button", "Cancel", true, &[], &[]));
    let (l, missing) = surface_entries(&c, &"/d", Surface::Dialog);
    // The tool bar's and the list's children are neither entries nor
    // missing: not read.
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(
        l.entries,
        vec!["/open", "/cancel", "/home", "/docs", "/name"]
    );
    assert!(l.views && l.maybe_file_dialog(&c[&"/d"]));
    // Without a view, no file dialog; one button group keeps its order.
    c.get_mut("/d").unwrap().children = vec!["/box"];
    let (l, _) = surface_entries(&c, &"/d", Surface::Dialog);
    assert_eq!(l.entries, vec!["/open", "/cancel"]);
    assert!(!l.maybe_file_dialog(&c[&"/d"]));
    let chooser = node("file chooser", "Open", true, &[], &[]);
    assert!(l.maybe_file_dialog(&chooser));
    assert_eq!(
        file_dialog_line(&c[&"/d"]),
        "file dialog 'Open File' (use file_dialog)"
    );
}

#[test]
fn a_surface_line_names_roles_once_and_is_capped() {
    let root = node("popup menu", "", true, &[], &[]);
    let items: Vec<Info<&str>> = (0..20)
        .map(|i| node("menu item", &format!("Entry {i}"), true, &[], &[]))
        .collect();
    let entries: Vec<(u64, &Info<&str>)> = items
        .iter()
        .enumerate()
        .map(|(i, n)| (i as u64 + 1, n))
        .collect();
    let line = surface_line(&root, Surface::Menu, None, &entries);
    assert!(
        line.starts_with("popup menu (20 entries): [1] \"Entry 0\" [2] \"Entry 1\""),
        "{line}"
    );
    assert!(line.ends_with("[12] \"Entry 11\" … +8 more"), "{line}");
    let long: Vec<Info<&str>> = (0..10)
        .map(|i| {
            node(
                "push button",
                &format!("{i}{}", "x".repeat(200)),
                true,
                &[],
                &[],
            )
        })
        .collect();
    let entries: Vec<(u64, &Info<&str>)> = long.iter().map(|n| (1, n)).collect();
    let dialog = node("alert", "Error", true, &[], &[]);
    let line = surface_line(&dialog, Surface::Dialog, Some("Disk full"), &entries);
    assert!(
        line.starts_with("alert 'Error': \"Disk full\" [1] push button \"0x"),
        "{line}"
    );
    assert!(line.chars().count() < SURFACE_CHARS + 40, "{line}");
    assert!(line.ends_with("more"), "{line}");
}
