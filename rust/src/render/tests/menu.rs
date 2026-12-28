//! Tests of `render::menu`.

use serde_json::Value as Json;

use crate::backend::{Cache, Info};
use crate::render::locate::locate_all;
use crate::render::menu::{
    MENU_BAR_STOP, MENU_ITEM_ROLES, holds, is_submenu, menu_bars, menu_items, menu_norm, menu_path,
    pick_by_object_name, pick_menu_item,
};
use crate::render::roles::role_in;
use crate::render::surfaces::{Surface, surface_kind, surface_line};
use crate::render::tests::support::node;

fn menu_cache() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert(
        "/w",
        node(
            "frame",
            "notes.txt — Kate",
            true,
            &["active"],
            &["/doc", "/tb", "/mb"],
        ),
    );
    c.insert("/doc", node("text", "notes", true, &[], &["/ignored"]));
    c.insert("/tb", node("tool bar", "", true, &[], &["/hb"]));
    c.insert("/hb", node("push button", "Menüyü Aç", true, &[], &[]));
    // Hidden, as with the hamburger menu: still found.
    c.insert(
        "/mb",
        node("menu bar", "", false, &[], &["/file", "/sep", "/edit"]),
    );
    let mut file = node("menu item", "&Dosya", false, &[], &["/pop"]);
    file.actions = vec!["Show Menu".into()];
    c.insert("/file", file);
    c.insert("/sep", node("separator", "", false, &["disabled"], &[]));
    c.insert("/edit", node("menu", "Düzen", false, &[], &[]));
    c.insert(
        "/pop",
        node(
            "popup menu",
            "",
            false,
            &[],
            &["/new", "/s1", "/saveas", "/savecopy", "/quit"],
        ),
    );
    c.insert("/new", node("menu item", "Yeni", false, &[], &[]));
    c.insert("/s1", node("separator", "", false, &[], &[]));
    c.insert(
        "/saveas",
        node("menu item", "Farklı Kaydet…", false, &[], &[]),
    );
    c.insert(
        "/savecopy",
        node(
            "menu item",
            "Kopyayı Farklı Kaydet…\tCtrl+Shift+S",
            false,
            &[],
            &[],
        ),
    );
    c.insert("/quit", node("menu item", "Çık", false, &["disabled"], &[]));
    c
}

#[test]
fn menu_labels_compare_without_markers_case_or_ellipses() {
    assert_eq!(menu_norm("&Dosya"), "dosya");
    assert_eq!(menu_norm("Save _As..."), "save as");
    assert_eq!(menu_norm("Farklı Kaydet…"), menu_norm("farkli kaydet"));
    assert_eq!(menu_norm("İPTAL"), menu_norm("iptal"));
    assert_eq!(menu_norm("Rock && Roll"), "rock & roll");
    assert_eq!(menu_norm("Print\tCtrl+P"), "print");
    assert_eq!(menu_norm("  Open   Recent … "), "open recent");
}

#[test]
fn menu_bars_include_hidden_ones_and_skip_documents() {
    let c = menu_cache();
    assert_eq!(menu_bars(&c, &["/w"]).unwrap(), vec!["/mb"]);
    let mut shown = c.clone();
    shown.insert("/mb2", node("menu bar", "", true, &[], &[]));
    shown.get_mut("/tb").unwrap().children.push("/mb2");
    assert_eq!(menu_bars(&shown, &["/w"]).unwrap(), vec!["/mb2", "/mb"]);
    // "/ignored" below the text is never asked for.
    let mut gap = c.clone();
    gap.remove("/hb");
    assert_eq!(menu_bars(&gap, &["/w"]), Err(vec!["/hb"]));
}

#[test]
fn menu_items_look_through_popups_and_skip_separators() {
    let c = menu_cache();
    assert_eq!(menu_items(&c, &"/mb").unwrap(), vec!["/file", "/edit"]);
    assert_eq!(
        menu_items(&c, &"/file").unwrap(),
        vec!["/new", "/saveas", "/savecopy", "/quit"]
    );
    assert!(menu_items(&c, &"/edit").unwrap().is_empty());
    assert!(is_submenu(&c, &c["/file"]) && is_submenu(&c, &c["/edit"]));
    assert!(!is_submenu(&c, &c["/saveas"]));
    let mut gap = c.clone();
    gap.remove("/pop");
    assert_eq!(menu_items(&gap, &"/file"), Err(vec!["/pop"]));
}

/// Win11 Notepad as UIA shows it: the menu bar's entries expand, and
/// the open flyout is a "menu" in a popup window of its own, not below
/// the entry.
fn uia_menu_cache() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert(
        "/w",
        node(
            "window",
            "a.txt",
            true,
            &["active"],
            &["/host", "/doc", "/site"],
        ),
    );
    c.insert("/host", node("pane", "PopupHost", true, &[], &["/popup"]));
    c.insert("/popup", node("window", "Açılan", true, &[], &["/flyout"]));
    c.insert(
        "/flyout",
        node(
            "menu",
            "",
            true,
            &[],
            &["/new", "/sep", "/recent", "/saveas"],
        ),
    );
    c.insert("/new", node("menuitem", "Yeni sekme", true, &[], &[]));
    c.insert("/sep", node("separator", "", true, &[], &[]));
    let mut recent = node("menuitem", "En Son", true, &[], &[]);
    recent.actions = vec!["expand".into(), "collapse".into()];
    c.insert("/recent", recent);
    let mut saveas = node("menuitem", "Farklı kaydet", true, &[], &[]);
    saveas.actions = vec!["invoke".into()];
    c.insert("/saveas", saveas);
    c.insert(
        "/doc",
        node("document", "Metin düzenleyici", true, &[], &[]),
    );
    c.insert("/site", node("pane", "", true, &[], &["/mb"]));
    c.insert("/mb", node("menubar", "", true, &[], &["/file", "/edit"]));
    let mut file = node("menuitem", "Dosya", true, &["expanded"], &["/filebtn"]);
    file.actions = vec!["expand".into(), "collapse".into(), "invoke".into()];
    c.insert("/file", file);
    c.insert("/filebtn", node("button", "Dosya", true, &[], &[]));
    let mut edit = node("menuitem", "Düzenle", true, &[], &[]);
    edit.actions = vec!["expand".into(), "collapse".into(), "invoke".into()];
    c.insert("/edit", edit);
    c
}

#[test]
fn uia_menu_roles_count_as_their_at_spi_spellings() {
    let c = uia_menu_cache();
    assert_eq!(menu_bars(&c, &["/w"]).unwrap(), vec!["/mb"]);
    assert_eq!(menu_items(&c, &"/mb").unwrap(), vec!["/file", "/edit"]);
    // The entry holds only its own button: the flyout is elsewhere.
    assert!(menu_items(&c, &"/file").unwrap().is_empty());
    assert_eq!(
        menu_items(&c, &"/flyout").unwrap(),
        vec!["/new", "/recent", "/saveas"]
    );
    assert!(is_submenu(&c, &c["/file"]) && is_submenu(&c, &c["/recent"]));
    assert!(!is_submenu(&c, &c["/saveas"]) && !is_submenu(&c, &c["/new"]));
    assert_eq!(surface_kind("menu"), Some(Surface::Menu));
    assert!(role_in("menuitem", &MENU_ITEM_ROLES));
    assert!(role_in("menubar", &MENU_BAR_STOP));
    assert!(!role_in("menuitem", &["menu"]));
    // The flyout holds "En Son", whose submenu is another flyout.
    assert!(holds(&c, &"/flyout", &"/recent") && holds(&c, &"/w", &"/saveas"));
    assert!(!holds(&c, &"/flyout", &"/file"));
    let entries: Vec<(u64, &Info<&str>)> = ["/new", "/recent"]
        .iter()
        .enumerate()
        .map(|(i, id)| (i as u64 + 1, &c[id]))
        .collect();
    let line = surface_line(&c["/flyout"], Surface::Menu, None, &entries);
    assert_eq!(line, "menu (2 entries): [1] \"Yeni sekme\" [2] \"En Son\"");
    // The entry, not the button inside it that shows its label.
    let mut c = c;
    c.get_mut("/filebtn").unwrap().actions = vec!["invoke".into()];
    let m = locate_all(&c, &["/w"], "Dosya", "", true, "")
        .unwrap()
        .unwrap();
    assert_eq!(m.picked, vec![("/file", "/w")]);
}

#[test]
fn menu_entries_are_picked_exactly_then_by_a_unique_part() {
    let c = menu_cache();
    let items = menu_items(&c, &"/file").unwrap();
    assert_eq!(pick_menu_item(&c, &items, "farklı kaydet"), Ok("/saveas"));
    assert_eq!(
        pick_menu_item(&c, &items, "FARKLI KAYDET..."),
        Ok("/saveas")
    );
    assert_eq!(pick_menu_item(&c, &items, "kopya"), Ok("/savecopy"));
    let err = pick_menu_item(&c, &items, "kaydet").unwrap_err();
    assert!(
        err.contains("several") && err.contains("\"Farklı Kaydet…\""),
        "{err}"
    );
    let err = pick_menu_item(&c, &items, "Save As").unwrap_err();
    assert!(
        err.contains("there are: \"Yeni\", \"Farklı Kaydet…\""),
        "{err}"
    );
    let top = menu_items(&c, &"/mb").unwrap();
    assert_eq!(pick_menu_item(&c, &top, "dosya"), Ok("/file"));
}

#[test]
fn english_paths_find_kde_entries_by_object_name() {
    let bar = "QApplication.MainWindow#1.QMenuBar";
    let top = vec![(1, format!("{bar}.file")), (2, format!("{bar}.edit"))];
    assert_eq!(pick_by_object_name(&top, "File"), Some(1));
    assert_eq!(pick_by_object_name(&top, "Edit"), Some(2));
    assert_eq!(pick_by_object_name(&top, "View"), None);
    let file = vec![
        (3, format!("{bar}.file.file.file_save")),
        (4, format!("{bar}.file.file.file_save_as")),
        (5, format!("{bar}.file.file.file_save_as_with_encoding")),
        (6, format!("{bar}.file.file.file_close")),
        (7, format!("{bar}.file.file.file_close_other")),
    ];
    assert_eq!(pick_by_object_name(&file, "Save As..."), Some(4));
    assert_eq!(pick_by_object_name(&file, "Save As…"), Some(4));
    assert_eq!(pick_by_object_name(&file, "save"), Some(3));
    assert_eq!(pick_by_object_name(&file, "Close"), Some(6));
    // Not ASCII: a translated label, never matched against object names.
    assert_eq!(pick_by_object_name(&file, "Kaydet"), None);
}

#[test]
fn menu_paths_are_lists_or_split_at_arrows() {
    let p = |v: Json| menu_path(Some(&v));
    assert_eq!(
        p(Json::from("Dosya > Farklı Kaydet…")).unwrap(),
        vec!["Dosya", "Farklı Kaydet…"]
    );
    assert_eq!(
        p(serde_json::json!(["A > B", " C "])).unwrap(),
        vec!["A > B", "C"]
    );
    assert!(p(Json::from("")).unwrap().is_empty());
    assert!(menu_path(None).unwrap().is_empty());
    assert!(p(serde_json::json!(["A", 3])).is_err());
    assert!(p(serde_json::json!(["A", " "])).is_err());
    assert!(p(serde_json::json!(5)).is_err());
}
