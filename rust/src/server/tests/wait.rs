//! wait_for, wait_idle and pause.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    Session, call_tool, fake_page, ids, local, ping, replies_within, reply_text, send, session,
};
use crate::server::tools::wait_for::looks_like_sleep;
use crate::server::waits::wait_ms;

#[test]
fn waits_above_the_limit_are_cut_and_reported() {
    assert_eq!(wait_ms(&json!({"ms": 250}), "ms", 0), (250, String::new()));
    assert_eq!(wait_ms(&json!({"ms": -5}), "ms", 0), (0, String::new()));
    let (ms, note) = wait_ms(&json!({"timeout_ms": 900_000}), "timeout_ms", 5000);
    assert_eq!(ms, 600_000);
    assert!(note.contains("900000") && note.contains("600000"), "{note}");
}

#[test]
fn pause_sleeps_and_does_not_block_other_calls() {
    local(async {
        let mut s = session("pause");
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "pause", "arguments": {"ms": 300}}}),
        )
        .await;
        send(&mut s, ping(3)).await;
        let replies = replies_within(&mut s, Duration::from_millis(600)).await;
        assert_eq!(ids(&replies), vec![json!(3), json!(2)], "{replies:?}");
        let text = replies[1]["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "paused 300 ms");
    });
}

#[test]
fn wait_for_state_needs_the_element_to_have_it() {
    local(async {
        let mut s = session("wait-state");
        let wait = |state: &str, gone: bool| {
            json!({"app": "fake", "query": "OK", "state": state, "gone": gone,
                   "timeout_ms": 60})
        };
        // The fake's button is enabled, not focused.
        let r = call_tool(&mut s, 2, "wait_for", wait("enabled", false)).await;
        assert!(reply_text(&r).starts_with("found after "), "{r}");
        let r = call_tool(&mut s, 3, "wait_for", wait("focused", false)).await;
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        assert!(
            reply_text(&r).contains("waiting for 'OK' in 'fake' to be focused"),
            "{r}"
        );
        let r = call_tool(&mut s, 4, "wait_for", wait("focused", true)).await;
        assert!(
            reply_text(&r).starts_with("no longer focused after "),
            "{r}"
        );
        s.focus.borrow_mut().states = vec!["focused", "checked"];
        let r = call_tool(&mut s, 5, "wait_for", wait("Checked", false)).await;
        assert!(reply_text(&r).contains("{focused,checked}"), "{r}");
        s.focus.borrow_mut().states = vec!["disabled"];
        let r = call_tool(&mut s, 6, "wait_for", wait("enabled", false)).await;
        assert!(reply_text(&r).contains("to be enabled"), "{r}");
        let r = call_tool(&mut s, 7, "wait_for", wait("enabled", true)).await;
        assert!(
            reply_text(&r).starts_with("no longer enabled after "),
            "{r}"
        );
        let r = call_tool(&mut s, 8, "wait_for", wait("pressed", false)).await;
        assert!(reply_text(&r).contains(": unknown state 'pressed'"), "{r}");
        // Without `state`, as before.
        let r = call_tool(
            &mut s,
            9,
            "wait_for",
            json!({"app": "fake", "query": "OK", "gone": true, "timeout_ms": 60}),
        )
        .await;
        assert!(
            reply_text(&r).contains("waiting for 'OK' in 'fake' to disappear"),
            "{r}"
        );
    });
}

#[test]
fn wait_for_window_watches_allowed_windows() {
    local(async {
        let mut s = session("wait-window");
        let r = call_tool(&mut s, 2, "wait_for", json!({"window": "TODO"})).await;
        let text = reply_text(&r);
        assert!(text.starts_with("window found after "), "{r}");
        assert!(text.contains("'todo.txt — Fake' [fake]"), "{r}");
        // Konsole's window is not an allowed app's.
        let r = call_tool(
            &mut s,
            3,
            "wait_for",
            json!({"window": "bash", "timeout_ms": 60}),
        )
        .await;
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("waiting for a window of an allowed app matching 'bash' to open"),
            "{r}"
        );
        let r = call_tool(
            &mut s,
            4,
            "wait_for",
            json!({"window": "bash", "gone": true}),
        )
        .await;
        assert!(reply_text(&r).starts_with("window gone after "), "{r}");
        let r = call_tool(
            &mut s,
            5,
            "wait_for",
            json!({"window": "notes", "app": "konsole"}),
        )
        .await;
        assert!(reply_text(&r).contains("is not in"), "{r}");
        let r = call_tool(
            &mut s,
            6,
            "wait_for",
            json!({"window": "notes", "query": "OK"}),
        )
        .await;
        assert!(reply_text(&r).contains("not both"), "{r}");
    });
}

#[test]
fn wait_idle_returns_once_the_app_stops_changing() {
    local(async {
        let mut s = session("wait-idle");
        let r = call_tool(
            &mut s,
            2,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 50, "timeout_ms": 2000}),
        )
        .await;
        assert!(reply_text(&r).starts_with("idle after "), "{r}");
        assert!(reply_text(&r).contains("no change for 50 ms"), "{r}");
        // Renamed on every look: never quiet.
        let focus = s.focus.clone();
        let busy = tokio::task::spawn_local(async move {
            for k in 0..=u32::MAX {
                focus.borrow_mut().name = format!("OK {k}");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        });
        let r = call_tool(
            &mut s,
            3,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 150, "timeout_ms": 400}),
        )
        .await;
        busy.abort();
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        assert!(reply_text(&r).contains("still changing after "), "{r}");
        let r = call_tool(&mut s, 4, "wait_idle", json!({"app": "konsole"})).await;
        assert!(reply_text(&r).contains("is not in"), "{r}");
    });
}

/// A fake browser window: tool bar 94 around page 90, which holds
/// heading 91, clock 92 and live log 93. Returns a task that sends a
/// change event every 20 ms and on each ticks the clock, renames the
/// tool bar, adds to the log and, with `restless_heading`, renames the
/// heading too.
fn noisy_page(s: &Session, restless_heading: bool) -> tokio::task::JoinHandle<()> {
    fake_page(s);
    s.focus.borrow_mut().children = vec![94, 90];
    {
        let mut n = s.nodes.borrow_mut();
        n.insert(94, fake_node("tool bar", "Navigation", &[]));
        n.insert(90, fake_node("document web", "News", &[91, 92, 93]));
        n.insert(91, fake_node("heading", "Top", &[]));
        n.insert(92, fake_node("label", "12:00:00", &[]));
        n.insert(93, fake_node("log", "Chat", &[]));
    }
    let (nodes, shown) = (s.nodes.clone(), s.shown.clone());
    tokio::task::spawn_local(async move {
        for k in 0..=u32::MAX {
            tokio::time::sleep(Duration::from_millis(20)).await;
            {
                let mut n = nodes.borrow_mut();
                n.get_mut(&92).unwrap().name = format!("12:00:{k:02}");
                n.get_mut(&94).unwrap().name = ["Stop", "Reload"][k as usize % 2].into();
                let id = 1000 + k;
                n.insert(id, fake_node("paragraph", &format!("line {k}"), &[]));
                n.get_mut(&93).unwrap().children.push(id);
                if restless_heading {
                    n.get_mut(&91).unwrap().name =
                        format!("Top {}", char::from(b'a' + (k % 26) as u8));
                }
            }
            shown.seq.set(shown.seq.get() + 1);
        }
    })
}

#[test]
fn wait_idle_settles_on_a_page_that_never_stops_sending_events() {
    local(async {
        let mut s = session("wait-idle-steady");
        let noise = noisy_page(&s, false);
        let start = Instant::now();
        let r = call_tool(
            &mut s,
            2,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 100, "timeout_ms": 6000}),
        )
        .await;
        let took = start.elapsed();
        noise.abort();
        let text = reply_text(&r);
        assert!(text.starts_with("idle after "), "{r}");
        assert!(
            text.contains("(change events never stopped; the page's content")
                && text.contains("held still for 100 ms"),
            "{text}"
        );
        // Events counted for 2 s first, then a few content reads.
        assert!(took >= Duration::from_secs(2), "{took:?}");
        assert!(took < Duration::from_millis(3500), "{took:?}");
    });
}

#[test]
fn wait_idle_still_ends_when_events_stop_while_it_reads_the_content() {
    local(async {
        let mut s = session("wait-idle-late-quiet");
        let noise = noisy_page(&s, true);
        // A large page: each read takes 400 ms. Its events stop at
        // 2.3 s, after the content reads began.
        s.reads.read_ms.set(400);
        let stop = tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(2300)).await;
            noise.abort();
        });
        let start = Instant::now();
        let r = call_tool(
            &mut s,
            2,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 100, "timeout_ms": 6000}),
        )
        .await;
        let took = start.elapsed();
        stop.await.unwrap();
        let text = reply_text(&r);
        assert!(text.contains("(no change for 100 ms)"), "{r}");
        assert!(took < Duration::from_millis(2900), "{took:?}");
    });
}

#[test]
fn wait_idle_still_fails_while_the_page_itself_changes_or_loads() {
    local(async {
        let mut s = session("wait-idle-restless");
        let noise = noisy_page(&s, true);
        let r = call_tool(
            &mut s,
            2,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 100, "timeout_ms": 2600}),
        )
        .await;
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        assert!(
            reply_text(&r).contains("still changing after ")
                && reply_text(&r).contains("(its content never held still for 100 ms)"),
            "{r}"
        );
        noise.abort();
        // Only a clock ticks, but the page still loads: no content read.
        let noise = noisy_page(&s, false);
        s.reads.loading.set(true);
        let r = call_tool(
            &mut s,
            3,
            "wait_idle",
            json!({"app": "fake", "quiet_ms": 100, "timeout_ms": 2600}),
        )
        .await;
        noise.abort();
        assert_eq!(r["result"]["isError"], json!(true), "{r}");
        assert!(reply_text(&r).contains("(a page is still loading)"), "{r}");
    });
}

#[test]
fn a_wait_for_timeout_offers_the_closest_and_says_pause_for_sleeps() {
    local(async {
        let mut s = session("wait-hints");
        s.nodes
            .borrow_mut()
            .insert(30, fake_node("push button", "Yayımla", &[]));
        s.focus.borrow_mut().children = vec![30];
        let r = call_tool(
            &mut s,
            2,
            "wait_for",
            json!({"app": "fake", "query": "Yayınla", "timeout_ms": 0}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.starts_with(
                "Error executing tool wait_for: timed out after 0 ms waiting for 'Yayınla' \
                 in 'fake' to appear; window 'notes.txt — Fake'; closest:\n["
            ),
            "{r}"
        );
        assert!(text.contains("] push button \"Yayımla\""), "{r}");
        assert!(!text.contains("pause"), "{r}");
        // Written to time out: a sleep.
        let r = call_tool(
            &mut s,
            3,
            "wait_for",
            json!({"app": "fake", "query": "zz-never", "timeout_ms": 0}),
        )
        .await;
        assert!(
            reply_text(&r).contains(
                "to appear; window 'notes.txt — Fake'; nothing there comes close: wait_for \
                 is no sleep, to wait a fixed time use pause"
            ),
            "{r}"
        );
        // Something not there yet, nothing like it: no advice.
        let r = call_tool(
            &mut s,
            4,
            "wait_for",
            json!({"app": "fake", "query": "Download complete", "timeout_ms": 0}),
        )
        .await;
        assert!(
            reply_text(&r).contains("to appear; window 'notes.txt — Fake'\n"),
            "{r}"
        );
    });
}

#[test]
fn sleeps_are_told_from_queries() {
    assert!(looks_like_sleep("zz-never"));
    assert!(looks_like_sleep("nonexistent-never"));
    assert!(looks_like_sleep("Does not exist"));
    assert!(!looks_like_sleep("Yayın öncesi yapılacaklar"));
    assert!(!looks_like_sleep("Install"));
    assert!(!looks_like_sleep("Project Zomboid"));
}
