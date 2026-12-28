//! The message loop, cancelling, and the schemas.

use std::time::Duration;

use serde_json::{Value as Json, json};

use crate::schemas;
use crate::server::call::observe_arg;
use crate::server::tests::support::{focus_id, ids, local, ping, replies_within, send, session};
use crate::server::tools::file_dialog::check_dialog_path;
use crate::server::tools::wait_for::WaitState;

fn waiting_call(id: u64, timeout_ms: u64) -> Json {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
        "name": "wait_for",
        "arguments": {"app": "fake", "query": "never there", "timeout_ms": timeout_ms}}})
}

#[test]
fn ping_is_answered_while_a_tool_call_waits() {
    local(async {
        let mut s = session("ping");
        send(&mut s, waiting_call(2, 3000)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        send(&mut s, ping(3)).await;
        let line = tokio::time::timeout(Duration::from_millis(500), s.stdout.next_line())
            .await
            .expect("no reply within 500 ms: ping queued behind the waiting tool call")
            .unwrap()
            .unwrap();
        let reply: Json = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], 3, "{reply}");
    });
}

#[test]
fn a_cancelled_tool_call_gets_no_response() {
    local(async {
        let mut s = session("cancel");
        send(&mut s, waiting_call(2, 800)).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                            "params": {"requestId": 2, "reason": "test"}}),
        )
        .await;
        send(&mut s, ping(3)).await;
        let got = ids(&replies_within(&mut s, Duration::from_millis(1500)).await);
        assert!(got.contains(&json!(3)), "ping was not answered: {got:?}");
        assert!(
            !got.contains(&json!(2)),
            "the cancelled call was answered: {got:?}"
        );
    });
}

#[test]
fn end_of_input_still_answers_running_calls() {
    local(async {
        let mut s = session("eof");
        send(&mut s, waiting_call(2, 200)).await;
        drop(std::mem::replace(&mut s.stdin, tokio::io::duplex(1).0));
        let replies = replies_within(&mut s, Duration::from_secs(3)).await;
        assert_eq!(ids(&replies), vec![json!(2)], "{replies:?}");
        assert_eq!(replies[0]["result"]["isError"], true, "{replies:?}");
    });
}

#[test]
fn concurrent_key_calls_do_not_interleave() {
    local(async {
        let mut s = session("keys");
        for (id, combo) in [(2, "a"), (3, "b")] {
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "key", "arguments": {"combo": combo}}}),
            )
            .await;
        }
        let replies = replies_within(&mut s, Duration::from_millis(500)).await;
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(*s.keys.borrow(), vec!["down a", "up a", "down b", "up b"]);
    });
}

#[test]
fn initialize_carries_short_instructions() {
    local(async {
        let mut s = session("init");
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"protocolVersion": "2025-06-18"}}),
        )
        .await;
        let line = s.stdout.next_line().await.unwrap().unwrap();
        let r: Json = serde_json::from_str(&line).unwrap();
        let text = r["result"]["instructions"].as_str().unwrap();
        // Claude Code shows at most 4096 characters of it.
        assert!(text.chars().count() < 3000, "{}", text.len());
        let names: Vec<Json> = schemas::tools()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        let common = text.rsplit("one search: ").next().unwrap();
        for name in common.trim_end_matches('.').split(", ") {
            assert!(names.contains(&json!(name)), "{name}");
        }
    });
}

#[test]
fn every_enum_value_in_the_schemas_is_taken() {
    // The schemas offer these values; the handlers must take each one.
    for s in schemas::WAIT_STATES {
        assert_eq!(WaitState::parse(s).unwrap().name(), s);
    }
    let file = std::env::temp_dir().join(format!("desktop-mcp-en-{}", std::process::id()));
    std::fs::write(&file, "x").unwrap();
    for a in schemas::DIALOG_ACTIONS {
        assert!(check_dialog_path(&file, a).is_ok(), "{a}");
    }
    std::fs::remove_file(&file).unwrap();
    for k in schemas::OBSERVE_KINDS {
        let a = json!({ "observe": k });
        assert!(observe_arg("click", &a).is_ok(), "{k}");
    }
}

#[test]
fn act_and_set_text_wait_for_running_input() {
    local(async {
        let mut s = session("actlock");
        let id = focus_id(&mut s, 2).await;
        s.keys.borrow_mut().clear();
        for (n, tool, args) in [
            (3, "key", json!({"combo": "a"})),
            (4, "act", json!({"id": id})),
            (5, "key", json!({"combo": "b"})),
            (6, "set_text", json!({"id": id, "text": "x"})),
        ] {
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": n, "method": "tools/call",
                "params": {"name": tool, "arguments": args}}),
            )
            .await;
        }
        // set_text's read-back keeps polling for SET_TEXT_VERIFY, then
        // its retype must not wait for the lock it already holds.
        let replies = replies_within(&mut s, Duration::from_secs(4)).await;
        assert_eq!(replies.len(), 4, "{replies:?}");
        assert_eq!(
            *s.keys.borrow(),
            vec!["down a", "up a", "action 0 on 7", "down b", "up b"]
        );
    });
}
