//! Reads kept between calls.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::server::reads::{INPUT_TAIL, READ_MAX_AGE};
use crate::server::tests::support::{
    call_tool, fake_reads, local, prefetches, reply_text, session,
};
use crate::takeover;

#[test]
fn a_read_is_reused_while_the_app_reports_no_change() {
    local(async {
        let mut s = session("reads-reuse");
        fake_reads(&s);
        let find = json!({"app": "fake", "query": "Save"});
        let first = reply_text(&call_tool(&mut s, 2, "find", find.clone()).await).to_string();
        assert_eq!(first, "[1] push button \"Save\"");
        let read = prefetches(&s);
        assert!(read > 0);
        // Nothing changed: same answer, nothing read.
        let r = call_tool(&mut s, 3, "find", find.clone()).await;
        assert_eq!(reply_text(&r), first);
        let r = call_tool(&mut s, 4, "get_text", find.clone()).await;
        assert!(
            reply_text(&r).starts_with("[1] push button \"Save\""),
            "{r}"
        );
        let tree = json!({"app": "fake"});
        let t1 = reply_text(&call_tool(&mut s, 5, "tree", tree.clone()).await).to_string();
        let tree_read = prefetches(&s);
        let t2 = reply_text(&call_tool(&mut s, 6, "tree", tree.clone()).await).to_string();
        assert_eq!(t1, t2);
        assert_eq!(prefetches(&s), tree_read, "the tree was read again");
        // The app reported a change: read afresh, and it shows.
        s.nodes.borrow_mut().get_mut(&31).unwrap().name = "Save as".into();
        s.reads.changes.set(1);
        let r = call_tool(&mut s, 7, "find", find.clone()).await;
        assert!(reply_text(&r).contains("push button \"Save as\""), "{r}");
        assert!(prefetches(&s) > tree_read);
        let t3 = reply_text(&call_tool(&mut s, 8, "tree", tree).await).to_string();
        assert!(t3.contains("Save as"), "{t3}");
    });
}

#[test]
fn input_and_user_activity_drop_kept_reads() {
    local(async {
        let mut s = session("reads-input");
        fake_reads(&s);
        let find = json!({"app": "fake", "query": "Save"});
        call_tool(&mut s, 2, "find", find.clone()).await;
        let read = prefetches(&s);
        call_tool(&mut s, 3, "find", find.clone()).await;
        assert_eq!(prefetches(&s), read);
        // Any tool that may change what the app shows.
        let mut call = 4;
        for (tool, args) in [
            ("key", json!({"combo": "a"})),
            ("act", json!({"app": "fake", "query": "Open"})),
            ("activate_window", json!({"query": "notes"})),
            (
                "batch",
                json!({"steps": [{"tool": "key", "args": {"combo": "b"}}]}),
            ),
            // Activating its window first (notes is in front).
            ("screenshot", json!({"window": "todo"})),
        ] {
            let r = call_tool(&mut s, call, tool, args).await;
            assert_ne!(r["result"]["isError"], true, "{tool}: {r}");
            let before = prefetches(&s);
            call_tool(&mut s, call + 1, "find", find.clone()).await;
            assert!(prefetches(&s) > before, "kept read reused after {tool}");
            call += 2;
        }
        // Read-only tools keep it.
        let before = prefetches(&s);
        call_tool(&mut s, call, "get_text", find.clone()).await;
        call_tool(&mut s, call + 1, "find", find.clone()).await;
        assert_eq!(prefetches(&s), before);
        // The user only moved the pointer: nothing changed.
        s.takeover.user_motion(Instant::now());
        call_tool(&mut s, call + 2, "find", find.clone()).await;
        assert_eq!(prefetches(&s), before, "dropped on pointer motion");
        // The user used a key, a button or the wheel: scrolling shows
        // other elements without an event.
        s.takeover
            .user_input(Instant::now(), takeover::Device::Pointer);
        call_tool(&mut s, call + 3, "find", find.clone()).await;
        assert!(prefetches(&s) > before);
    });
}

#[test]
fn reads_are_not_kept_without_events_or_while_loading() {
    local(async {
        let mut s = session("reads-off");
        fake_reads(&s);
        s.reads.live.set(false);
        let find = json!({"app": "fake", "query": "Save"});
        call_tool(&mut s, 2, "find", find.clone()).await;
        let read = prefetches(&s);
        call_tool(&mut s, 3, "find", find.clone()).await;
        assert!(prefetches(&s) > read, "reused without change events");
        s.reads.live.set(true);
        s.reads.loading.set(true);
        call_tool(&mut s, 4, "find", find.clone()).await;
        let read = prefetches(&s);
        call_tool(&mut s, 5, "find", find.clone()).await;
        assert!(prefetches(&s) > read, "reused while loading");
        s.reads.loading.set(false);
        call_tool(&mut s, 6, "find", find.clone()).await;
        let read = prefetches(&s);
        call_tool(&mut s, 7, "find", find.clone()).await;
        assert_eq!(prefetches(&s), read);
    });
}

#[test]
fn a_read_right_after_input_is_reused_only_until_the_view_settles() {
    local(async {
        let mut s = session("reads-tail");
        fake_reads(&s);
        s.reads.heard.set(true);
        s.takeover.set_activity_source(true, "evdev".into());
        let find = json!({"app": "fake", "query": "Save"});
        // A smooth scroll the key started may still be moving.
        call_tool(&mut s, 2, "key", json!({"combo": "Page_Down"})).await;
        call_tool(&mut s, 3, "find", find.clone()).await;
        let read = prefetches(&s);
        call_tool(&mut s, 4, "find", find.clone()).await;
        assert_eq!(prefetches(&s), read, "reused at once");
        tokio::time::sleep(INPUT_TAIL).await;
        call_tool(&mut s, 5, "find", find.clone()).await;
        assert!(prefetches(&s) > read, "reused past the tail");
        // Read after the tail: kept as long as usual.
        let read = prefetches(&s);
        call_tool(&mut s, 6, "find", find).await;
        assert_eq!(prefetches(&s), read);
    });
}

#[test]
fn kept_reads_expire() {
    local(async {
        let mut s = session("reads-age");
        fake_reads(&s);
        let find = json!({"app": "fake", "query": "Save"});
        call_tool(&mut s, 2, "find", find.clone()).await;
        let read = prefetches(&s);
        tokio::time::sleep(READ_MAX_AGE + Duration::from_millis(50)).await;
        call_tool(&mut s, 3, "find", find).await;
        assert!(prefetches(&s) > read);
    });
}

#[test]
fn kept_reads_of_an_app_heard_sending_events_live_longer() {
    local(async {
        let mut s = session("reads-heard");
        fake_reads(&s);
        s.reads.heard.set(true);
        let find = json!({"app": "fake", "query": "Save"});
        // Unless the user's scrolling is watched: no longer.
        call_tool(&mut s, 2, "find", find.clone()).await;
        let read = prefetches(&s);
        tokio::time::sleep(READ_MAX_AGE + Duration::from_millis(50)).await;
        call_tool(&mut s, 3, "find", find.clone()).await;
        assert!(prefetches(&s) > read, "kept unwatched");
        s.takeover.set_activity_source(true, "evdev".into());
        call_tool(&mut s, 2, "find", find.clone()).await;
        let read = prefetches(&s);
        tokio::time::sleep(READ_MAX_AGE + Duration::from_millis(50)).await;
        call_tool(&mut s, 3, "find", find.clone()).await;
        assert_eq!(prefetches(&s), read, "dropped after READ_MAX_AGE");
        // Still never reused after input of ours, or a change.
        call_tool(&mut s, 4, "key", json!({"combo": "a"})).await;
        call_tool(&mut s, 5, "find", find.clone()).await;
        assert!(prefetches(&s) > read, "reused after input");
        let read = prefetches(&s);
        s.reads.changes.set(s.reads.changes.get() + 1);
        call_tool(&mut s, 6, "find", find).await;
        assert!(prefetches(&s) > read);
    });
}

#[test]
fn an_element_from_a_kept_read_is_checked_before_use() {
    local(async {
        let mut s = session("reads-check");
        fake_reads(&s);
        let open = json!({"app": "fake", "query": "Open"});
        call_tool(&mut s, 2, "get_text", open.clone()).await;
        // Fresh reads need no check.
        assert_eq!(s.reads.checks.get(), 0);
        let read = prefetches(&s);
        let r = call_tool(&mut s, 3, "act", open.clone()).await;
        // `act` dropped the kept read: read afresh, no check either.
        assert!(reply_text(&r).contains("Press -> ok"), "{r}");
        assert!(prefetches(&s) > read);
        assert_eq!(s.reads.checks.get(), 0);
        call_tool(&mut s, 4, "get_text", open.clone()).await;
        let read = prefetches(&s);
        let r = call_tool(&mut s, 5, "get_text", open.clone()).await;
        assert_eq!(prefetches(&s), read);
        assert_eq!(s.reads.checks.get(), 1);
        assert!(
            reply_text(&r).starts_with("[1] push button \"Open\""),
            "{r}"
        );
        // Gone without an event: the check fails, read afresh.
        s.reads.gone.set(true);
        let r = call_tool(&mut s, 6, "get_text", open).await;
        assert_eq!(s.reads.checks.get(), 2);
        assert!(prefetches(&s) > read);
        assert!(
            reply_text(&r).starts_with("[1] push button \"Open\""),
            "{r}"
        );
    });
}
