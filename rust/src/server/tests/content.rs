//! Waiting for a web page's content after an input.

use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::server::observe::{PAGE_SETTLE, waits_for_page};
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    Session, call_tool, fake_mail, fake_page, fake_reads, fake_window, id_before, local, page,
    reply_text, session, with_actions,
};

#[test]
fn a_press_on_a_web_page_waits_for_its_new_content() {
    local(async {
        let mut s = session("content-act");
        fake_page(&s);
        let save = json!({"app": "fake", "query": "Save"});
        call_tool(&mut s, 2, "find", save.clone()).await;
        // "Next page": the page changes after a network round trip.
        s.reads
            .next
            .replace(vec![(250, Some((30, "Saved".into()))), (300, None)]);
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "Open"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("Press -> ok; page changed (settled after ")
                && text.ends_with("; effect: changed"),
            "{text}"
        );
        let took = start.elapsed();
        assert!(took >= Duration::from_millis(450), "{took:?}");
        assert!(took < Duration::from_millis(1200), "{took:?}");
        // The next read sees the new content, not the kept old read.
        let r = call_tool(&mut s, 4, "find", json!({"app": "fake", "query": "Saved"})).await;
        assert!(reply_text(&r).contains("push button \"Saved\""), "{r}");
    });
}

#[test]
fn without_a_web_page_input_does_not_wait_for_content() {
    local(async {
        let mut s = session("content-native");
        fake_page(&s);
        *s.sem.toolkit.borrow_mut() = "qt".into();
        call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "Save"})).await;
        s.reads
            .next
            .replace(vec![(250, Some((30, "Saved".into())))]);
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "Open"})).await;
        let text = reply_text(&r);
        assert!(!text.contains("page"), "{text}");
        // Read before the app changed: what it showed then...
        let saved = json!({"app": "fake", "query": "Saved"});
        let r = call_tool(&mut s, 4, "find", saved.clone()).await;
        assert!(reply_text(&r).starts_with("no matches"), "{r}");
        // ...and the change event drops that read once it comes.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let r = call_tool(&mut s, 5, "find", saved).await;
        assert!(reply_text(&r).contains("push button \"Saved\""), "{r}");
    });
}

#[test]
fn without_events_the_effect_line_sees_a_display_change() {
    local(async {
        let mut s = session("content-effect");
        s.reads.content.set(true);
        fake_window(&s, &[41]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(41, fake_node("push button", "Plus", &[]));
        }
        // The window's text changes after the press; focus and title
        // stay. (The fake's prefetch reads only the roots it is given.)
        let focus = s.focus.clone();
        let later = tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            focus.borrow_mut().text = Some("12".into());
        });
        let r = call_tool(&mut s, 2, "act", json!({"app": "fake", "query": "Plus"})).await;
        later.await.unwrap();
        assert!(reply_text(&r).ends_with("; effect: changed"), "{r}");
        // Nothing changes: said so after the settle.
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "Plus"})).await;
        assert!(
            reply_text(&r).ends_with("; effect: no visible change"),
            "{r}"
        );
        assert!(start.elapsed() < Duration::from_millis(500));
    });
}

#[test]
fn a_pixel_click_names_the_element_under_it_and_waits_for_the_page() {
    local(async {
        let mut s = session("mouse-hit");
        fake_page(&s);
        s.sem.points.borrow_mut().push(((40, 50), 31, "fake"));
        s.reads
            .next
            .replace(vec![(250, Some((30, "Saved".into()))), (300, None)]);
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "mouse", json!({"x": 40, "y": 50})).await;
        let text = reply_text(&r);
        assert!(
            text.starts_with("pointer at (40,50) in fake on [")
                && text.contains("] push button \"Open\"; page changed (settled after "),
            "{text}"
        );
        assert!(start.elapsed() >= Duration::from_millis(450));
        // The id it printed is usable.
        let id = id_before(text, "Open");
        let r = call_tool(&mut s, 3, "get_text", json!({"id": id})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        // The next read sees the new content.
        let r = call_tool(&mut s, 4, "find", json!({"app": "fake", "query": "Saved"})).await;
        assert!(reply_text(&r).contains("push button \"Saved\""), "{r}");
    });
}

#[test]
fn a_pixel_input_names_nothing_it_is_unsure_of_and_waits_only_after_a_left_click() {
    local(async {
        let mut s = session("mouse-unsure");
        fake_page(&s);
        {
            let mut points = s.sem.points.borrow_mut();
            points.push(((40, 50), 31, "fake"));
            points.push(((60, 70), 30, "notallowed"));
        }
        // No element found there: no name, no wait.
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "mouse", json!({"x": 1, "y": 1})).await;
        assert_eq!(reply_text(&r), "pointer at (1,1) in fake", "{r}");
        assert!(start.elapsed() < Duration::from_millis(300));
        // An element of an app not on the allowlist is not named.
        let r = call_tool(&mut s, 3, "mouse", json!({"x": 60, "y": 70})).await;
        assert_eq!(reply_text(&r), "pointer at (60,70) in fake", "{r}");
        // A move names what it is over; a right click what it is on:
        // neither waits for the page.
        let start = Instant::now();
        let r = call_tool(&mut s, 4, "mouse", json!({"x": 40, "y": 50, "clicks": 0})).await;
        let text = reply_text(&r);
        assert!(text.contains(" over [") && !text.contains("page"), "{text}");
        let r = call_tool(
            &mut s,
            5,
            "mouse",
            json!({"x": 40, "y": 50, "button": "right"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains(" on [") && text.contains("\"Open\"") && !text.contains("page"),
            "{text}"
        );
        assert!(start.elapsed() < Duration::from_millis(300));
        // A click on text, or a double click: no wait either; one on
        // text inside a link waits for the link's page.
        s.nodes
            .borrow_mut()
            .insert(40, fake_node("paragraph", "Some text", &[]));
        s.nodes
            .borrow_mut()
            .insert(41, fake_node("link", "More", &[40]));
        s.sem.points.borrow_mut().push(((80, 90), 40, "fake"));
        let start = Instant::now();
        let r = call_tool(&mut s, 6, "mouse", json!({"x": 80, "y": 90})).await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        let r = call_tool(&mut s, 7, "mouse", json!({"x": 40, "y": 50, "clicks": 2})).await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(300));
        s.shown.parents.borrow_mut().insert(40, 41);
        let r = call_tool(&mut s, 8, "mouse", json!({"x": 80, "y": 90})).await;
        assert!(reply_text(&r).contains("; no page change seen in"), "{r}");
    });
}

#[test]
fn a_batch_step_after_a_pixel_click_takes_the_element_it_named() {
    local(async {
        let mut s = session("mouse-step");
        fake_reads(&s);
        s.sem.points.borrow_mut().push(((40, 50), 31, "fake"));
        let r = call_tool(
            &mut s,
            2,
            "batch",
            json!({"steps": [
                {"tool": "mouse", "args": {"x": 40, "y": 50}},
                {"tool": "get_text", "args": {"id": "$1"}}]}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("on [1] push button \"Open\"")
                && text.contains("[2] get_text: (empty: the element has no text)"),
            "{text}"
        );
    });
}

#[test]
fn content_waits_are_short_or_absent_when_nothing_changes() {
    local(async {
        let mut s = session("content-cost");
        fake_page(&s);
        // A plain key: no wait at all (the fake key takes 50 ms).
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(150));
        // Enter submits: waits for the page.
        s.reads.next.replace(vec![(100, None)]);
        let r = call_tool(&mut s, 3, "key", json!({"combo": "Return"})).await;
        assert!(
            reply_text(&r).contains("; page changed (settled after"),
            "{r}"
        );
        // Nothing changes: bounded by settle_ms.
        let start = Instant::now();
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"app": "fake", "query": "Open", "settle_ms": 200}),
        )
        .await;
        assert!(reply_text(&r).contains("; no page change seen in 2"), "{r}");
        // ...and says a real click may be what it needs.
        assert!(reply_text(&r).contains("only for a real click"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(500));
        // settle_ms 0: no content wait.
        let r = call_tool(
            &mut s,
            5,
            "act",
            json!({"app": "fake", "query": "Open", "settle_ms": 0}),
        )
        .await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        // A click into a text field is for typing: no wait.
        s.nodes
            .borrow_mut()
            .insert(30, fake_node("entry", "Search", &[]));
        let start = Instant::now();
        let r = call_tool(
            &mut s,
            6,
            "click",
            json!({"app": "fake", "query": "Search"}),
        )
        .await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(150));
        // A click on a button waits.
        s.reads.next.replace(vec![(100, None)]);
        let r = call_tool(&mut s, 7, "click", json!({"app": "fake", "query": "Open"})).await;
        assert!(
            reply_text(&r).contains("; page changed (settled after"),
            "{r}"
        );
    });
}

#[test]
fn a_content_wait_goes_on_while_the_page_loads() {
    local(async {
        let mut s = session("content-loading");
        fake_page(&s);
        s.reads.next.replace(vec![(50, None)]);
        s.reads.loading.set(true);
        let reads = s.reads.clone();
        tokio::task::spawn_local(async move {
            tokio::time::sleep(Duration::from_millis(600)).await;
            reads.loading.set(false);
        });
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "act", json!({"app": "fake", "query": "Open"})).await;
        assert!(
            reply_text(&r).contains("; page changed (settled after"),
            "{r}"
        );
        assert!(start.elapsed() >= Duration::from_millis(600));
        // Still loading at the limit: said so.
        s.reads.next.replace(vec![(50, None)]);
        s.reads.loading.set(true);
        let r = call_tool(
            &mut s,
            3,
            "act",
            json!({"app": "fake", "query": "Open", "settle_ms": 400}),
        )
        .await;
        assert!(
            reply_text(&r).contains("; page changed, still loading after 4"),
            "{r}"
        );
    });
}

#[test]
fn only_inputs_that_may_load_a_page_wait_page_settle() {
    let key = |c: &str| json!({ "combo": c });
    for c in [
        "enter",
        "Return",
        "space",
        "alt+left",
        "F5",
        "ctrl+r",
        "shift+ctrl+r",
    ] {
        assert!(waits_for_page("key", &key(c), false), "{c}");
    }
    for c in ["ctrl+l", "Escape", "tab", "ctrl+a", "a", "ctrl+t", "End"] {
        assert!(!waits_for_page("key", &key(c), false), "{c}");
    }
    let text = |t: &str| json!({ "text": t });
    assert!(waits_for_page("type_text", &text("query\n"), false));
    assert!(!waits_for_page("type_text", &text("query"), false));
    assert!(!waits_for_page("set_text", &text("x"), false));
    assert!(!waits_for_page("focus", &json!({}), false));
    // A press or a click may load a page; a verified action read its
    // state back already.
    for tool in ["act", "click", "mouse", "menu", "scroll"] {
        assert!(waits_for_page(tool, &json!({}), false), "{tool}");
        assert!(!waits_for_page(tool, &json!({}), true), "{tool}");
    }
}

/// `fake_mail` with a check box and a text field on its page, which
/// sends change events but none for the inputs below.
fn fake_mail_quiet(s: &Session) {
    fake_mail(s);
    s.reads.events.set(true);
    *s.reads.page.borrow_mut() = Some(page("Inbox (3)", "https://mail/#inbox", false));
    let mut n = s.nodes.borrow_mut();
    n.insert(
        45,
        with_actions(
            fake_node("check box", "Remember me", &[]),
            &["Toggle", "click"],
        ),
    );
    n.get_mut(&40).unwrap().children.push(45);
}

#[test]
fn a_verified_action_on_a_page_waits_no_page_settle() {
    local(async {
        let mut s = session("verified-page-settle");
        fake_mail_quiet(&s);
        let act = |action: &str| json!({"app": "fake", "query": "Remember me", "action": action});
        // A plain action on the page: the effect line waits for the
        // page to start reacting on top of its settle.
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "act", act("click")).await;
        assert!(reply_text(&r).contains("click -> ok; effect:"), "{r}");
        assert!(start.elapsed() >= PAGE_SETTLE, "{:?}", start.elapsed());
        // A verified one read its state back: the settle only.
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "act", act("toggle")).await;
        assert!(reply_text(&r).contains("(verified); effect:"), "{r}");
        assert!(start.elapsed() < PAGE_SETTLE, "{:?}", start.elapsed());
    });
}

#[test]
fn a_key_that_loads_nothing_waits_no_page_settle() {
    local(async {
        let mut s = session("key-page-settle");
        fake_mail_quiet(&s);
        s.focus.borrow_mut().states = vec!["focused", "editable"];
        let key = |combo: &str| json!({"combo": combo, "observe": "effect"});
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "key", key("ctrl+l")).await;
        assert!(reply_text(&r).contains("effect: "), "{r}");
        assert!(start.elapsed() < PAGE_SETTLE, "{:?}", start.elapsed());
        // Space presses the focused button: it may load a page.
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "key", key("space")).await;
        assert!(reply_text(&r).contains("effect: "), "{r}");
        assert!(start.elapsed() >= PAGE_SETTLE, "{:?}", start.elapsed());
    });
}

#[test]
fn toggles_and_typing_get_no_content_wait() {
    local(async {
        let mut s = session("content-toggles");
        fake_page(&s);
        {
            let mut nodes = s.nodes.borrow_mut();
            nodes.insert(30, fake_node("check box", "Remember me", &[]));
            let mut body = fake_node("section", "Message body", &[]);
            body.states = vec!["editable", "multi line"];
            nodes.insert(31, body);
        }
        // A check box only toggles: its state change is no change event.
        for (i, tool) in [(2, "act"), (3, "click")] {
            let start = Instant::now();
            let r = call_tool(
                &mut s,
                i,
                tool,
                json!({"app": "fake", "query": "Remember me"}),
            )
            .await;
            assert!(!reply_text(&r).contains("page"), "{r}");
            assert!(start.elapsed() < Duration::from_millis(300), "{tool}");
        }
        // A click into an editable section (a rich text editor) is for
        // typing.
        let start = Instant::now();
        let r = call_tool(
            &mut s,
            4,
            "click",
            json!({"app": "fake", "query": "Message body"}),
        )
        .await;
        assert!(!reply_text(&r).contains("page"), "{r}");
        assert!(start.elapsed() < Duration::from_millis(300));
        // Enter in a terminal or a multi-line field types a line...
        for (i, role, states) in [
            (5, "terminal", vec!["focused", "editable"]),
            (6, "entry", vec!["focused", "editable", "multi line"]),
        ] {
            {
                let mut f = s.focus.borrow_mut();
                f.role = role.into();
                f.states = states;
            }
            s.reads.next.replace(vec![(100, None)]);
            let start = Instant::now();
            let r = call_tool(&mut s, i, "key", json!({"combo": "Return"})).await;
            assert!(!reply_text(&r).contains("page"), "{role}: {r}");
            assert!(start.elapsed() < Duration::from_millis(250), "{role}");
            tokio::time::sleep(Duration::from_millis(150)).await;
        }
        // ...in a single-line one (a search field) it submits.
        s.focus.borrow_mut().states = vec!["focused", "editable"];
        s.reads.next.replace(vec![(150, None)]);
        let r = call_tool(&mut s, 7, "key", json!({"combo": "Return"})).await;
        assert!(
            reply_text(&r).contains("; page changed (settled after"),
            "{r}"
        );
    });
}

#[test]
fn a_content_wait_outlasts_a_placeholder_before_the_new_content() {
    local(async {
        let mut s = session("content-early");
        fake_page(&s);
        call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "Save"})).await;
        // A spinner at once, the content after a network round trip.
        s.reads
            .next
            .replace(vec![(10, None), (300, Some((30, "Saved".into())))]);
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "Open"})).await;
        assert!(
            reply_text(&r).contains("; page changed (settled after"),
            "{r}"
        );
        assert!(start.elapsed() >= Duration::from_millis(600));
        let r = call_tool(&mut s, 4, "find", json!({"app": "fake", "query": "Saved"})).await;
        assert!(reply_text(&r).contains("push button \"Saved\""), "{r}");
    });
}

#[test]
fn a_content_wait_is_short_while_the_app_never_goes_quiet() {
    local(async {
        let mut s = session("content-noise");
        fake_page(&s);
        // Another tab's clock or video: a change every 20 ms.
        let shown = s.shown.clone();
        let ticking = Rc::new(std::cell::Cell::new(true));
        let ticks = ticking.clone();
        tokio::task::spawn_local(async move {
            while ticks.get() {
                tokio::time::sleep(Duration::from_millis(20)).await;
                shown.seq.set(shown.seq.get() + 1);
            }
        });
        let start = Instant::now();
        let r = call_tool(&mut s, 2, "act", json!({"app": "fake", "query": "Open"})).await;
        let took = start.elapsed();
        assert!(reply_text(&r).contains("still changing after "), "{r}");
        assert!(took < Duration::from_millis(900), "{took:?}");
        // The app changed between the call's start and the input: that
        // is not the page's change.
        s.reads.noise.set(true);
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "Open"})).await;
        assert!(
            reply_text(&r).contains("; app was already changing; still changing after "),
            "{r}"
        );
        assert!(start.elapsed() < Duration::from_millis(900));
        ticking.set(false);
        tokio::time::sleep(Duration::from_millis(50)).await;
        // Once it is quiet, the wait ends at the first quiet.
        let r = call_tool(&mut s, 4, "act", json!({"app": "fake", "query": "Open"})).await;
        assert!(
            reply_text(&r).contains("; app was already changing; quiet after "),
            "{r}"
        );
    });
}
