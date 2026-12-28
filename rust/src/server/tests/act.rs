//! act: verified actions, their fallbacks and stale ids.

use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    Session, actions_run, call_tool, fake_combo, fake_window, focus_id, is_error, local,
    reply_text, session, set_allow, with_actions, with_states,
};
use crate::{backend, takeover};

#[test]
fn an_unchanged_id_acts() {
    local(async {
        let mut s = session("fresh");
        let id = focus_id(&mut s, 2).await;
        let r = call_tool(&mut s, 3, "act", json!({"id": id})).await;
        assert_eq!(
            reply_text(&r),
            "Press -> ok; effect: no visible change",
            "{r}"
        );
        assert_eq!(actions_run(&s), 1);
    });
}

/// The id `tree(include_hidden)` gives the element named `name`.
async fn hidden_id(s: &mut Session, call: u64, name: &str) -> i64 {
    let r = call_tool(
        s,
        call,
        "tree",
        json!({"app": "fake", "include_hidden": true}),
    )
    .await;
    let text = reply_text(&r).to_string();
    let line = text
        .lines()
        .find(|l| l.contains(&format!("\"{name}\"")))
        .unwrap_or_else(|| panic!("{name} not in {text}"));
    // Siblings may share the line: the id just before the name.
    let name_at = line.find(&format!("\"{name}\"")).unwrap();
    let at = line[..name_at].rfind('[').unwrap() + 1;
    line[at..].split(']').next().unwrap().parse().unwrap()
}

#[test]
fn check_and_uncheck_are_idempotent_and_verified() {
    local(async {
        let mut s = session("check");
        fake_window(&s, &[10, 11, 12, 13]);
        {
            let mut n = s.nodes.borrow_mut();
            let qt = |name| with_actions(fake_node("check box", name, &[]), &["Toggle", "Press"]);
            n.insert(10, with_states(qt("Wrap lines"), &["checked"]));
            n.insert(11, qt("Stuck option"));
            n.insert(12, fake_node("push button", "Apply", &[]));
            n.insert(
                13,
                with_actions(fake_node("section", "Agree", &[]), &["check"]),
            );
        }
        let call = |a: Json| {
            let mut args = json!({"app": "fake"});
            args.as_object_mut()
                .unwrap()
                .extend(a.as_object().unwrap().clone());
            args
        };
        let r = call_tool(
            &mut s,
            2,
            "act",
            call(json!({"query": "Wrap lines", "action": "check"})),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "[1] check box \"Wrap lines\" {checked} actions=Toggle,Press: already checked; \
             nothing sent; effect: no visible change",
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
        let r = call_tool(
            &mut s,
            3,
            "act",
            call(json!({"query": "Wrap lines", "action": "uncheck"})),
        )
        .await;
        assert!(
            reply_text(&r).contains(
                "\"Wrap lines\" {checked} actions=Toggle,Press: Toggle -> unchecked (verified)"
            ),
            "{r}"
        );
        assert_eq!(actions_run(&s), 1);
        assert!(!s.nodes.borrow()[&10].states.contains(&"checked"));
        // toggle flips it back, verified.
        let r = call_tool(
            &mut s,
            4,
            "act",
            call(json!({"query": "Wrap lines", "action": "Toggle"})),
        )
        .await;
        assert!(
            reply_text(&r).contains("Toggle -> checked (verified)"),
            "{r}"
        );
        // The state read back contradicts: an error saying what was sent.
        let r = call_tool(
            &mut s,
            5,
            "act",
            call(json!({"query": "Stuck option", "action": "check"})),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("[2] check box \"Stuck option\" actions=Toggle,Press: sent Toggle, but it reads unchecked afterwards"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 3);
        // Not checkable: nothing sent, its actions named.
        let r = call_tool(
            &mut s,
            6,
            "act",
            call(json!({"query": "Apply", "action": "check"})),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains(
                "it is not checkable (push button); nothing sent: its actions are ['Press']"
            ),
            "{r}"
        );
        assert_eq!(actions_run(&s), 3);
        // Not checkable, but an action of that name: run as before.
        let r = call_tool(
            &mut s,
            7,
            "act",
            call(json!({"query": "Agree", "action": "check"})),
        )
        .await;
        assert!(reply_text(&r).contains("check -> ok"), "{r}");
        assert_eq!(actions_run(&s), 4);
        // `option` belongs to select only.
        let r = call_tool(
            &mut s,
            8,
            "act",
            call(json!({"query": "Apply", "action": "check", "option": "x"})),
        )
        .await;
        assert!(
            reply_text(&r).contains("option goes with action=select"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 4);
    });
}

#[test]
fn a_radio_button_is_not_unchecked() {
    local(async {
        let mut s = session("radio");
        fake_window(&s, &[10]);
        s.nodes.borrow_mut().insert(
            10,
            with_states(fake_node("radio button", "Tabs", &[]), &["checked"]),
        );
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "Tabs", "action": "uncheck"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("checking another one of its group; nothing sent"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
    });
}

#[test]
fn expand_and_collapse_are_verified_with_a_key_fallback() {
    local(async {
        let mut s = session("expand");
        fake_window(&s, &[10, 11]);
        {
            let mut n = s.nodes.borrow_mut();
            let mut gtk = with_actions(
                fake_node("tree item", "src", &[]),
                &["activate", "expand or contract"],
            );
            gtk.operable = true;
            n.insert(10, gtk);
            let mut combo = fake_node("combo box", "Mode", &[]);
            combo.operable = true;
            n.insert(11, combo);
        }
        let q =
            |query: &str, action: &str| json!({"app": "fake", "query": query, "action": action});
        let r = call_tool(&mut s, 2, "act", q("src", "expand")).await;
        assert!(
            reply_text(&r).contains(": expand or contract -> expanded (verified)"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 1 on 10");
        let r = call_tool(&mut s, 3, "act", q("src", "expand")).await;
        assert!(
            reply_text(&r).contains("already expanded; nothing sent"),
            "{r}"
        );
        let r = call_tool(&mut s, 4, "act", q("src", "collapse")).await;
        assert!(reply_text(&r).contains("collapsed (verified)"), "{r}");
        // toggle on an expandable element without a Toggle flips it.
        let r = call_tool(&mut s, 12, "act", q("src", "toggle")).await;
        assert!(
            reply_text(&r).contains(": expand or contract -> expanded (verified)"),
            "{r}"
        );
        let r = call_tool(&mut s, 13, "act", q("src", "collapse")).await;
        assert!(reply_text(&r).contains("collapsed (verified)"), "{r}");
        assert_eq!(actions_run(&s), 4);
        // Firefox: no menu is opened through accessibility.
        s.sem.no_menu_open.set(true);
        let r = call_tool(&mut s, 5, "act", q("Mode", "expand")).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("can hang or crash this app (Firefox); nothing sent"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 4);
        // A Qt tree item: only Toggle (which selects), so focus + key.
        let mut qt = with_actions(fake_node("tree item", "docs", &[]), &["Toggle"]);
        qt.operable = true;
        *s.focus.borrow_mut() = qt;
        let id = focus_id(&mut s, 6).await;
        let r = call_tool(&mut s, 7, "act", json!({"id": id, "action": "expand"})).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains(
                "cannot be focused without the pointer; nothing sent: click it, then key right"
            ),
            "{r}"
        );
        assert!(!s.keys.borrow().iter().any(|k| k.contains("right")));
        s.sem.focusable.set(true);
        let r = call_tool(&mut s, 8, "act", json!({"id": id, "action": "expand"})).await;
        assert!(
            reply_text(&r).starts_with("focus (grab_focus) + key right -> expanded (verified)"),
            "{r}"
        );
        let r = call_tool(&mut s, 9, "act", json!({"id": id, "action": "collapse"})).await;
        assert!(
            reply_text(&r).starts_with("focus (grab_focus) + key left -> collapsed (verified)"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 4, "Toggle never ran");
        // Its own Toggle (which selects the row) still runs as asked.
        let keys = s.keys.borrow().len();
        let r = call_tool(&mut s, 11, "act", json!({"id": id, "action": "Toggle"})).await;
        assert!(reply_text(&r).starts_with("Toggle -> ok"), "{r}");
        assert_eq!(actions_run(&s), 5);
        assert!(
            !s.keys.borrow()[keys..]
                .iter()
                .any(|k| k.starts_with("down")),
            "no key sent: {:?}",
            &s.keys.borrow()[keys..]
        );
        // Keys need the full tier.
        let allow = std::env::temp_dir().join(format!(
            "desktop-mcp-test-{}-expand.txt",
            std::process::id()
        ));
        std::fs::write(&allow, "fake:click\n").unwrap();
        // (The fake's Toggle expanded it.)
        let r = call_tool(&mut s, 10, "act", json!({"id": id, "action": "collapse"})).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("needs the full tier ('fake' has click); nothing sent"),
            "{r}"
        );
    });
}

#[test]
fn scroll_to_uses_scroll_to_then_the_wheel() {
    local(async {
        let mut s = session("scroll-to");
        fake_window(&s, &[40]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("list", "Files", &[41, 42, 43]));
            n.insert(41, fake_node("list item", "near.txt", &[]));
            let mut far = fake_node("list item", "far.txt", &[]);
            far.showing = false;
            n.insert(42, far);
            let mut hidden = fake_node("list item", "inner.txt (hidden)", &[]);
            hidden.showing = false;
            n.insert(43, hidden);
        }
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "near.txt", "action": "scroll_to"}),
        )
        .await;
        assert!(
            reply_text(&r).contains(": already in view; nothing sent"),
            "{r}"
        );
        let id = hidden_id(&mut s, 3, "far.txt").await;
        // Neither ScrollTo nor a wheel that reaches it.
        let r = call_tool(&mut s, 4, "act", json!({"id": id, "action": "scroll_to"})).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains(&format!(
                "{}; turned the wheel 50 down at 0,0 (the pointer moved), but it is still not in view",
                backend::NO_SCROLL_TO
            )),
            "{r}"
        );
        // A hidden element gets no wheel.
        let inner = hidden_id(&mut s, 7, "inner.txt (hidden)").await;
        let before = s.keys.borrow().len();
        let r = call_tool(
            &mut s,
            8,
            "act",
            json!({"id": inner, "action": "scroll_to"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains("not scrolled out of view; no wheel turned"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().len(), before);
        // The wheel shows it on its second turn.
        s.sem.wheel.set(Some((42, 2)));
        let r = call_tool(&mut s, 5, "act", json!({"id": id, "action": "scroll to"})).await;
        assert!(
            reply_text(&r)
                .starts_with("in view (wheel 10 down at 0,0, the pointer moved; verified)"),
            "{r}"
        );
        // ScrollTo, no pointer.
        s.nodes.borrow_mut().get_mut(&42).unwrap().showing = false;
        s.sem.scroll_to.set(Some(true));
        let before = s.keys.borrow().len();
        let r = call_tool(&mut s, 6, "act", json!({"id": id, "action": "scroll_to"})).await;
        assert!(
            reply_text(&r).starts_with("in view (ScrollTo; verified)"),
            "{r}"
        );
        assert_eq!(s.keys.borrow()[before..], ["scroll_to 42".to_string()]);
    });
}

#[test]
fn a_checkable_row_is_checked_by_space_not_its_toggle() {
    local(async {
        let mut s = session("check-row");
        let mut qt = with_actions(fake_node("tree item", "Plugin", &[]), &["Toggle"]);
        qt.states = vec!["checkable"];
        *s.focus.borrow_mut() = qt;
        *s.sem.toolkit.borrow_mut() = "qt".into();
        let id = focus_id(&mut s, 2).await;
        let r = call_tool(&mut s, 3, "act", json!({"id": id, "action": "check"})).await;
        assert!(is_error(&r), "{r}");
        assert!(
            reply_text(&r).contains(
                "there is no action to check it, and it cannot be focused without the \
                 pointer; nothing sent: click it, then key space"
            ),
            "{r}"
        );
        s.sem.focusable.set(true);
        let r = call_tool(&mut s, 4, "act", json!({"id": id, "action": "check"})).await;
        assert!(
            reply_text(&r).starts_with("focus (grab_focus) + key space -> checked (verified)"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0, "Toggle (select the row) never ran");
        // GTK's toggle cell checks with its toggle; Windows spells the
        // check box role without a space.
        fake_window(&s, &[10, 11]);
        {
            let mut n = s.nodes.borrow_mut();
            let mut cell = with_actions(
                fake_node("table cell", "Enabled", &[]),
                &["activate", "toggle"],
            );
            cell.states = vec!["checkable"];
            n.insert(10, cell);
            n.insert(
                11,
                with_actions(fake_node("checkbox", "Wrap", &[]), &["toggle"]),
            );
        }
        *s.sem.toolkit.borrow_mut() = "gtk".into();
        let r = call_tool(
            &mut s,
            5,
            "act",
            json!({"app": "fake", "query": "Enabled", "action": "check"}),
        )
        .await;
        assert!(
            reply_text(&r).contains(": toggle -> checked (verified)"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 1 on 10");
        let r = call_tool(
            &mut s,
            6,
            "act",
            json!({"app": "fake", "query": "Wrap", "action": "check"}),
        )
        .await;
        assert!(
            reply_text(&r).contains(": toggle -> checked (verified)"),
            "{r}"
        );
    });
}

#[test]
fn the_key_fallback_is_covered_by_the_act_calls_confirmation() {
    local(async {
        let mut s = session("confirm-key-on");
        let mut qt = with_actions(fake_node("tree item", "docs", &[]), &["Toggle"]);
        qt.operable = true;
        *s.focus.borrow_mut() = qt;
        s.sem.focusable.set(true);
        let id = focus_id(&mut s, 2).await;
        set_allow("confirm-key-on", "fake\nconfirm: key:fake\n");
        let r = call_tool(&mut s, 3, "act", json!({"id": id, "action": "expand"})).await;
        assert!(is_error(&r), "{r}");
        assert!(reply_text(&r).contains("confirm: true"), "{r}");
        assert!(!s.keys.borrow().iter().any(|k| k.contains("right")));
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"id": id, "action": "expand", "confirm": true}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with("focus (grab_focus) + key right -> expanded (verified)"),
            "{r}"
        );
    });
}

#[test]
fn user_input_stops_the_key_and_wheel_fallbacks() {
    local(async {
        let mut s = session("takeover-semantic");
        fake_combo(&s, true, "UTF-8", &["Toggle"]);
        s.sem.focusable.set(true);
        let id = focus_id(&mut s, 2).await;
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            t.user_input(Instant::now(), takeover::Device::Keyboard);
        });
        let r = call_tool(&mut s, 3, "act", json!({"id": id, "option": "ISO-8859-1"})).await;
        assert!(is_error(&r), "{r}");
        assert!(reply_text(&r).contains("interrupted"), "{r}");
        let downs = s.keys.borrow().iter().filter(|k| *k == "down down").count();
        assert_eq!(downs, 1);
    });
    local(async {
        let mut s = session("takeover-wheel");
        fake_window(&s, &[40]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("list", "Files", &[42]));
            let mut far = fake_node("list item", "far.txt", &[]);
            far.showing = false;
            n.insert(42, far);
        }
        let id = hidden_id(&mut s, 2, "far.txt").await;
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            t.user_input(Instant::now(), takeover::Device::Pointer);
        });
        let r = call_tool(&mut s, 3, "act", json!({"id": id, "action": "scroll_to"})).await;
        assert!(is_error(&r), "{r}");
        assert!(reply_text(&r).contains("interrupted"), "{r}");
        let turns = s
            .keys
            .borrow()
            .iter()
            .filter(|k| k.starts_with("scroll "))
            .count();
        assert_eq!(turns, 1);
    });
}

#[test]
fn verified_actions_run_in_a_batch() {
    local(async {
        let mut s = session("verified-batch");
        fake_window(&s, &[10]);
        s.nodes.borrow_mut().insert(
            10,
            with_actions(fake_node("check box", "Wrap", &[]), &["Toggle"]),
        );
        let r = call_tool(
            &mut s,
            2,
            "batch",
            json!({"steps": [
                {"tool": "act", "args": {"app": "fake", "query": "Wrap", "action": "check"}},
                {"tool": "act", "args": {"id": "$1", "action": "check"}},
            ]}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.contains("Toggle -> checked (verified)"), "{text}");
        assert!(text.contains("already checked; nothing sent"), "{text}");
        assert_eq!(actions_run(&s), 1);
    });
}

#[test]
fn act_never_opens_a_context_menu_by_default() {
    local(async {
        let mut s = session("ctx-menu");
        let id = focus_id(&mut s, 2).await;
        s.focus.borrow_mut().actions = vec!["showContextMenu".into()];
        let r = call_tool(&mut s, 3, "act", json!({"id": id})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains("no default action (only showContextMenu)"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
        // Asked for by name, it runs.
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"id": id, "action": "showContextMenu"}),
        )
        .await;
        assert!(reply_text(&r).starts_with("showContextMenu -> ok"), "{r}");
        // Another action is the default, wherever it is listed.
        s.focus.borrow_mut().actions = vec!["showContextMenu".into(), "doDefault".into()];
        let r = call_tool(&mut s, 5, "act", json!({"id": id})).await;
        assert!(reply_text(&r).starts_with("doDefault -> ok"), "{r}");
        assert!(s.keys.borrow().last().unwrap().starts_with("action 1 on "));
    });
}
