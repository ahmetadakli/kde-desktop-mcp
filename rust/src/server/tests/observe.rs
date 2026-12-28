//! The effect line and the observe views.

use serde_json::{Value as Json, json};

use crate::backend;
use crate::server::observe::{Fingerprint, effect_text};
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{call_tool, fake_mail, local, page, reply_text, session};

#[test]
fn effect_names_window_focus_and_event_changes() {
    let fp = |window: Option<(&str, &str)>, focus: Option<&str>| Fingerprint {
        window: window.map(|(a, t)| (a.to_string(), t.to_string())),
        focus: focus.map(|n| (1u32, "push button".to_string(), n.to_string(), vec![])),
        app: None,
        page: None,
        content: None,
    };
    let allowed = |app: &str| app != "secret";
    let kate = Some(("kate", "a.txt — Kate"));
    let before = fp(kate, Some("OK"));
    let effect = |after: &Fingerprint<u32>, events| effect_text(&before, after, events, allowed);
    assert_eq!(effect(&fp(kate, Some("OK")), None), "no visible change");
    assert_eq!(
        effect(&fp(kate, Some("OK")), Some(false)),
        "no visible change"
    );
    assert_eq!(effect(&fp(kate, Some("OK")), Some(true)), "changed");
    assert_eq!(effect(&fp(kate, Some("Cancel")), Some(false)), "changed");
    assert_eq!(
        effect(&fp(Some(("kate", "Save As — Kate")), None), None),
        "changed (window title now 'Save As — Kate')"
    );
    assert_eq!(
        effect(&fp(Some(("dolphin", "Home")), None), None),
        "window changed to 'Home'"
    );
    // Titles of windows of apps not allowed are not shown.
    assert_eq!(
        effect(&fp(Some(("secret", "Bank — Secret")), None), None),
        "window changed to one of 'secret' (not allowed)"
    );
    assert_eq!(
        effect(&fp(None, None), None),
        "window changed (none active now)"
    );
}

#[test]
fn effect_without_events_compares_the_content() {
    let fp = |content: Option<u64>| Fingerprint {
        window: Some(("calculatorapp".to_string(), "Hesap Makinesi".to_string())),
        focus: Some((1u32, "button".to_string(), "Yedi".to_string(), vec![])),
        app: None,
        page: None,
        content,
    };
    let allowed = |_: &str| true;
    // Only the display changed: focus and title stayed.
    assert_eq!(
        effect_text(&fp(Some(1)), &fp(Some(2)), None, allowed),
        "changed"
    );
    assert_eq!(
        effect_text(&fp(Some(1)), &fp(Some(1)), None, allowed),
        "no visible change"
    );
    // Not read on one side: nothing to compare.
    assert_eq!(
        effect_text(&fp(None), &fp(Some(2)), None, allowed),
        "no visible change"
    );
    // Events, where the backend gets them, decide.
    assert_eq!(
        effect_text(&fp(Some(1)), &fp(Some(2)), Some(false), allowed),
        "no visible change"
    );
}

#[test]
fn observe_adds_a_view_after_the_input() {
    local(async {
        let mut s = session("observe");
        let r = call_tool(
            &mut s,
            2,
            "click",
            json!({"app": "fake", "query": "OK", "observe": "screenshot", "settle_ms": 0}),
        )
        .await;
        let content = &r["result"]["content"];
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.starts_with(
                "[1] push button \"OK\": clicked left x1 at 0,0; effect: no visible change\n"
            ),
            "{text}"
        );
        assert!(
            text.contains("200x100 px of screen area at (10,20)"),
            "{text}"
        );
        assert_eq!(content[1]["type"], "image", "{r}");
        let _ = std::fs::remove_file(text.lines().nth(1).unwrap());
        let r = call_tool(&mut s, 3, "act", json!({"id": 1, "observe": "focus"})).await;
        assert_eq!(
            reply_text(&r),
            "Press -> ok; effect: no visible change\nfocus: [1] push button \"OK\"",
            "{r}"
        );
        let r = call_tool(
            &mut s,
            4,
            "mouse",
            json!({"x": 1, "y": 2, "observe": "tree"}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with("pointer at (1,2) in fake; effect: no visible change\nfake"),
            "{r}"
        );
        // A bad value fails before any input.
        let r = call_tool(&mut s, 5, "key", json!({"combo": "a", "observe": "all"})).await;
        assert!(reply_text(&r).contains("observe 'all': use one of"), "{r}");
        assert!(s.keys.borrow().iter().all(|k| !k.contains("down a")));
    });
}

#[test]
fn the_effect_line_names_a_page_that_changed_or_loads() {
    local(async {
        let mut s = session("page-effect");
        fake_mail(&s);
        *s.reads.page.borrow_mut() = Some(page("Inbox (3)", "https://mail/#inbox", false));
        let act =
            json!({"app": "fake", "query": "Invoice March", "role": "table row", "settle_ms": 0});
        let effect = |r: &Json| {
            let t = reply_text(r);
            t[t.find("effect: ").expect(t) + 8..].to_string()
        };
        // Nothing changed: still "no visible change".
        let r = call_tool(&mut s, 2, "act", act.clone()).await;
        assert_eq!(effect(&r), "no visible change", "{r}");
        // The row opened its mail: the page's title changed, though
        // the window's did not (yet).
        *s.reads.page_next.borrow_mut() =
            Some(page("Invoice March - Mail", "https://mail/#inbox/1", false));
        let r = call_tool(&mut s, 3, "act", act.clone()).await;
        assert_eq!(effect(&r), "page changed to 'Invoice March - Mail'", "{r}");
        // The next page of results: same title, another address, loading.
        *s.reads.page_next.borrow_mut() =
            Some(page("Invoice March - Mail", "https://mail/#inbox/2", true));
        let r = call_tool(&mut s, 4, "act", act.clone()).await;
        assert_eq!(
            effect(&r),
            "page changed to 'Invoice March - Mail' (https://mail/#inbox/2) \
             (still loading: wait_idle before reading it)",
            "{r}"
        );
        // Still loading, same page, as it was before the input: the
        // input made no change of its own.
        let r = call_tool(&mut s, 5, "act", act.clone()).await;
        assert_eq!(
            effect(&r),
            "no visible change (the page was already loading: wait_idle before reading it)",
            "{r}"
        );
        // Done loading; then the input starts a load of the same page.
        *s.reads.page.borrow_mut() =
            Some(page("Invoice March - Mail", "https://mail/#inbox/2", false));
        *s.reads.page_next.borrow_mut() =
            Some(page("Invoice March - Mail", "https://mail/#inbox/2", true));
        let r = call_tool(&mut s, 6, "act", act.clone()).await;
        assert_eq!(
            effect(&r),
            "changed: the page started loading (wait_idle before reading it)",
            "{r}"
        );
    });
}

#[test]
fn a_page_loading_before_the_input_is_no_change_of_its() {
    let fp = |page: Option<backend::Page>, focus: &str| Fingerprint {
        window: Some(("firefox".to_string(), "Mail — Mozilla Firefox".to_string())),
        focus: Some((1u32, "link".to_string(), focus.to_string(), vec![])),
        app: None,
        page,
        content: None,
    };
    let allowed = |_: &str| true;
    let busy = Some(page("Mail", "u1", true));
    let idle = Some(page("Mail", "u1", false));
    // Busy before and after, nothing else: no change, events or not.
    assert_eq!(
        effect_text(
            &fp(busy.clone(), "a"),
            &fp(busy.clone(), "a"),
            Some(false),
            allowed
        ),
        "no visible change (the page was already loading: wait_idle before reading it)"
    );
    assert_eq!(
        effect_text(
            &fp(busy.clone(), "a"),
            &fp(busy.clone(), "a"),
            Some(true),
            allowed
        ),
        "not known: the page was already loading (wait_idle before reading it)"
    );
    // The focus moved meanwhile: a change.
    assert_eq!(
        effect_text(
            &fp(busy.clone(), "a"),
            &fp(busy.clone(), "b"),
            None,
            allowed
        ),
        "changed (the page is still loading: wait_idle before reading it)"
    );
    // It started loading after the input.
    assert_eq!(
        effect_text(
            &fp(idle.clone(), "a"),
            &fp(busy.clone(), "a"),
            None,
            allowed
        ),
        "changed: the page started loading (wait_idle before reading it)"
    );
    // It finished loading: its events are the ones the app sent.
    assert_eq!(
        effect_text(&fp(busy, "a"), &fp(idle.clone(), "a"), Some(false), allowed),
        "no visible change"
    );
    assert_eq!(
        effect_text(&fp(idle.clone(), "a"), &fp(idle, "a"), Some(true), allowed),
        "changed"
    );
}

#[test]
fn the_page_is_the_one_of_the_window_the_input_goes_to() {
    local(async {
        let mut s = session("page-window");
        fake_mail(&s);
        *s.reads.page.borrow_mut() = Some(page("Inbox (3)", "https://mail/#inbox", false));
        let act =
            json!({"app": "fake", "query": "Invoice March", "role": "table row", "settle_ms": 0});
        let effect = |r: &Json| {
            let t = reply_text(r);
            t[t.find("effect: ").expect(t) + 8..].to_string()
        };
        *s.reads.page_next.borrow_mut() =
            Some(page("Invoice March - Mail", "https://mail/#inbox/1", false));
        let r = call_tool(&mut s, 2, "act", act.clone()).await;
        assert_eq!(effect(&r), "page changed to 'Invoice March - Mail'", "{r}");
        // A second browser window shows, and none is active: which
        // window the input reaches is not known, so no page is
        // compared (rather than the other window's).
        s.more_windows.borrow_mut().push(60);
        s.nodes
            .borrow_mut()
            .insert(60, fake_node("frame", "Other — Mail", &[]));
        *s.reads.page_next.borrow_mut() =
            Some(page("Lunch - Mail", "https://mail/#inbox/3", false));
        let r = call_tool(&mut s, 3, "act", act.clone()).await;
        assert_eq!(effect(&r), "no visible change", "{r}");
        // The other window is active: its page, and no document there.
        {
            let mut n = s.nodes.borrow_mut();
            n.get_mut(&60).unwrap().states.push("active");
        }
        let r = call_tool(&mut s, 4, "act", act.clone()).await;
        assert_eq!(effect(&r), "no visible change", "{r}");
        // The mail window active again: its page found again.
        s.nodes.borrow_mut().get_mut(&60).unwrap().states.clear();
        s.focus.borrow_mut().states.push("active");
        *s.reads.page_next.borrow_mut() =
            Some(page("Archive - Mail", "https://mail/#archive", false));
        let r = call_tool(&mut s, 5, "act", act).await;
        assert_eq!(effect(&r), "page changed to 'Archive - Mail'", "{r}");
    });
}

#[test]
fn the_effect_line_hears_the_app_the_input_went_to() {
    local(async {
        let mut s = session("effect-app");
        fake_mail(&s);
        // The app reports changes on a window of its own, not on the
        // focused element (the terminal had focus).
        s.more_windows.borrow_mut().push(60);
        s.nodes
            .borrow_mut()
            .insert(60, fake_node("frame", "Other — Mail", &[]));
        s.reads.events_on.set(Some(60));
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "Lunch", "settle_ms": 0}),
        )
        .await;
        assert!(reply_text(&r).ends_with("; effect: changed"), "{r}");
        // Without an app named: the active window's app.
        let r = call_tool(
            &mut s,
            3,
            "key",
            json!({"combo": "a", "observe": "effect", "settle_ms": 0}),
        )
        .await;
        assert!(reply_text(&r).contains("; effect: changed"), "{r}");
    });
}

#[test]
fn effect_prefers_the_page_to_the_window_title() {
    let fp = |title: &str, page: Option<backend::Page>| Fingerprint {
        window: Some(("firefox".to_string(), format!("{title} — Mozilla Firefox"))),
        focus: None::<(u32, String, String, Vec<&'static str>)>,
        app: None,
        page,
        content: None,
    };
    let allowed = |_: &str| true;
    let before = fp("Inbox", Some(page("Inbox", "u1", false)));
    let after = fp("Mail 1", Some(page("Mail 1", "u2", false)));
    assert_eq!(
        effect_text(&before, &after, Some(true), allowed),
        "page changed to 'Mail 1'"
    );
    // A new page without a title yet: its address.
    let after = fp("Inbox", Some(page("", "https://x/2", true)));
    assert_eq!(
        effect_text(&before, &after, None, allowed),
        "page changed to https://x/2 (still loading: wait_idle before reading it)"
    );
    // Another app's window in front: the window line.
    let mut other = fp("x", None);
    other.window = Some(("kate".into(), "a.txt — Kate".into()));
    assert_eq!(
        effect_text(&before, &other, None, allowed),
        "window changed to 'a.txt — Kate'"
    );
}
