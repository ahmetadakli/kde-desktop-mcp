//! Menus and dialogs an input opened.

use serde_json::json;

use crate::server::tests::fake::{FAKE_WINDOWS, fake_node};
use crate::server::tests::support::{
    Session, call_tool, focus_id, id_before, local, reply_text, session,
};

#[test]
fn input_notes_a_window_that_came_to_the_front() {
    local(async {
        let mut s = session("window-note");
        // The first input only learns which window is in front.
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert!(!reply_text(&r).contains("active window now"), "{r}");
        *s.active.borrow_mut() = (FAKE_WINDOWS[2].0.to_string(), FAKE_WINDOWS[2].1.to_string());
        // It came to the front between two inputs (a dialog opening
        // after a reply): the next input says so.
        let r = call_tool(&mut s, 3, "key", json!({"combo": "b"})).await;
        let want = format!("; before it, '{}' had come to the front", FAKE_WINDOWS[2].1);
        assert!(reply_text(&r).ends_with(&want), "{r}");
        let r = call_tool(&mut s, 4, "key", json!({"combo": "c"})).await;
        assert!(!reply_text(&r).contains("active window now"), "{r}");
    });
}

/// A context menu (40) with Copy, Paste, a checked Wrap entry and a
/// separator; a save dialog (60) asking with Save, Discard and Cancel;
/// a combo box (69) whose list (70) holds two entries.
fn fake_surfaces(s: &Session) {
    let mut nodes = s.nodes.borrow_mut();
    nodes.insert(40, fake_node("popup menu", "", &[41, 42, 43, 44]));
    nodes.insert(41, fake_node("menu item", "Copy", &[]));
    nodes.insert(42, fake_node("menu item", "Paste", &[]));
    let mut wrap = fake_node("check menu item", "Wrap", &[]);
    wrap.states = vec!["checked"];
    nodes.insert(43, wrap);
    nodes.insert(44, fake_node("separator", "", &[]));
    nodes.insert(60, fake_node("dialog", "Save?", &[61, 62, 63, 64]));
    nodes.insert(61, fake_node("label", "Save changes to notes.txt?", &[]));
    nodes.insert(62, fake_node("push button", "Save", &[]));
    nodes.insert(63, fake_node("push button", "Discard", &[]));
    nodes.insert(64, fake_node("push button", "Cancel", &[]));
    nodes.insert(69, fake_node("combo box", "Encoding", &[70]));
    nodes.insert(70, fake_node("list", "", &[71, 72]));
    nodes.insert(71, fake_node("list item", "UTF-8", &[]));
    nodes.insert(72, fake_node("list item", "Latin-1", &[]));
    nodes.insert(80, fake_node("label", "Saved", &[]));
    s.shown.parents.borrow_mut().insert(70, 69);
    s.shown.live.set(true);
}

#[test]
fn a_right_click_lists_the_context_menu_it_opened() {
    local(async {
        let mut s = session("surface-menu");
        fake_surfaces(&s);
        let id = focus_id(&mut s, 2).await;
        // The menu and its entries each say they show.
        s.shown.next.borrow_mut().extend([40, 41, 42, 43]);
        let r = call_tool(&mut s, 3, "click", json!({"id": id, "button": "right"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("\nopened: popup menu (3 entries): ["),
            "{text}"
        );
        assert!(
            text.contains("\"Paste\" [") && text.contains("] check menu item \"Wrap\" {checked}"),
            "{text}"
        );
        assert_eq!(text.matches("opened:").count(), 1, "{text}");
        // Its ids work as they are.
        let copy = id_before(text, "Copy");
        let r = call_tool(&mut s, 4, "act", json!({"id": copy})).await;
        assert!(reply_text(&r).starts_with("Press -> ok"), "{r}");
        assert!(s.keys.borrow().iter().any(|k| k == "action 0 on 41"));
        // Nothing opened by the action: nothing listed.
        assert!(!reply_text(&r).contains("opened:"), "{r}");
    });
}

#[test]
fn act_key_and_a_combo_click_list_what_they_opened() {
    local(async {
        let mut s = session("surface-kinds");
        fake_surfaces(&s);
        let id = focus_id(&mut s, 2).await;
        // An action that opens a menu: listed after the effect line.
        s.shown.next.borrow_mut().push(40);
        let r = call_tool(&mut s, 3, "act", json!({"id": id})).await;
        let text = reply_text(&r);
        assert!(text.contains("; effect: "), "{text}");
        assert!(
            text.contains("\nopened: popup menu (3 entries): "),
            "{text}"
        );
        // A shortcut that opens a dialog: its question and buttons,
        // buttons named once by role.
        s.shown.next.borrow_mut().extend([62, 63, 64, 60]);
        let r = call_tool(&mut s, 4, "key", json!({"combo": "ctrl+s"})).await;
        let text = reply_text(&r);
        let at = text.find("\nopened: dialog 'Save?': ").expect(text);
        let line = &text[at..];
        assert!(
            line.contains("\"Save changes to notes.txt?\" [")
                && line.contains("] push button \"Save\" [")
                && line.contains("] \"Discard\" [")
                && line.contains("] \"Cancel\""),
            "{line}"
        );
        // Its buttons were not listed again on their own.
        assert_eq!(text.matches("opened:").count(), 1, "{text}");
        // A combo box's list, shown by a plain click on the combo box.
        let r = call_tool(&mut s, 5, "find", json!({"app": "fake", "query": "OK"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        s.focus.borrow_mut().role = "combo box".into();
        s.shown.next.borrow_mut().push(70);
        let r = call_tool(&mut s, 6, "click", json!({"app": "fake", "query": "OK"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("\nopened: list (2 entries): [") && text.contains("\"Latin-1\""),
            "{text}"
        );
        // A list outside a combo box is no surface.
        s.shown.parents.borrow_mut().clear();
        s.shown.next.borrow_mut().push(70);
        let r = call_tool(&mut s, 7, "click", json!({"app": "fake", "query": "OK"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
    });
}

#[test]
fn nothing_opened_costs_no_reads_and_adds_nothing() {
    local(async {
        let mut s = session("surface-none");
        fake_surfaces(&s);
        let id = focus_id(&mut s, 2).await;
        let (ids, reads) = (s.shown.identities.get(), s.reads.prefetches.get());
        // No event: no read beyond the id's own check.
        let r = call_tool(&mut s, 3, "click", json!({"id": id})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        let r = call_tool(&mut s, 4, "key", json!({"combo": "ctrl+s"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        let r = call_tool(&mut s, 5, "type_text", json!({"text": "x"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        assert_eq!(s.shown.identities.get(), ids + 1);
        assert_eq!(s.reads.prefetches.get(), reads);
        // Something shown that is no menu or dialog: its role is read,
        // nothing more.
        s.shown.next.borrow_mut().push(80);
        let r = call_tool(&mut s, 6, "key", json!({"combo": "a"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        assert_eq!(s.shown.identities.get(), ids + 2);
        assert_eq!(s.reads.prefetches.get(), reads);
        // A menu that closed again before the reply is not listed.
        s.nodes.borrow_mut().get_mut(&40).unwrap().showing = false;
        s.shown.next.borrow_mut().push(40);
        let r = call_tool(
            &mut s,
            7,
            "mouse",
            json!({"x": 5, "y": 5, "button": "right"}),
        )
        .await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
    });
}

#[test]
fn without_events_likely_openers_scan_the_app_windows_once() {
    local(async {
        let mut s = session("surface-scan");
        fake_surfaces(&s);
        s.shown.live.set(false);
        s.more_windows.borrow_mut().push(60);
        // A plain key looks at nothing.
        let ids = s.shown.identities.get();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        assert_eq!(s.shown.identities.get(), ids);
        // One that may open a dialog looks at the app's windows.
        let r = call_tool(&mut s, 3, "key", json!({"combo": "ctrl+s"})).await;
        assert!(reply_text(&r).contains("\nopened: dialog 'Save?': "), "{r}");
        // Still open: not listed again.
        let r = call_tool(&mut s, 4, "key", json!({"combo": "ctrl+o"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
    });
}

#[test]
fn close_window_lists_the_save_prompt_it_left_open() {
    local(async {
        let mut s = session("surface-close");
        fake_surfaces(&s);
        s.shown.close_opens.set(Some(60));
        let r = call_tool(
            &mut s,
            2,
            "close_window",
            json!({"query": "notes", "confirm": true}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("still open, showing dialog 'Save?': \"Save changes to notes.txt?\"")
                && text.contains("] push button \"Save\" ["),
            "{text}"
        );
        // Listed once, not again after the effect line.
        assert!(!text.contains("opened:"), "{text}");
        let save = id_before(text, "Save");
        let r = call_tool(&mut s, 3, "act", json!({"id": save})).await;
        assert!(reply_text(&r).starts_with("Press -> ok"), "{r}");
    });
}

#[test]
fn close_window_lists_a_dialog_the_backend_names_without_its_role() {
    local(async {
        let mut s = session("surface-close-uia");
        fake_surfaces(&s);
        s.shown.uia_roles.set(true);
        s.shown.names_dialogs.set(true);
        // UIA calls a save prompt a "window", with plain buttons.
        {
            let mut nodes = s.nodes.borrow_mut();
            nodes.get_mut(&60).unwrap().role = "window".into();
            nodes.get_mut(&62).unwrap().role = "button".into();
        }
        s.shown.close_opens.set(Some(60));
        let r = call_tool(
            &mut s,
            2,
            "close_window",
            json!({"query": "notes", "confirm": true}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("still open, showing dialog 'Save?'")
                && text.contains("] button \"Save\" ["),
            "{text}"
        );
        let save = id_before(text, "Save");
        let r = call_tool(&mut s, 3, "act", json!({"id": save})).await;
        assert!(reply_text(&r).starts_with("Press -> ok"), "{r}");
    });
}

#[test]
fn a_surface_whose_app_name_cannot_be_read_is_not_listed() {
    local(async {
        let mut s = session("surface-nameless");
        fake_surfaces(&s);
        // Another app's menu (another bus) whose name reads empty: not
        // taken for the active app's, so neither listed nor given ids.
        {
            let mut nodes = s.nodes.borrow_mut();
            nodes.insert(90, fake_node("popup menu", "", &[91]));
            nodes.insert(91, fake_node("menu item", "Delete all", &[]));
        }
        s.shown.nameless.borrow_mut().extend([90, 91]);
        s.shown.next.borrow_mut().extend([90, 40]);
        let r = call_tool(
            &mut s,
            2,
            "mouse",
            json!({"x": 5, "y": 5, "button": "right"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.contains("\nopened: popup menu (3 entries)"), "{text}");
        assert!(!text.contains("Delete all"), "{text}");
        assert_eq!(text.matches("opened:").count(), 1, "{text}");
    });
}

#[test]
fn without_surface_roles_nothing_waits_or_scans() {
    local(async {
        let mut s = session("surface-uia");
        fake_surfaces(&s);
        s.shown.live.set(false);
        s.shown.uia_roles.set(true);
        s.more_windows.borrow_mut().push(60);
        let ids = s.shown.identities.get();
        for (n, combo) in [(2, "ctrl+s"), (3, "menu")] {
            let r = call_tool(&mut s, n, "key", json!({"combo": combo})).await;
            assert!(!reply_text(&r).contains("opened:"), "{r}");
        }
        let id = focus_id(&mut s, 4).await;
        let r = call_tool(&mut s, 5, "act", json!({"id": id})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        // No window's role read (but the act's own target check).
        assert_eq!(s.shown.identities.get(), ids + 1);
        // close_window gives the plain hint.
        s.shown.close_opens.set(Some(60));
        let r = call_tool(
            &mut s,
            6,
            "close_window",
            json!({"query": "notes", "confirm": true}),
        )
        .await;
        assert!(
            reply_text(&r).contains("probably asking whether to save"),
            "{r}"
        );
    });
}

#[test]
fn a_dialog_that_opened_after_a_reply_is_listed_by_the_next() {
    local(async {
        let mut s = session("surface-late");
        fake_surfaces(&s);
        let id = focus_id(&mut s, 2).await;
        // A plain click: nothing showed before its reply.
        let r = call_tool(&mut s, 3, "click", json!({"id": id})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        // The dialog it opened shows a few ms later.
        s.shown.next.borrow_mut().extend([62, 63, 64, 60]);
        s.shown.input();
        let r = call_tool(&mut s, 4, "key", json!({"combo": "a"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("\nbefore it, opened: dialog 'Save?': \"Save changes"),
            "{text}"
        );
        assert_eq!(text.matches("opened:").count(), 1, "{text}");
        // Its ids work.
        let save = id_before(text, "Save");
        let r = call_tool(&mut s, 5, "act", json!({"id": save})).await;
        assert!(reply_text(&r).starts_with("Press -> ok"), "{r}");
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        // Listed once: an act's reply after more shows, but not again.
        s.shown.next.borrow_mut().extend([60, 40]);
        s.shown.input();
        let r = call_tool(&mut s, 6, "act", json!({"id": id})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("\nbefore it, opened: dialog 'Save?'"),
            "{text}"
        );
        assert!(text.contains("before it, opened: popup menu"), "{text}");
        // Something shown again after the reply of a call that listed
        // it is not listed again.
        s.shown.next.borrow_mut().push(40);
        s.shown.input();
        let r = call_tool(&mut s, 7, "key", json!({"combo": "b"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
    });
}

#[test]
fn a_surface_listed_once_is_not_read_again() {
    local(async {
        let mut s = session("surface-reads");
        fake_surfaces(&s);
        s.shown.close_opens.set(Some(60));
        let reads = s.reads.prefetches.get();
        let r = call_tool(
            &mut s,
            2,
            "close_window",
            json!({"query": "notes", "confirm": true}),
        )
        .await;
        assert!(reply_text(&r).contains("showing dialog 'Save?'"), "{r}");
        // The dialog and its children: two reads, none in the effect line.
        assert_eq!(s.reads.prefetches.get(), reads + 2);
        // Scanning without events: a dialog still open is checked by
        // its own node only.
        s.shown.live.set(false);
        let r = call_tool(&mut s, 3, "key", json!({"combo": "ctrl+s"})).await;
        assert!(reply_text(&r).contains("opened: dialog 'Save?'"), "{r}");
        let reads = s.reads.prefetches.get();
        let r = call_tool(&mut s, 4, "key", json!({"combo": "ctrl+o"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        assert_eq!(s.reads.prefetches.get(), reads + 1);
        // Once hidden, it is listed again when it shows.
        s.nodes.borrow_mut().get_mut(&60).unwrap().showing = false;
        let r = call_tool(&mut s, 5, "key", json!({"combo": "ctrl+o"})).await;
        assert!(!reply_text(&r).contains("opened:"), "{r}");
        s.nodes.borrow_mut().get_mut(&60).unwrap().showing = true;
        let r = call_tool(&mut s, 6, "key", json!({"combo": "ctrl+o"})).await;
        assert!(reply_text(&r).contains("opened: dialog 'Save?'"), "{r}");
    });
}

#[test]
fn a_file_dialog_is_named_for_file_dialog_and_others_skip_their_views() {
    local(async {
        let mut s = session("surface-file");
        fake_surfaces(&s);
        {
            let mut nodes = s.nodes.borrow_mut();
            nodes.insert(
                100,
                fake_node("dialog", "Open File", &[101, 108, 103, 104, 105]),
            );
            nodes.insert(101, fake_node("tool bar", "", &[102]));
            nodes.insert(102, fake_node("push button", "Back", &[]));
            nodes.insert(108, fake_node("panel", "", &[109, 110]));
            nodes.insert(109, fake_node("push button", "home", &[]));
            nodes.insert(110, fake_node("push button", "docs", &[]));
            nodes.insert(103, fake_node("list", "", &[111]));
            nodes.insert(111, fake_node("list item", "notes.txt", &[]));
            let mut name = fake_node("text", "", &[]);
            name.states = vec!["editable"];
            nodes.insert(104, name);
            nodes.insert(105, fake_node("panel", "", &[106, 107]));
            nodes.insert(106, fake_node("push button", "Open", &[]));
            nodes.insert(107, fake_node("push button", "Cancel", &[]));
        }
        // Not one file_dialog fills: its buttons, OK and Cancel first,
        // without the tool bar's or the file list's.
        s.shown.next.borrow_mut().push(100);
        let r = call_tool(&mut s, 2, "key", json!({"combo": "ctrl+o"})).await;
        let text = reply_text(&r);
        let at = text.find("\nopened: dialog 'Open File': [").expect(text);
        let line = &text[at..];
        assert!(
            line.find("\"Open\"") < line.find("\"home\"")
                && line.find("\"Cancel\"") < line.find("\"home\""),
            "{line}"
        );
        assert!(
            !line.contains("Back") && !line.contains("notes.txt"),
            "{line}"
        );
        // One it fills: named, nothing read for entries.
        s.shown.file_dialogs.borrow_mut().push(100);
        s.shown.next.borrow_mut().push(100);
        let r = call_tool(&mut s, 3, "key", json!({"combo": "ctrl+o"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("\nopened: file dialog 'Open File' (use file_dialog)"),
            "{text}"
        );
        assert!(!text.contains("\"Open\""), "{text}");
    });
}
