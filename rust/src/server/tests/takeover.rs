//! The user taking over, and the stop shortcut.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::server::tests::support::{call_tool, keep_typing, local, reply_text, send, session};
use crate::server::tools::drag::DRAG_STEPS;
use crate::takeover;

#[test]
fn input_waits_out_a_pause_that_ends_soon() {
    local(async {
        let mut s = session("takeover-wait");
        // The user pressed Enter in their terminal 1.2 s ago.
        s.takeover.user_input(
            Instant::now() - Duration::from_millis(1200),
            takeover::Device::Keyboard,
        );
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let text = reply_text(&r);
        assert!(
            text.starts_with("waited ")
                && text.contains(" ms for the user's input to stop; sent a x1"),
            "{text}"
        );
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(250), "{took:?}");
        assert!(took < Duration::from_millis(1000), "{took:?}");
        assert_eq!(
            *s.keys.borrow(),
            [
                "indicate paused while you use the keyboard",
                "down a",
                "up a"
            ]
        );
        // Nothing recent: no wait, no note.
        let r = call_tool(&mut s, 3, "key", json!({"combo": "b"})).await;
        assert!(reply_text(&r).starts_with("sent b x1"), "{r}");
    });
}

#[test]
fn input_pauses_while_the_user_keeps_typing_and_reads_go_on() {
    local(async {
        let mut s = session("takeover-pause");
        keep_typing(&s.takeover, 4000);
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("paused: the user is using the keyboard")
                && text.contains("ms for them to stop); nothing sent"),
            "{text}"
        );
        // Given up once the pause could not end within the limit.
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(900), "{took:?}");
        assert!(took <= takeover::WAIT_LIMIT, "{took:?}");
        assert!(
            s.keys
                .borrow()
                .iter()
                .all(|k| k.starts_with("indicate paused")),
            "{:?}",
            s.keys.borrow()
        );
        // Reading and the clipboard are not held up.
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "find", json!({"app": "fake", "query": "OK"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let r = call_tool(&mut s, 4, "clipboard_set", json!({"text": "x"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(start.elapsed() < Duration::from_millis(300));
    });
}

#[test]
fn the_stop_shortcut_ends_a_wait_for_the_user() {
    local(async {
        let mut s = session("takeover-wait-stop");
        s.takeover
            .user_input(Instant::now(), takeover::Device::Pointer);
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(200)).await;
            t.stop();
        });
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "click", json!({"x": 1, "y": 2})).await;
        assert!(reply_text(&r).contains("stopped by the user"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(600));
        assert!(
            !s.keys.borrow().iter().any(|k| k.starts_with("click")),
            "{:?}",
            s.keys.borrow()
        );
    });
}

#[test]
fn a_cancelled_wait_for_the_user_sends_nothing() {
    local(async {
        let mut s = session("takeover-wait-cancel");
        s.takeover
            .user_input(Instant::now(), takeover::Device::Keyboard);
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "key", "arguments": {"combo": "a"}}}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(200)).await;
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": 2}}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(1600)).await;
        assert!(
            !s.keys.borrow().iter().any(|k| k == "down a"),
            "{:?}",
            s.keys.borrow()
        );
    });
}

#[test]
fn user_input_before_a_batch_sends_anything_only_pauses_it() {
    local(async {
        let mut s = session("takeover-batch-wait");
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            t.user_input(Instant::now(), takeover::Device::Keyboard);
        });
        // The user typed while the batch read: its first input waits,
        // and the run starts then, so later steps go on.
        let steps = json!({"steps": [
            {"tool": "find", "args": {"app": "fake", "query": "OK"}},
            {"tool": "pause", "args": {"ms": 100}},
            {"tool": "key", "args": {"combo": "a"}},
            {"tool": "key", "args": {"combo": "b"}},
        ]});
        let r = call_tool(&mut s, 2, "batch", steps).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("[3] key: waited ") && text.contains("[4] key: sent b"),
            "{text}"
        );
        let keys: Vec<String> = s
            .keys
            .borrow()
            .iter()
            .filter(|k| !k.starts_with("indicate"))
            .cloned()
            .collect();
        assert_eq!(keys, ["down a", "up a", "down b", "up b"]);
    });
}

#[test]
fn the_stop_shortcut_holds_until_activate_window() {
    local(async {
        let mut s = session("takeover-stop");
        s.takeover.stop();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert!(
            reply_text(&r).contains("stopped by the user (Meta+Alt+Esc)"),
            "{r}"
        );
        // A batch step cannot resume.
        let steps = json!({"steps": [
            {"tool": "activate_window", "args": {"query": "todo"}},
            {"tool": "key", "args": {"combo": "b"}},
        ]});
        let r = call_tool(&mut s, 3, "batch", steps).await;
        let text = reply_text(&r);
        assert!(
            text.contains("[1] activate_window failed: stopped by the user")
                && text.contains("\nstopped; nothing sent\n"),
            "{text}"
        );
        // Neither does `window` on an input tool.
        let r = call_tool(&mut s, 4, "key", json!({"combo": "c", "window": "todo"})).await;
        assert!(reply_text(&r).contains("stopped by the user"), "{r}");
        assert!(
            s.keys
                .borrow()
                .iter()
                .all(|k| k.starts_with("indicate stopped")),
            "{:?}",
            s.keys.borrow()
        );
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 5, "activate_window", json!({"query": "todo"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            reply_text(&r).starts_with("resumed after the user's stop; "),
            "{r}"
        );
        let r = call_tool(&mut s, 6, "key", json!({"combo": "d"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(
            *s.keys.borrow(),
            ["activate todo.txt — Fake", "down d", "up d"]
        );
    });
}

#[test]
fn user_input_during_a_batch_stops_its_remaining_input() {
    local(async {
        let mut s = session("takeover-batch");
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            t.user_input(Instant::now(), takeover::Device::Pointer);
        });
        let steps = json!({"steps": [
            {"tool": "key", "args": {"combo": "a"}},
            {"tool": "pause", "args": {"ms": 300}},
            {"tool": "key", "args": {"combo": "b"}},
            {"tool": "find", "args": {"app": "fake", "query": "OK"}},
        ]});
        let r = call_tool(&mut s, 2, "batch", steps).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains(
                "[3] key failed: interrupted: the user started using the mouse; input \
                 stopped there; nothing sent\n\
                 stopped; sent: [1]; not sent: [3..4]"
            ),
            "{text}"
        );
        assert_eq!(
            *s.keys.borrow(),
            ["down a", "up a", "indicate paused while you use the mouse"]
        );
    });
}

#[test]
fn the_stop_shortcut_ends_a_drag_and_releases_the_button() {
    local(async {
        let mut s = session("takeover-drag");
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            t.stop();
        });
        let r = call_tool(
            &mut s,
            2,
            "drag",
            json!({"from_x": 0, "from_y": 0, "to_x": 120, "to_y": 60}),
        )
        .await;
        assert!(reply_text(&r).contains("stopped by the user"), "{r}");
        let log = s.keys.borrow().clone();
        assert_eq!(log[..2], ["move 0,0", "press left"]);
        assert_eq!(log.last().unwrap(), "release left", "{log:?}");
        assert!(log.len() < 2 + DRAG_STEPS as usize + 1, "{log:?}");
    });
}
