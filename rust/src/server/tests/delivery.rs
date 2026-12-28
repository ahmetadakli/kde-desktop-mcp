//! Every reply says whether input was sent.

use serde_json::json;

use crate::delivery;
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    call_tool, fake_combo, fake_window, is_error, keep_typing, local, reply_text, run_batch,
    session, with_actions,
};

/// The one delivery marker of `text`: "nothing sent", "maybe sent" or
/// none (sent), failing when it has several.
fn marker(text: &str) -> &'static str {
    let none = text.matches(delivery::NOTHING_SENT).count();
    let maybe = text.matches(delivery::MAYBE_SENT).count();
    assert!(none + maybe <= 1, "{text}");
    match (none, maybe) {
        (1, _) => "no",
        (_, 1) => "maybe",
        _ => "yes",
    }
}

#[test]
fn every_input_reply_says_whether_input_was_sent() {
    local(async {
        let mut s = session("delivery");
        // Sent: no marker.
        let r = call_tool(&mut s, 2, "act", json!({"app": "fake", "query": "OK"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(marker(reply_text(&r)), "yes", "{r}");
        // Refused before sending: lookup miss, validation, a window
        // that does not match, the allowlist.
        for (n, tool, args) in [
            (3, "act", json!({"app": "fake", "query": "Nowhere"})),
            (4, "key", json!({})),
            (5, "hold", json!({"key": "a", "button": "left"})),
            (6, "activate_window", json!({"query": "zzz"})),
            (7, "click", json!({"app": "konsole", "query": "x"})),
            (8, "click", json!({"id": 999})),
        ] {
            let r = call_tool(&mut s, n, tool, args).await;
            assert_eq!(r["result"]["isError"], true, "{r}");
            assert_eq!(marker(reply_text(&r)), "no", "{tool}: {r}");
        }
        // A DoAction that got no reply may have acted: never "nothing".
        s.focus.borrow_mut().name = "Send timeout".into();
        let r = call_tool(&mut s, 9, "act", json!({"app": "fake", "query": "Send"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert_eq!(marker(reply_text(&r)), "maybe", "{r}");
        assert!(
            reply_text(&r)
                .contains("DoAction got no reply in 2 s; maybe sent: look before retrying"),
            "{r}"
        );
        // The user keeps typing: refused, nothing sent, said once.
        keep_typing(&s.takeover, 4000);
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 10, "key", json!({"combo": "a"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert_eq!(marker(reply_text(&r)), "no", "{r}");
    });
}

#[test]
fn a_stopped_batch_says_which_steps_sent_input() {
    local(async {
        let mut s = session("delivery-batch");
        s.focus.borrow_mut().name = "Send timeout".into();
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"tool": "key", "args": {"combo": "a"}},
                {"tool": "find", "args": {"app": "fake", "query": "Send"}},
                {"tool": "act", "args": {"app": "fake", "query": "Send"}},
                {"tool": "key", "args": {"combo": "b"}},
                {"tool": "key", "args": {"combo": "c"}},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert!(
            lines[2].ends_with("DoAction got no reply in 2 s; maybe sent: look before retrying"),
            "{lines:?}"
        );
        assert_eq!(
            lines[3],
            "stopped; sent: [1]; maybe sent: [3]; not sent: [4..5]"
        );
        // A step that sent nothing before any input: the batch says so.
        let (err, lines) = run_batch(
            &mut s,
            3,
            json!([
                {"tool": "act", "args": {"app": "fake", "query": "Nowhere"}},
                {"tool": "key", "args": {"combo": "b"}},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert!(lines[0].contains("; nothing sent"), "{lines:?}");
        assert_eq!(lines[1], "stopped; nothing sent");
    });
}

#[test]
fn a_call_that_wrote_never_says_nothing_sent() {
    local(async {
        // A menu button opened through its action (sent), then its
        // entry is disabled: nothing selected, but the menu is open.
        let mut s = session("delivery-opened");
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
            n.insert(20, fake_node("popup menu", "", &[21, 22]));
            n.insert(
                21,
                with_actions(fake_node("radio menu item", "By name", &[]), &["click"]),
            );
            let mut date = with_actions(fake_node("radio menu item", "By date", &[]), &["click"]);
            date.states = vec!["disabled"];
            n.insert(22, date);
        }
        let q = json!({"app": "fake", "query": "Sort", "option": "date"});
        let r = call_tool(&mut s, 2, "act", q).await;
        assert!(is_error(&r), "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains(
                "opened it (Show Menu); \"By date\" is disabled; nothing selected (it may \
                 still be open: key escape closes it); maybe sent: look before retrying"
            ),
            "{text}"
        );
        assert_eq!(marker(text), "maybe", "{text}");
        // Selection sent but not shown, then the key fallback refused
        // by the tier: the Selection may have acted.
        let mut s = session("delivery-fallback");
        fake_combo(&s, false, "UTF-8", &["Toggle"]);
        s.sem.selection.set(Some(false));
        let allow = std::env::temp_dir().join(format!(
            "desktop-mcp-test-{}-delivery-fallback.txt",
            std::process::id()
        ));
        std::fs::write(&allow, "fake:click\n").unwrap();
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "UTF-8", "role": "combo box", "option": "UTF-16"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("sent Selection, but it shows \"UTF-8\" afterwards; the key fallback:")
                && text.contains(
                    "needs the full tier ('fake' has click); nothing more sent; \
                     maybe sent: look before retrying"
                ),
            "{text}"
        );
        assert_eq!(marker(text), "maybe", "{text}");
        // No Selection interface: nothing went out, and the refusal
        // says so.
        s.sem.selection.set(None);
        let r = call_tool(
            &mut s,
            3,
            "act",
            json!({"app": "fake", "query": "UTF-8", "role": "combo box", "option": "UTF-16"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        assert_eq!(marker(reply_text(&r)), "no", "{r}");
    });
}

#[test]
fn input_interrupted_part_way_says_how_far_it_got() {
    local(async {
        let mut s = session("delivery-interrupted");
        s.sem.user_after_presses.set(Some(2));
        let r = call_tool(&mut s, 2, "key", json!({"combo": "down", "repeat": 5})).await;
        assert!(is_error(&r), "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains(
                "key: interrupted: the user started using the keyboard; input stopped there \
                 after 2 of 5 presses of down; maybe sent: look before retrying"
            ),
            "{text}"
        );
        assert!(!text.contains("Retry when they stop"), "{text}");
        assert_eq!(marker(text), "maybe", "{text}");
        let downs = s.keys.borrow().iter().filter(|k| *k == "down down").count();
        assert_eq!(downs, 2);
    });
}
