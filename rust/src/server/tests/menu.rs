//! menu.

use std::collections::HashMap;

use serde_json::json;

use crate::backend::Info;
use crate::server::tests::fake::{FAKE_POPUP_HOST, fake_node};
use crate::server::tests::support::{Session, call_tool, local, reply_text, session};

/// The fake window as a KDE app with its menu bar hidden behind a
/// hamburger button: File (Qt-style popup, entries in the tree while
/// closed) and Tools (Firefox-style, empty until opened).
fn fake_menus(s: &Session) {
    *s.focus.borrow_mut() = Info {
        role: "frame".into(),
        name: "notes.txt — Fake".into(),
        showing: true,
        states: vec!["active"],
        children: vec![20],
        ..Info::default()
    };
    let mut n = s.nodes.borrow_mut();
    let mut bar = fake_node("menu bar", "", &[21, 30]);
    bar.showing = false;
    bar.actions.clear();
    n.insert(20, bar);
    let mut file = fake_node("menu item", "&File", &[22]);
    file.actions = vec!["Show Menu".into()];
    n.insert(21, file);
    n.insert(22, fake_node("popup menu", "", &[23, 28, 24, 25]));
    n.insert(23, fake_node("menu item", "Save As…", &[]));
    n.insert(28, fake_node("separator", "", &[]));
    let mut quit = fake_node("menu item", "Quit", &[]);
    quit.states = vec!["disabled"];
    n.insert(24, quit);
    let mut recent = fake_node("menu item", "Open Recent", &[26]);
    recent.actions = vec!["Show Menu".into()];
    n.insert(25, recent);
    n.insert(26, fake_node("popup menu", "", &[27]));
    n.insert(27, fake_node("menu item", "a.txt", &[]));
    let mut tools = fake_node("menu", "Tools", &[]);
    tools.actions = vec!["click".into()];
    n.insert(30, tools);
}

#[test]
fn menu_lists_and_invokes_entries_by_path() {
    local(async {
        let mut s = session("menu");
        fake_menus(&s);
        let r = call_tool(&mut s, 2, "menu", json!({"app": "fake"})).await;
        let text = reply_text(&r).to_string();
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(text.starts_with("fake's menu bar (hidden"), "{text}");
        assert!(text.contains("[1] menu item \"&File\" (submenu)"), "{text}");
        assert!(text.contains("[2] menu \"Tools\" (submenu)"), "{text}");
        let r = call_tool(
            &mut s,
            3,
            "menu",
            json!({"app": "fake", "path": "file > SAVE AS"}),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "\"&File > Save As…\" -> ok; effect: no visible change",
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 23");
        let r = call_tool(
            &mut s,
            4,
            "menu",
            json!({"app": "fake", "path": ["File", "recent"]}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.starts_with("\"&File > Open Recent\":\n"), "{text}");
        assert!(text.contains("menu item \"a.txt\""), "{text}");
        let r = call_tool(
            &mut s,
            5,
            "menu",
            json!({"app": "fake", "path": "File > Quit"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("is disabled"), "{r}");
        let r = call_tool(
            &mut s,
            6,
            "menu",
            json!({"app": "fake", "path": "File > Print"}),
        )
        .await;
        assert!(
            reply_text(&r).contains("there are: \"Save As…\", \"Quit\", \"Open Recent\""),
            "{r}"
        );
        let before = s.keys.borrow().len();
        // Tools has no entries until opened: opened, then the entry runs.
        let r = call_tool(
            &mut s,
            7,
            "menu",
            json!({"app": "fake", "path": "Tools > Opened"}),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "\"Tools > Opened\" -> ok; effect: no visible change",
            "{r}"
        );
        // A shift tap first: on Wayland a popup shows only after input.
        assert_eq!(
            s.keys.borrow()[before..].to_vec(),
            vec![
                "down shift".to_string(),
                "up shift".to_string(),
                "action 0 on 30".to_string(),
                "action 0 on 99".to_string()
            ]
        );
        let r = call_tool(&mut s, 8, "menu", json!({"app": "evil"})).await;
        assert!(reply_text(&r).contains("is not in"), "{r}");
    });
}

/// The fake window as Win11 Notepad through UIA: menu bar entries
/// that expand, whose submenus open as flyouts in a popup host.
fn fake_flyout_menus(s: &Session) {
    *s.focus.borrow_mut() = Info {
        role: "window".into(),
        name: "notes.txt - Fake".into(),
        showing: true,
        states: vec!["active"],
        children: vec![FAKE_POPUP_HOST, 41],
        ..Info::default()
    };
    let entry = |name: &str, kids: &[u32]| Info {
        actions: vec!["expand".into(), "collapse".into(), "invoke".into()],
        operable: true,
        ..fake_node("menuitem", name, kids)
    };
    let leaf = |name: &str| Info {
        actions: vec!["invoke".into()],
        ..fake_node("menuitem", name, &[])
    };
    let mut n = s.nodes.borrow_mut();
    n.insert(FAKE_POPUP_HOST, fake_node("pane", "PopupHost", &[]));
    n.insert(41, fake_node("menubar", "", &[42]));
    n.insert(42, entry("Dosya", &[43]));
    // The entry's label is a button of the same name.
    n.insert(43, fake_node("button", "Dosya", &[]));
    n.insert(44, fake_node("menu", "", &[45, 46]));
    n.insert(45, leaf("Farklı kaydet"));
    n.insert(46, entry("En Son", &[]));
    n.insert(47, fake_node("menu", "", &[48]));
    n.insert(48, leaf("a.txt"));
    s.shown.uia_roles.set(true);
    *s.shown.flyouts.borrow_mut() = HashMap::from([(42, 44), (46, 47)]);
}

#[test]
fn menus_open_as_flyouts_apart_from_their_entries() {
    local(async {
        let mut s = session("menu-flyout");
        fake_flyout_menus(&s);
        let r = call_tool(&mut s, 2, "menu", json!({"app": "fake", "path": "Dosya"})).await;
        let text = reply_text(&r).to_string();
        assert!(text.starts_with("\"Dosya\":\n"), "{text}");
        assert!(text.contains("menuitem \"Farklı kaydet\""), "{text}");
        assert!(
            text.contains("\"En Son\" actions=click (submenu)"),
            "{text}"
        );
        assert!(text.contains("(opened \"Dosya\" to read it"), "{text}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 42");
        // The submenu of En Son, not the flyout holding it.
        let r = call_tool(
            &mut s,
            3,
            "menu",
            json!({"app": "fake", "path": "Dosya > En Son"}),
        )
        .await;
        let text = reply_text(&r).to_string();
        assert!(text.contains("menuitem \"a.txt\""), "{text}");
        assert!(!text.contains("Farklı kaydet"), "{text}");
        let r = call_tool(
            &mut s,
            4,
            "menu",
            json!({"app": "fake", "path": "Dosya > Farklı kaydet"}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with("\"Dosya > Farklı kaydet\" -> ok"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 45");
        // act takes the entry, not its label's button, expands it by
        // default and lists the flyout it opened.
        s.nodes
            .borrow_mut()
            .get_mut(&FAKE_POPUP_HOST)
            .unwrap()
            .children
            .clear();
        let r = call_tool(&mut s, 5, "act", json!({"app": "fake", "query": "Dosya"})).await;
        let text = reply_text(&r);
        assert!(text.contains("menuitem \"Dosya\""), "{text}");
        assert!(text.contains("expand -> ok"), "{text}");
        assert!(
            text.contains("\nopened: menu (2 entries): [") && text.contains("\"En Son\""),
            "{text}"
        );
        // Opened again (the same flyout): listed again.
        let r = call_tool(&mut s, 6, "act", json!({"app": "fake", "query": "Dosya"})).await;
        assert!(
            reply_text(&r).contains("\nopened: menu (2 entries): ["),
            "{r}"
        );
    });
}
