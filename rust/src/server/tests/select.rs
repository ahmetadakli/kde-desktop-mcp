//! act's select.

use serde_json::json;

use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    actions_run, call_tool, fake_combo, fake_window, focus_id, is_error, local, reply_text,
    session, with_actions, with_states,
};

#[test]
fn select_picks_an_entry_without_the_pointer_and_verifies() {
    local(async {
        let mut s = session("select");
        fake_combo(&s, false, "UTF-8", &["Toggle"]);
        let q = |option: &str| json!({"app": "fake", "query": "UTF-8", "role": "combo box", "option": option});
        let r = call_tool(&mut s, 2, "act", q("utf-8")).await;
        assert!(
            reply_text(&r).starts_with(
                "[1] combo box \"UTF-8\" actions=Show Menu: already \"UTF-8\"; nothing sent"
            ),
            "{r}"
        );
        let r = call_tool(&mut s, 3, "act", q("Latin")).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("no entry \"Latin\" here; there are: \"UTF-8\", \"UTF-16\", \"ISO-8859-1\"; nothing sent"),
            "{r}"
        );
        // Selection that picks it.
        s.sem.selection.set(Some(true));
        let r = call_tool(&mut s, 4, "act", q("utf-16")).await;
        assert!(
            reply_text(&r).contains(": \"UTF-16\" selected (Selection; verified)"),
            "{r}"
        );
        assert_eq!(s.nodes.borrow()[&10].name, "UTF-16");
        assert_eq!(actions_run(&s), 0);
    });
}

#[test]
fn select_falls_back_to_the_entry_action_and_reports_a_contradiction() {
    local(async {
        let mut s = session("select-fallback");
        // Firefox: the control is named after its label; the entry's
        // select action picks it.
        fake_combo(&s, false, "Encoding", &["select"]);
        let q = |option: &str| json!({"app": "fake", "query": "Encoding", "option": option});
        let r = call_tool(&mut s, 2, "act", q("ISO")).await;
        assert!(
            reply_text(&r).contains(": \"ISO-8859-1\" selected (select; verified)"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 14");
        let r = call_tool(&mut s, 3, "act", q("ISO")).await;
        assert!(
            reply_text(&r).contains("already \"ISO-8859-1\"; nothing sent"),
            "{r}"
        );
        // Qt: Selection marks the hidden list's entry but the combo box
        // still shows the old value; Toggle is never run, and keys
        // need focus.
        fake_combo(&s, false, "UTF-8", &["Toggle"]);
        s.sem.selection.set(Some(false));
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"app": "fake", "query": "UTF-8", "role": "combo box", "option": "UTF-16"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains(
                "sent Selection, but it shows \"UTF-8\" afterwards; the key fallback: opened its list (Show Menu), but no list showed"
            ),
            "{r}"
        );
        // The Firefox step's action, and Show Menu opening the list.
        assert_eq!(actions_run(&s), 2);
    });
}

#[test]
fn select_moves_a_closed_combo_box_with_arrow_keys() {
    local(async {
        let mut s = session("select-keys");
        fake_combo(&s, true, "UTF-8", &["Toggle"]);
        s.sem.focusable.set(true);
        let id = focus_id(&mut s, 2).await;
        let r = call_tool(&mut s, 3, "act", json!({"id": id, "option": "ISO-8859-1"})).await;
        assert_eq!(
            reply_text(&r),
            "\"ISO-8859-1\" selected (focus (grab_focus) + key down x2; verified); effect: changed",
            "{r}"
        );
        let downs = s.keys.borrow().iter().filter(|k| *k == "down down").count();
        assert_eq!(downs, 2);
        let r = call_tool(&mut s, 4, "act", json!({"id": id, "option": "UTF-8"})).await;
        assert!(
            reply_text(&r)
                .starts_with("\"UTF-8\" selected (focus (grab_focus) + key up x2; verified)"),
            "{r}"
        );
    });
}

#[test]
fn select_opens_a_menu_button_that_lists_no_entries() {
    local(async {
        let mut s = session("select-menu");
        fake_window(&s, &[10, 20]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(
                10,
                with_actions(
                    fake_node("push button", "Sort", &[]),
                    &["Press", "Show Menu"],
                ),
            );
            let mut popup = fake_node("popup menu", "", &[21, 22]);
            popup.showing = false;
            n.insert(20, popup);
            n.insert(
                21,
                with_actions(fake_node("radio menu item", "By name", &[]), &["click"]),
            );
            n.insert(
                22,
                with_actions(fake_node("radio menu item", "By date", &[]), &["click"]),
            );
        }
        // Firefox: its menus are not opened through accessibility.
        s.sem.no_menu_open.set(true);
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "Sort", "option": "date"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("lists no entries until opened, and opening its menu"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
        s.sem.no_menu_open.set(false);
        // The popup shows once opened (here: right away).
        s.nodes.borrow_mut().get_mut(&20).unwrap().showing = true;
        let r = call_tool(
            &mut s,
            3,
            "act",
            json!({"app": "fake", "query": "Sort", "option": "date"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.contains("opened it (Show Menu); "), "{r}");
        assert_eq!(
            s.keys
                .borrow()
                .iter()
                .filter(|k| k.starts_with("action"))
                .cloned()
                .collect::<Vec<_>>(),
            vec!["action 1 on 10", "action 0 on 22"]
        );
    });
}

#[test]
fn select_never_presses_a_control_that_lists_no_entries() {
    local(async {
        let mut s = session("select-plain");
        fake_window(&s, &[10, 11]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(
                10,
                with_actions(fake_node("push button", "Apply", &[]), &["Press"]),
            );
            n.insert(
                11,
                with_actions(fake_node("list item", "report.pdf", &[]), &["activate"]),
            );
        }
        for (i, (query, role)) in [("Apply", "push button"), ("report.pdf", "list item")]
            .into_iter()
            .enumerate()
        {
            let r = call_tool(
                &mut s,
                2 + i as u64,
                "act",
                json!({"app": "fake", "query": query, "option": "x"}),
            )
            .await;
            assert!(is_error(&r), "{r}");
            assert!(
                reply_text(&r).contains(&format!(
                    "it lists no entries ({role}): not a combo box, list or menu button; \
                     nothing sent"
                )),
                "{r}"
            );
        }
        assert_eq!(actions_run(&s), 0);
        // A button that says it has a popup is opened.
        s.nodes
            .borrow_mut()
            .get_mut(&10)
            .unwrap()
            .states
            .push("has popup");
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"app": "fake", "query": "Apply", "option": "x"}),
        )
        .await;
        assert!(reply_text(&r).contains("opened it (Press)"), "{r}");
        // An empty option is no option: a plain act.
        let r = call_tool(
            &mut s,
            5,
            "act",
            json!({"app": "fake", "query": "report.pdf", "option": "", "action": ""}),
        )
        .await;
        assert!(reply_text(&r).contains("activate -> ok"), "{r}");
    });
}

#[test]
fn select_in_a_multi_selection_list_says_what_else_stays_selected() {
    local(async {
        let mut s = session("select-multi");
        fake_window(&s, &[40]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("list", "Files", &[41, 42, 43]));
            n.insert(
                41,
                with_states(fake_node("list item", "a.txt", &[]), &["selected"]),
            );
            n.insert(
                42,
                with_states(fake_node("list item", "b.txt", &[]), &["selected"]),
            );
            n.insert(43, fake_node("list item", "c.txt", &[]));
        }
        s.sem.selection.set(Some(true));
        s.sem.adds.set(true);
        let q = |option: &str| json!({"app": "fake", "query": "Files", "role": "list", "option": option});
        // b.txt is selected, but along with a.txt: not "already".
        let r = call_tool(&mut s, 2, "act", q("b.txt")).await;
        assert!(
            reply_text(&r).contains(
                "\"b.txt\" selected (Selection; verified); 1 other entry stays selected too"
            ),
            "{r}"
        );
        let r = call_tool(&mut s, 3, "act", q("c.txt")).await;
        assert!(
            reply_text(&r).contains("; 2 other entries stay selected too"),
            "{r}"
        );
        // A list that keeps one selected says nothing more.
        s.sem.adds.set(false);
        let r = call_tool(&mut s, 4, "act", q("a.txt")).await;
        assert!(
            reply_text(&r).contains("\"a.txt\" selected (Selection; verified); effect"),
            "{r}"
        );
    });
}

#[test]
fn select_in_a_web_page_runs_the_entry_action_not_selection() {
    local(async {
        let mut s = session("select-web");
        fake_combo(&s, false, "Encoding", &["select"]);
        s.sem.selection.set(Some(true));
        *s.sem.toolkit.borrow_mut() = "gecko".into();
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "Encoding", "option": "UTF-16"}),
        )
        .await;
        assert!(
            reply_text(&r).contains(": \"UTF-16\" selected (select; verified)"),
            "{r}"
        );
        assert!(!s.keys.borrow().iter().any(|k| k.starts_with("select ")));
    });
}
