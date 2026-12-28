//! batch: conditions, repeats, references and stopping.

use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::server::tests::fake::FAIL_X;
use crate::server::tests::support::{
    actions_run, call_tool, local, next, printed_ids, replies_within, reply_text, run_batch, send,
    session, set_allow,
};
use crate::takeover;

fn batch_steps(wait_optional: bool) -> Json {
    json!({"steps": [
        {"tool": "key", "args": {"combo": "a"}},
        {"tool": "wait_for", "args": {"app": "fake", "query": "never there", "timeout_ms": 60},
         "optional": wait_optional},
        {"tool": "key", "args": {"combo": "b"}},
    ]})
}

#[test]
fn an_optional_batch_step_fails_and_the_batch_goes_on() {
    local(async {
        let mut s = session("batch-optional");
        let r = call_tool(&mut s, 2, "batch", batch_steps(true)).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        assert_eq!(lines.len(), 4, "{r}");
        assert!(lines[0].starts_with("[1] key: "), "{r}");
        assert!(
            lines[1].starts_with("[2] wait_for failed (optional): "),
            "{r}"
        );
        assert!(lines[2].starts_with("[3] key: "), "{r}");
        // A step failed: what is on screen, once.
        assert!(lines[3].starts_with("now: "), "{r}");
        assert_eq!(*s.keys.borrow(), ["down a", "up a", "down b", "up b"]);
    });
}

#[test]
fn a_required_batch_step_failing_stops_the_batch() {
    local(async {
        let mut s = session("batch-required");
        let r = call_tool(&mut s, 2, "batch", batch_steps(false)).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        assert_eq!(lines.len(), 4, "{r}");
        assert!(lines[3].starts_with("now: "), "{r}");
        assert!(
            lines[0].starts_with("Error executing tool batch: [1] key: "),
            "{r}"
        );
        assert!(lines[1].starts_with("[2] wait_for failed: "), "{r}");
        assert_eq!(lines[2], "stopped; sent: [1]; not sent: [2..3]");
        assert_eq!(*s.keys.borrow(), ["down a", "up a"]);
    });
}

#[test]
fn batch_steps_do_not_repeat_an_unchanged_focus() {
    local(async {
        let mut s = session("batch-focus");
        s.focus.borrow_mut().states = vec!["focused", "editable"];
        let r = call_tool(
            &mut s,
            2,
            "batch",
            json!({"steps": [
                {"tool": "key", "args": {"combo": "a"}},
                {"tool": "pause", "args": {"ms": 0}},
                {"tool": "key", "args": {"combo": "b"}},
                {"tool": "type_text", "args": {"text": "x"}},
            ]}),
        )
        .await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        // Described once, without the state every focus has.
        assert_eq!(
            lines[0], "[1] key: sent a x1 to fake; focus: [1] push button \"OK\" {editable}",
            "{r}"
        );
        assert_eq!(
            lines[2],
            "[3] key: sent b x1 to fake; focus: [1] (unchanged)"
        );
        assert!(lines[3].contains("; focus: [1] (unchanged)"), "{r}");
        // Once focus moves, it is described again.
        s.focus.borrow_mut().name = "Cancel".into();
        let r = call_tool(
            &mut s,
            3,
            "batch",
            json!({"steps": [
                {"tool": "key", "args": {"combo": "a"}},
                {"tool": "key", "args": {"combo": "b"}},
            ]}),
        )
        .await;
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        assert!(
            lines[0].ends_with("push button \"Cancel\" {editable}"),
            "{r}"
        );
        assert!(lines[1].ends_with("(unchanged)"), "{r}");
        // A call of its own always describes it.
        let r = call_tool(&mut s, 4, "key", json!({"combo": "a"})).await;
        assert!(reply_text(&r).ends_with("\"Cancel\" {editable}"), "{r}");
    });
}

#[test]
fn batch_steps_refer_to_elements_earlier_steps_found() {
    local(async {
        let mut s = session("batch-refs");
        let r = call_tool(
            &mut s,
            2,
            "batch",
            json!({"steps": [
                {"tool": "find", "args": {"app": "fake", "query": "OK"}},
                {"tool": "act", "args": {"id": "$1"}},
                {"tool": "pause", "args": {"ms": 0}},
                {"tool": "act", "args": {"app": "fake", "query": "ok"}},
                {"tool": "get_text", "args": {"id": "$4"}},
            ]}),
        )
        .await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        assert_eq!(lines.len(), 5, "{r}");
        let found = printed_ids(lines[0].strip_prefix("[1] find: ").unwrap())[0];
        assert_eq!(
            lines[1], "[2] act: Press -> ok; effect: no visible change",
            "{r}"
        );
        // The query picked the same element, under the same id.
        assert_eq!(
            lines[3],
            format!(
                "[4] act: [{found}] push button \"OK\": Press -> ok; effect: no visible change"
            ),
            "{r}"
        );
        assert!(lines[4].starts_with("[5] get_text: "), "{r}");
        assert_eq!(*s.keys.borrow(), ["action 0 on 7", "action 0 on 7"], "{r}");
    });
}

#[test]
fn a_bad_batch_reference_fails_its_step() {
    local(async {
        let mut s = session("batch-badref");
        let r = call_tool(
            &mut s,
            2,
            "batch",
            json!({"steps": [
                {"tool": "pause", "args": {"ms": 0}},
                {"tool": "wait_for", "optional": true,
                 "args": {"app": "fake", "query": "never there", "timeout_ms": 0}},
                {"tool": "act", "args": {"id": "$1"}, "optional": true},
                {"tool": "act", "args": {"id": "$2"}, "optional": true},
                // Text arguments are never references.
                {"tool": "clipboard_set", "args": {"text": "$1"}},
                {"tool": "act", "args": {"id": "$2"}},
                {"tool": "key", "args": {"combo": "a"}},
            ]}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let lines: Vec<&str> = reply_text(&r).lines().collect();
        assert_eq!(
            lines[2],
            "[3] act failed (optional): `id` \"$1\": step 1 (pause) produced no element \
             (find, wait_for, and tools given an element do)"
        );
        assert_eq!(
            lines[3],
            "[4] act failed (optional): `id` \"$2\": step 2 (wait_for) failed"
        );
        assert!(lines[4].starts_with("[5] clipboard_set: "), "{r}");
        assert_eq!(
            lines[5],
            "[6] act failed: `id` \"$2\": step 2 (wait_for) failed"
        );
        assert_eq!(lines[6], "stopped; sent: [5]; not sent: [6..7]");
        assert_eq!(actions_run(&s), 0);
        assert!(s.keys.borrow().is_empty());
        // A reference that can never work fails the whole batch before
        // anything runs.
        for (bad, why) in [
            ("$3", "refer to an earlier step (1 to 1)"),
            ("$0", "refer to an earlier step (1 to 1)"),
            ("$x", "use \"$N\" for the element step N produced"),
        ] {
            let r = call_tool(
                &mut s,
                3,
                "batch",
                json!({"steps": [
                    {"tool": "key", "args": {"combo": "a"}},
                    {"tool": "act", "args": {"id": bad}},
                ]}),
            )
            .await;
            assert_eq!(r["result"]["isError"], true, "{r}");
            assert_eq!(
                reply_text(&r),
                format!(
                    "Error executing tool batch: not run (nothing sent): [2] act: `id` \"{bad}\": {why}"
                ),
            );
        }
        assert!(s.keys.borrow().is_empty());
    });
}

#[test]
fn a_batch_step_with_if_runs_only_when_its_condition_holds() {
    local(async {
        let mut s = session("batch-if");
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"tool": "find", "args": {"app": "fake", "query": "OK"}},
                {"tool": "act", "args": {"id": "$1"}, "if": {"step": 1, "found": true}},
                {"tool": "find", "args": {"app": "fake", "query": "zzz"}},
                {"tool": "key", "args": {"combo": "a"}, "if": {"step": 3, "found": true}},
                {"tool": "key", "args": {"combo": "b"}, "if": {"step": 3, "contains": "NO MATCHES"}},
                {"tool": "wait_for", "optional": true,
                 "args": {"app": "fake", "query": "Overwrite?", "timeout_ms": 0}},
                {"tool": "key", "args": {"combo": "c"}, "if": {"step": 6, "ok": true}},
                {"tool": "key", "args": {"combo": "d"}, "if": {"step": 6, "ok": false}},
                // A skipped step meets no condition, and "$N" to it fails.
                {"tool": "key", "args": {"combo": "e"}, "if": {"step": 7, "found": false}},
                {"tool": "act", "args": {"id": "$4"}, "optional": true},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert!(lines[1].starts_with("[2] act: Press -> ok"), "{lines:?}");
        assert_eq!(lines[3], "[4] skipped (if step 3 found)");
        assert!(lines[4].starts_with("[5] key: sent b"), "{lines:?}");
        assert!(
            lines[5].starts_with("[6] wait_for failed (optional): "),
            "{lines:?}"
        );
        assert_eq!(lines[6], "[7] skipped (if step 6 ok)");
        assert!(lines[7].starts_with("[8] key: sent d"), "{lines:?}");
        assert_eq!(lines[8], "[9] skipped (if step 7 not found)");
        assert_eq!(
            lines[9],
            "[10] act failed (optional): `id` \"$4\": step 4 (key) was skipped"
        );
        assert!(lines[10].starts_with("now: "), "{lines:?}");
        assert_eq!(lines.len(), 11, "{lines:?}");
        assert_eq!(
            *s.keys.borrow(),
            ["action 0 on 7", "down b", "up b", "down d", "up d"]
        );
    });
}

#[test]
fn on_fail_steps_run_only_when_their_step_failed() {
    local(async {
        let mut s = session("batch-on-fail");
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"tool": "act", "args": {"app": "fake", "query": "Save"},
                 "on_fail": [{"tool": "key", "args": {"combo": "ctrl+s"}}]},
                {"tool": "key", "args": {"combo": "a"},
                 "on_fail": [{"tool": "key", "args": {"combo": "x"}}]},
                {"tool": "key", "args": {"combo": "b"}, "if": {"step": 1, "ok": false}},
                {"tool": "mouse", "args": {"x": FAIL_X, "y": 0},
                 "on_fail": [
                    {"tool": "act", "args": {"app": "fake", "query": "zzz"}, "optional": true},
                    {"tool": "key", "args": {"combo": "c"}},
                 ]},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert!(lines[0].starts_with("[1] act failed: "), "{lines:?}");
        assert!(
            lines[1].starts_with("[1.on_fail] key: sent ctrl+s"),
            "{lines:?}"
        );
        assert!(lines[2].starts_with("[2] key: sent a"), "{lines:?}");
        assert!(lines[3].starts_with("[3] key: sent b"), "{lines:?}");
        assert_eq!(
            lines[4],
            "[4] mouse failed: pointer failed; maybe sent: look before retrying"
        );
        assert!(
            lines[5].starts_with("[4.on_fail.1] act failed (optional): "),
            "{lines:?}"
        );
        assert!(
            lines[6].starts_with("[4.on_fail.2] key: sent c"),
            "{lines:?}"
        );
        assert!(lines[7].starts_with("now: "), "{lines:?}");
        assert_eq!(
            *s.keys.borrow(),
            [
                "down ctrl+s",
                "up ctrl+s",
                "down a",
                "up a",
                "down b",
                "up b",
                "down c",
                "up c"
            ]
        );
        // An on_fail step failing stops the batch, and what is held is
        // released.
        s.keys.borrow_mut().clear();
        call_tool(&mut s, 3, "hold", json!({"key": "shift"})).await;
        let (err, lines) = run_batch(
            &mut s,
            4,
            json!([
                {"tool": "act", "args": {"app": "fake", "query": "Save"},
                 "on_fail": [{"tool": "act", "args": {"app": "fake", "query": "Save as"}}]},
                {"tool": "key", "args": {"combo": "a"}},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert!(
            lines[1].starts_with("[1.on_fail] act failed: "),
            "{lines:?}"
        );
        assert_eq!(lines[2], "stopped; nothing sent");
        assert!(lines[3].starts_with("now: "), "{lines:?}");
        assert!(lines[3].ends_with("; released shift"), "{lines:?}");
        assert_eq!(*s.keys.borrow(), ["keydown shift", "keyup shift"]);
        // Never after the user stopped input: the failure stands.
        s.keys.borrow_mut().clear();
        s.takeover.stop();
        let (err, lines) = run_batch(
            &mut s,
            5,
            json!([
                {"tool": "key", "args": {"combo": "a"}, "optional": true,
                 "on_fail": [{"tool": "find", "args": {"app": "fake", "query": "OK"}}]},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert!(
            lines[0].starts_with("[1] key failed (optional): stopped by the user"),
            "{lines:?}"
        );
        assert_eq!(lines[1], "[1.on_fail] not run (refused)");
        assert!(lines[2].starts_with("now: "), "{lines:?}");
    });
}

#[test]
fn a_repeat_scrolls_until_an_element_shows_and_a_later_step_uses_it() {
    local(async {
        let mut s = session("batch-repeat-scroll");
        s.reveal.set(Some(3));
        let scroll_find = json!({"steps": [
            {"tool": "scroll", "args": {"app": "fake", "query": "OK", "observe": "effect"}},
            {"tool": "find", "args": {"app": "fake", "query": "report.pdf"}},
        ], "until": {"found": true}, "max": 5});
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"repeat": scroll_find},
                {"tool": "act", "args": {"id": "$1"}},
                {"tool": "key", "args": {"combo": "a"}, "if": {"step": 1, "contains": "report"}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(lines[0], "[1] repeat: until met in run 3");
        assert!(
            lines[1].starts_with("[1.1] scroll: ") && lines[1].contains("effect: "),
            "{lines:?}"
        );
        let found = printed_ids(lines[2].strip_prefix("[1.2] find: ").unwrap())[0];
        assert_eq!(
            lines[2],
            format!("[1.2] find: [{found}] list item \"report.pdf\" actions=Press")
        );
        assert!(lines[3].starts_with("[2] act: Press -> ok"), "{lines:?}");
        assert!(lines[4].starts_with("[3] key: sent a"), "{lines:?}");
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert_eq!(
            *s.keys.borrow(),
            [
                "scroll 3",
                "scroll 3",
                "scroll 3",
                "action 0 on 60",
                "down a",
                "up a"
            ]
        );
        // Never there within `max` runs: the repeat fails.
        let mut s = session("batch-repeat-max");
        s.reveal.set(Some(10));
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"repeat": {"steps": [
                    {"tool": "scroll", "args": {"app": "fake", "query": "OK"}},
                    {"tool": "find", "args": {"app": "fake", "query": "report.pdf"}},
                ], "until": {"found": true}, "max": 2}},
                {"tool": "act", "args": {"id": "$1"}},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert_eq!(
            lines[0],
            "Error executing tool batch: [1] repeat failed: until not met in 2 runs"
        );
        assert!(lines[1].starts_with("[1.1] scroll: "), "{lines:?}");
        assert_eq!(lines[2], "[1.2] find: no matches");
        assert_eq!(lines[3], "stopped; maybe sent: [1]; not sent: [2]");
        assert!(lines[4].starts_with("now: "), "{lines:?}");
        assert_eq!(*s.keys.borrow(), ["scroll 3", "scroll 3"]);
        // Optional: the batch goes on, but "$1" names a failed step.
        let (err, lines) = run_batch(
            &mut s,
            3,
            json!([
                {"repeat": {"steps": [
                    {"tool": "find", "args": {"app": "fake", "query": "report.pdf"}},
                ], "until": {"found": true}, "max": 1}, "optional": true},
                {"tool": "act", "args": {"id": "$1"}, "optional": true},
                {"tool": "key", "args": {"combo": "a"}, "if": {"step": 1, "ok": false}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(
            lines[0],
            "[1] repeat failed (optional): until not met in 1 run"
        );
        assert_eq!(
            lines[2],
            "[2] act failed (optional): `id` \"$1\": step 1 (repeat) failed"
        );
        assert!(lines[3].starts_with("[3] key: sent a"), "{lines:?}");
    });
}

#[test]
fn a_repeat_presses_down_until_the_focus_is_right() {
    local(async {
        let mut s = session("batch-repeat-key");
        s.focus.borrow_mut().role = "list item".into();
        s.focus.borrow_mut().name = "Item 1".into();
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"repeat": {"steps": [{"tool": "key", "args": {"combo": "down"}}],
                            "until": {"contains": "item 4\""}}},
                {"tool": "key", "args": {"combo": "Return"}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(lines[0], "[1] repeat: until met in run 3");
        assert!(
            lines[1].starts_with("[1.1] key: sent down") && lines[1].contains("\"Item 4\""),
            "{lines:?}"
        );
        assert!(lines[2].starts_with("[2] key: sent Return"), "{lines:?}");
        assert_eq!(s.keys.borrow().len(), 8);
        // A failing inner step ends the repeat at once.
        let (err, lines) = run_batch(
            &mut s,
            3,
            json!([
                {"repeat": {"steps": [
                    {"tool": "key", "args": {"combo": "down"}},
                    {"tool": "mouse", "args": {"x": FAIL_X, "y": 0}},
                ], "until": {"ok": true}}},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert_eq!(
            lines[0],
            "Error executing tool batch: [1] repeat failed: step 1.2 failed in run 1"
        );
        assert_eq!(
            lines[2],
            "[1.2] mouse failed: pointer failed; maybe sent: look before retrying"
        );
        // An optional one does not.
        let (err, lines) = run_batch(
            &mut s,
            4,
            json!([
                {"repeat": {"steps": [
                    {"tool": "mouse", "args": {"x": FAIL_X, "y": 0}, "optional": true},
                    {"tool": "key", "args": {"combo": "down"}},
                ], "until": {"contains": "item 7"}}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(lines[0], "[1] repeat: until met in run 2");
        assert_eq!(
            lines[1],
            "[1.1] mouse failed (optional): pointer failed; maybe sent: look before retrying"
        );
    });
}

#[test]
fn a_repeat_reads_the_focus_once_the_input_took_effect() {
    local(async {
        let mut s = session("batch-repeat-lag");
        s.focus.borrow_mut().role = "list item".into();
        s.focus.borrow_mut().name = "Item 1".into();
        // The focus moves 30 ms after each key: read at once, the
        // reply would name the item before it, and until would hold
        // one press late, on Item 5.
        s.lag.set(30);
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"repeat": {"steps": [{"tool": "key", "args": {"combo": "down"}}],
                            "until": {"contains": "item 4\""}}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(lines[0], "[1] repeat: until met in run 3");
        assert!(lines[1].contains("\"Item 4\""), "{lines:?}");
        assert_eq!(s.focus.borrow().name, "Item 4");
        // A step a condition tests settles too; others do not wait.
        let (err, lines) = run_batch(
            &mut s,
            3,
            json!([
                {"tool": "key", "args": {"combo": "down"}},
                {"tool": "key", "args": {"combo": "down"}},
                {"tool": "key", "args": {"combo": "x"}, "if": {"step": 2, "contains": "item 6\""}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert!(lines[2].starts_with("[3] key: sent x"), "{lines:?}");
    });
}

#[test]
fn a_refused_step_runs_no_on_fail_and_ends_a_repeat() {
    local(async {
        let mut s = session("batch-refused");
        // The allowlist refuses: on_fail does not run, and says so.
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"tool": "find", "args": {"app": "secret", "query": "Save"},
                 "on_fail": [{"tool": "key", "args": {"combo": "ctrl+s"}}]},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert!(
            lines[0].contains("[1] find failed: app 'secret' is not in"),
            "{lines:?}"
        );
        assert_eq!(lines[1], "[1.on_fail] not run (refused)");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // A miss whose message echoes "confirmation" is no refusal:
        // on_fail runs, and an optional one does not end a repeat.
        let (err, lines) = run_batch(
            &mut s,
            3,
            json!([
                {"tool": "wait_for", "args": {"app": "fake", "query": "delete confirmation",
                                              "timeout_ms": 0},
                 "on_fail": [{"tool": "key", "args": {"combo": "a"}}]},
                {"repeat": {"steps": [
                    {"tool": "wait_for", "args": {"app": "fake", "query": "confirmation",
                                                  "timeout_ms": 0}, "optional": true},
                    {"tool": "key", "args": {"combo": "b"}},
                ], "until": {"contains": "never"}, "max": 2}, "optional": true},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert!(lines[1].starts_with("[1.on_fail] key: sent a"), "{lines:?}");
        assert_eq!(
            lines[2],
            "[2] repeat failed (optional): until not met in 2 runs"
        );
        assert_eq!(
            *s.keys.borrow(),
            ["down a", "up a", "down b", "up b", "down b", "up b"]
        );
        // Nor does it lose the screen context of a plain call.
        let r = call_tool(
            &mut s,
            4,
            "wait_for",
            json!({"app": "fake", "query": "delete confirmation", "timeout_ms": 0}),
        )
        .await;
        assert!(reply_text(&r).contains("\nnow: "), "{r}");
    });
}

#[test]
fn a_declined_confirmation_runs_no_on_fail_and_ends_a_repeat() {
    local(async {
        let mut s = session("batch-declined");
        set_allow("batch-declined", "fake\nconfirm: key:fake\n");
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
                "protocolVersion": "2025-06-18",
                "capabilities": {"elicitation": {}},
                "clientInfo": {"name": "test", "version": "0"}}}),
        )
        .await;
        replies_within(&mut s, Duration::from_millis(200)).await;
        let batches = [
            // A fallback must not do what the user just declined.
            json!([{"tool": "key", "args": {"combo": "ctrl+s"},
                    "on_fail": [{"tool": "mouse", "args": {"x": 5, "y": 5}}]}]),
            // Asked once, not on every run.
            json!([{"repeat": {"steps": [
                {"tool": "key", "args": {"combo": "down"}, "optional": true},
            ], "until": {"contains": "never"}, "max": 20}}]),
        ];
        for (call, steps) in (2..).zip(batches) {
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": call, "method": "tools/call",
                "params": {"name": "batch", "arguments": {"steps": steps}}}),
            )
            .await;
            let ask = next(&mut s).await;
            assert_eq!(ask["method"], "elicitation/create", "{ask}");
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": ask["id"], "result": {"action": "decline"}}),
            )
            .await;
            let r = next(&mut s).await;
            assert_eq!(r["id"], call, "asked again: {r}");
            assert_eq!(r["result"]["isError"], true, "{r}");
            let text = reply_text(&r);
            assert!(text.contains("the user declined key"), "{text}");
            match call {
                2 => assert!(text.contains("[1.on_fail] not run (refused)"), "{text}"),
                _ => assert!(text.contains("step 1.1 failed in run 1"), "{text}"),
            }
            assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        }
    });
}

#[test]
fn user_input_during_a_repeat_ends_it_without_on_fail() {
    local(async {
        let mut s = session("batch-repeat-takeover");
        let t = s.takeover.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(150)).await;
            t.user_input(Instant::now(), takeover::Device::Pointer);
        });
        // Only nested steps send input: the batch still holds the input
        // lock and counts as one run.
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"repeat": {"steps": [
                    {"tool": "key", "args": {"combo": "a"}, "optional": true},
                    {"tool": "pause", "args": {"ms": 60}},
                ], "until": {"contains": "never"}, "max": 20},
                 "on_fail": [{"tool": "key", "args": {"combo": "z"}}]},
            ]),
        )
        .await;
        assert!(err, "{lines:?}");
        assert!(
            lines[0].starts_with(
                "Error executing tool batch: [1] repeat failed: step 1.1 failed in run "
            ),
            "{lines:?}"
        );
        assert!(
            lines[1].starts_with("[1.1] key failed (optional): interrupted: "),
            "{lines:?}"
        );
        assert!(
            !s.keys.borrow().iter().any(|k| k.contains('z')),
            "{:?}",
            s.keys.borrow()
        );
    });
}

#[test]
fn stop_if_ends_the_batch_early_and_successfully() {
    local(async {
        let mut s = session("batch-stop");
        let (err, lines) = run_batch(
            &mut s,
            2,
            json!([
                {"tool": "find", "args": {"app": "fake", "query": "zzz"}},
                {"stop_if": {"step": 1, "found": true}},
                {"tool": "find", "args": {"app": "fake", "query": "OK"}},
                {"stop_if": {"step": 3, "found": true}},
                {"tool": "key", "args": {"combo": "a"}},
                {"tool": "key", "args": {"combo": "b"}},
            ]),
        )
        .await;
        assert!(!err, "{lines:?}");
        assert_eq!(lines[0], "[1] find: no matches");
        // A stop_if that does not hold says nothing.
        assert!(lines[1].starts_with("[3] find: ["), "{lines:?}");
        assert_eq!(lines[2], "[4] stop (step 3 found); 2 step(s) not run");
        assert!(lines[3].starts_with("now: "), "{lines:?}");
        assert_eq!(lines.len(), 4, "{lines:?}");
        assert!(s.keys.borrow().is_empty());
    });
}

#[test]
fn a_bad_batch_is_refused_before_anything_runs() {
    local(async {
        let mut s = session("batch-invalid");
        for (steps, why) in [
            (
                json!([{"tool": "key", "args": {"combo": "a"}},
                       {"tool": "key", "args": {"combo": "b"}, "if": {"step": 3, "ok": true}}]),
                "[2] if: `step` 3 is not an earlier step (1 to 1)",
            ),
            (
                json!([{"tool": "key", "args": {"combo": "a"}}, {"tool": "kye"}]),
                "[2] unknown tool 'kye'",
            ),
            (
                json!([{"tool": "key", "args": {"combo": "a"}},
                       {"repeat": {"steps": [{"repeat": {}}], "until": {"ok": true}}}]),
                "[2] repeat step 1: repeat cannot be nested; put it at the top level",
            ),
            (
                json!([{"tool": "key", "args": {"combo": "a"}},
                       {"tool": "key", "args": {"combo": "b"}, "if": {"step": 1, "ok": false}}]),
                "[2] if: {\"ok\": false} on step 1 never holds: the batch stops when it \
                 fails; mark it \"optional\": true or give it on_fail",
            ),
            (
                json!([{"tool": "key", "args": {"combo": "a"}},
                       {"repeat": {"steps": [{"tool": "key"}], "until": {"ok": true}, "max": 50}}]),
                "[2] repeat: `max` must be 1 to 20, not 50",
            ),
        ] {
            let (err, lines) = run_batch(&mut s, 2, steps).await;
            assert!(err);
            assert_eq!(
                lines,
                [format!(
                    "Error executing tool batch: not run (nothing sent): {why}"
                )]
            );
        }
        assert!(s.keys.borrow().is_empty());
    });
}

#[test]
fn concurrent_batches_do_not_interleave_their_input() {
    local(async {
        let mut s = session("batch-lock");
        for (id, a, b) in [(2, "a", "b"), (3, "c", "d")] {
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "batch", "arguments": {"steps": [
                    {"tool": "key", "args": {"combo": a}},
                    {"tool": "find", "args": {"app": "fake", "query": "OK"}},
                    {"tool": "key", "args": {"combo": b}},
                ]}}}),
            )
            .await;
        }
        let replies = replies_within(&mut s, Duration::from_millis(800)).await;
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(
            *s.keys.borrow(),
            [
                "down a", "up a", "down b", "up b", "down c", "up c", "down d", "up d"
            ]
        );
    });
}

#[test]
fn a_cancelled_batch_lets_go_of_the_input_lock() {
    local(async {
        let mut s = session("batch-cancel");
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "batch", "arguments": {"steps": [
                {"tool": "key", "args": {"combo": "a"}},
                {"tool": "pause", "args": {"ms": 5000}},
                {"tool": "key", "args": {"combo": "b"}},
            ]}}}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(150)).await;
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
            "params": {"requestId": 2}}),
        )
        .await;
        let r = call_tool(&mut s, 3, "key", json!({"combo": "c"})).await;
        assert_eq!(r["id"], 3, "{r}");
        assert_eq!(*s.keys.borrow(), ["down a", "up a", "down c", "up c"]);
    });
}
