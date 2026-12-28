//! Allowlist tiers, password fields and confirmation.

use std::time::Duration;

use serde_json::{Value as Json, json};

use crate::backend::Info;
use crate::policy;
use crate::policy::Tier;
use crate::server::tests::support::{
    actions_run, call_tool, ids, local, next, ping, replies_within, reply_text, send, session,
    set_allow,
};

/// One call of each tool class against the fake app, by tool name.
fn tier_calls() -> Vec<(&'static str, Json)> {
    vec![
        ("tree", json!({"app": "fake"})),
        ("find", json!({"app": "fake", "query": "OK"})),
        ("get_text", json!({"app": "fake", "query": "OK"})),
        ("screenshot", json!({"inline": false})),
        ("clipboard_get", json!({})),
        ("act", json!({"app": "fake", "query": "OK"})),
        ("click", json!({"app": "fake", "query": "OK"})),
        ("focus", json!({"app": "fake", "query": "OK"})),
        ("scroll", json!({"app": "fake", "query": "OK"})),
        ("mouse", json!({"x": 1, "y": 2})),
        (
            "drag",
            json!({"from_x": 0, "from_y": 0, "to_x": 5, "to_y": 5}),
        ),
        ("key", json!({"combo": "a"})),
        ("type_text", json!({"text": "hi"})),
        (
            "set_text",
            json!({"app": "fake", "query": "OK", "text": "x"}),
        ),
        ("clipboard_set", json!({"text": "x"})),
    ]
}

#[test]
fn tiers_limit_each_tool_class() {
    let view = ["tree", "find", "get_text", "screenshot", "clipboard_get"];
    let click = ["act", "click", "focus", "scroll", "mouse", "drag"];
    for (tier, ok) in [
        ("view", view.to_vec()),
        ("click", [&view[..], &click[..]].concat()),
        ("full", Vec::new()),
    ] {
        local(async move {
            let name = format!("tier-{tier}");
            let mut s = session(&name);
            set_allow(&name, &format!("fake:{tier}\n"));
            for (i, (tool, args)) in tier_calls().into_iter().enumerate() {
                let r = call_tool(&mut s, 10 + i as u64, tool, args).await;
                let text = reply_text(&r);
                let refused = text.contains("needs the");
                if tier == "full" || ok.contains(&tool) {
                    assert!(!refused, "{tier}: {tool} refused: {text}");
                } else {
                    assert!(refused, "{tier}: {tool} not refused: {text}");
                    assert!(
                        text.contains(&format!("'fake' is allowed with the {tier} tier")),
                        "{text}"
                    );
                }
            }
        });
    }
}

#[test]
fn a_view_tier_app_gets_no_input_and_nothing_is_sent() {
    local(async {
        let mut s = session("tier-input");
        set_allow("tier-input", "fake:view\nkonsole\n");
        let r = call_tool(&mut s, 2, "type_text", json!({"text": "rm -rf ~"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains("type_text needs the full tier"),
            "{r}"
        );
        let r = call_tool(&mut s, 3, "key", json!({"combo": "enter"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // A batch step is checked like a call of its own.
        let r = call_tool(
            &mut s,
            4,
            "batch",
            json!({"steps": [{"tool": "find", "args": {"app": "fake", "query": "OK"}},
                              {"tool": "act", "args": {"id": "$1"}}]}),
        )
        .await;
        assert!(reply_text(&r).contains("act needs the click tier"), "{r}");
        assert_eq!(actions_run(&s), 0);
        // apps says which tier an app has.
        assert!(policy::Policy::parse("fake:view").tier("fake") == Some(Tier::View));
    });
}

#[test]
fn password_fields_are_not_read_or_filled() {
    local(async {
        let mut s = session("password");
        *s.focus.borrow_mut() = Info {
            role: "password text".into(),
            name: "Password".into(),
            showing: true,
            states: vec!["focused", "editable"],
            text: Some("hunter2".into()),
            ..Info::default()
        };
        let r = call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "pass"})).await;
        assert!(!reply_text(&r).contains("hunter2"), "{r}");
        let r = call_tool(
            &mut s,
            3,
            "get_text",
            json!({"app": "fake", "query": "Password"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("never read"), "{r}");
        let r = call_tool(
            &mut s,
            4,
            "set_text",
            json!({"app": "fake", "query": "Password", "text": "x"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("set_text refused"), "{r}");
        let r = call_tool(&mut s, 5, "type_text", json!({"text": "x"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("type_text refused"), "{r}");
        // The user's opt-in for this app.
        set_allow("password", "fake\npasswords: fake\n");
        let r = call_tool(
            &mut s,
            6,
            "set_text",
            json!({"app": "fake", "query": "Password", "text": "x"}),
        )
        .await;
        assert!(reply_text(&r).contains("cannot be read back"), "{r}");
        let r = call_tool(&mut s, 7, "type_text", json!({"text": "x"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        // Still never read.
        let r = call_tool(
            &mut s,
            8,
            "get_text",
            json!({"app": "fake", "query": "Password"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
    });
}

#[test]
fn confirm_needs_confirm_true_without_elicitation() {
    local(async {
        let mut s = session("confirm-arg");
        set_allow("confirm-arg", "fake\nconfirm: key:fake, tree\n");
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("confirm: true"), "{r}");
        assert!(s.keys.borrow().is_empty());
        let r = call_tool(&mut s, 3, "key", json!({"combo": "a", "confirm": true})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(*s.keys.borrow(), ["down a", "up a"]);
        // Other tools and apps are not asked about.
        let r = call_tool(&mut s, 4, "find", json!({"app": "fake", "query": "OK"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        // A tool that reaches no app through permit.
        let r = call_tool(&mut s, 5, "tree", json!({"app": "fake"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
    });
}

#[test]
fn confirm_asks_the_user_through_elicitation() {
    local(async {
        let mut s = session("elicit");
        set_allow("elicit", "fake\nconfirm: key:fake\n");
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"elicitation": {}},
                "clientInfo": {"name": "test", "version": "0"}}}),
        )
        .await;
        let init = replies_within(&mut s, Duration::from_millis(200)).await;
        assert_eq!(ids(&init), vec![json!(1)]);
        for (call, answer, pressed) in [
            (
                2,
                json!({"action": "accept", "content": {"confirm": true}}),
                true,
            ),
            (3, json!({"action": "decline"}), false),
            (
                4,
                json!({"action": "accept", "content": {"confirm": false}}),
                false,
            ),
            (5, json!({"action": "cancel"}), false),
        ] {
            s.keys.borrow_mut().clear();
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": call, "method": "tools/call",
                "params": {"name": "key", "arguments": {"combo": "enter", "confirm": true}}}),
            )
            .await;
            let ask = next(&mut s).await;
            assert_eq!(ask["method"], "elicitation/create", "{ask}");
            let message = ask["params"]["message"].as_str().unwrap();
            assert!(
                message.contains("key on fake {\"combo\":\"enter\"}"),
                "{message}"
            );
            assert!(s.keys.borrow().is_empty(), "sent before the answer");
            // Other messages are answered while the user decides.
            send(&mut s, ping(100 + call)).await;
            assert_eq!(next(&mut s).await["id"], 100 + call);
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": ask["id"], "result": answer}),
            )
            .await;
            let r = next(&mut s).await;
            assert_eq!(r["id"], call, "{r}");
            assert_eq!(r["result"]["isError"], !pressed, "{r}");
            assert_eq!(s.keys.borrow().is_empty(), !pressed, "{r}");
            if !pressed {
                assert!(reply_text(&r).contains("nothing was done"), "{r}");
            }
        }
        // An error response refuses too.
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call",
            "params": {"name": "key", "arguments": {"combo": "a"}}}),
        )
        .await;
        let ask = next(&mut s).await;
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": ask["id"],
                   "error": {"code": -32601, "message": "nope"}}),
        )
        .await;
        let r = next(&mut s).await;
        assert!(reply_text(&r).contains("asking failed"), "{r}");
        // A call waiting for the user is cancelled cleanly, and end of
        // input ends it too.
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 10, "method": "tools/call",
            "params": {"name": "key", "arguments": {"combo": "a"}}}),
        )
        .await;
        let _ask = next(&mut s).await;
        drop(std::mem::replace(&mut s.stdin, tokio::io::duplex(1).0));
        let replies = replies_within(&mut s, Duration::from_secs(2)).await;
        assert_eq!(ids(&replies), vec![json!(10)], "{replies:?}");
        assert!(reply_text(&replies[0]).contains("closed"), "{replies:?}");
        assert!(s.keys.borrow().is_empty());
    });
}
