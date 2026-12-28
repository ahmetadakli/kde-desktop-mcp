//! apps, windows, and bringing one to the front.

use std::path::PathBuf;
use std::time::Duration;

use serde_json::json;

use crate::backend::{AppEntry, WindowChange, WindowGeo};
use crate::policy::Policy;
use crate::server::tests::support::{
    call_tool, local, replies_within, reply_text, send, session, set_active,
};
use crate::server::tools::apps::apps_text;
use crate::server::tools::menu::menu_action;
use crate::server::window_geo::{describe_window, desktop_arg, desktops_line, window_reached};
use crate::{backend, delivery};

#[test]
fn close_window_names_one_window_and_needs_confirmation() {
    local(async {
        let mut s = session("close");
        let r = call_tool(&mut s, 2, "close_window", json!({"query": "fake"})).await;
        assert!(reply_text(&r).contains("2 windows match 'fake'"), "{r}");
        let r = call_tool(&mut s, 3, "close_window", json!({"query": "konsole"})).await;
        assert!(
            reply_text(&r).contains("no window of an allowed app"),
            "{r}"
        );
        let r = call_tool(&mut s, 4, "close_window", json!({"query": "notes"})).await;
        let text = reply_text(&r);
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            text.contains("close_window on fake {\"query\":\"notes\"}")
                && text.contains("unsaved work")
                && text.contains("confirm: true"),
            "{text}"
        );
        // Confirmed: it reaches the backend, which has no window control.
        let r = call_tool(
            &mut s,
            5,
            "close_window",
            json!({"query": "notes", "confirm": true}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.contains(backend::NO_WINDOW_CONTROL), "{r}");
        assert!(
            text.ends_with("; nothing sent") && !text.contains(delivery::MAYBE_SENT),
            "{text}"
        );
        assert!(s.keys.borrow().is_empty());
    });
}

#[test]
fn move_window_without_window_control_says_nothing_sent() {
    local(async {
        let mut s = session("move-unsupported");
        let r = call_tool(&mut s, 2, "move_window", json!({"query": "notes", "x": 1})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(text.contains(backend::NO_WINDOW_CONTROL), "{text}");
        assert!(
            text.ends_with("; nothing sent") && !text.contains(delivery::MAYBE_SENT),
            "{text}"
        );
    });
}

#[test]
fn windows_lines_show_desktops() {
    let mut w = WindowGeo {
        title: "a".into(),
        app: "kate".into(),
        output: "eDP-1".into(),
        desktops: vec!["2".into()],
        ..WindowGeo::default()
    };
    assert!(describe_window(&w).ends_with(" on eDP-1, desktop 2"));
    w.desktops = vec!["all".into()];
    assert!(describe_window(&w).ends_with(", all desktops"));
    w.desktops = vec!["1".into(), "3".into()];
    assert!(describe_window(&w).ends_with(", desktops 1,3"));
    let d = |number, name: &str, current, output: &str| backend::Desktop {
        number,
        name: name.into(),
        current,
        output: output.into(),
    };
    assert_eq!(
        desktops_line(&[d(1, "Masaüstü 1", true, ""), d(2, "2", false, "")]),
        "desktops: 1 'Masaüstü 1' (current), 2"
    );
    assert_eq!(
        desktops_line(&[d(1, "1", true, "DP-1"), d(5, "mail", false, "DP-1")]),
        "workspaces: 1 (shown on DP-1), 5 'mail' (on DP-1)"
    );
    assert_eq!(
        desktops_line(&[d(0, "mail", true, "DP-1")]),
        "workspaces: 'mail' (shown on DP-1)"
    );
    assert_eq!(
        desktop_arg(&json!({"desktop": 2})).unwrap(),
        Some("2".into())
    );
    assert_eq!(
        desktop_arg(&json!({"desktop": " Web "})).unwrap(),
        Some("Web".into())
    );
    assert_eq!(desktop_arg(&json!({})).unwrap(), None);
    assert!(desktop_arg(&json!({"desktop": true})).is_err());
    let names = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(menu_action(&names(&["Show Menu", "Press"])), Some(1));
    assert_eq!(menu_action(&names(&["<Alt>D;"])), Some(0));
    assert_eq!(menu_action(&[]), None);
}

#[test]
fn window_activates_the_matching_window_before_the_input() {
    local(async {
        let mut s = session("window-activate");
        set_active(&s, 0); // the user's Konsole, not allowed
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a", "window": "todo"})).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            reply_text(&r).starts_with("activated 'todo.txt — Fake'; sent a x1 to fake"),
            "{r}"
        );
        assert_eq!(
            *s.keys.borrow(),
            vec!["activate todo.txt — Fake", "down a", "up a"]
        );
        // Another window of the same app is activated too.
        s.keys.borrow_mut().clear();
        s.focus.borrow_mut().states = vec!["focused", "editable"];
        let r = call_tool(
            &mut s,
            3,
            "type_text",
            json!({"text": "x", "window": "Notes"}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with("activated 'notes.txt — Fake'; typed 1 chars"),
            "{r}"
        );
        assert_eq!(*s.keys.borrow(), vec!["activate notes.txt — Fake"]);
        // A screenshot takes it as well.
        set_active(&s, 0);
        let r = call_tool(
            &mut s,
            4,
            "screenshot",
            json!({"window": "fake", "inline": false}),
        )
        .await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            reply_text(&r).starts_with("activated 'notes.txt — Fake'; "),
            "{r}"
        );
    });
}

#[test]
fn window_already_in_front_is_not_activated_again() {
    local(async {
        let mut s = session("window-skip");
        // notes.txt is active: matched by title and by app name.
        for (id, w) in [(2, "notes.TXT"), (3, "Fake")] {
            let r = call_tool(&mut s, id, "key", json!({"combo": "a", "window": w})).await;
            assert!(reply_text(&r).starts_with("sent a x1 to fake"), "{r}");
        }
        assert_eq!(*s.keys.borrow(), vec!["down a", "up a", "down a", "up a"]);
    });
}

#[test]
fn window_without_a_match_fails_before_any_input() {
    local(async {
        let mut s = session("window-none");
        set_active(&s, 0);
        // No such window; Konsole's own does not count, it is not allowed.
        for (id, w) in [(2, "nothing"), (3, "konsole")] {
            let r = call_tool(&mut s, id, "key", json!({"combo": "a", "window": w})).await;
            assert_eq!(r["result"]["isError"], true, "{r}");
            let want = format!("no window of an allowed app matches '{w}'");
            assert!(reply_text(&r).contains(&want), "{r}");
        }
        let r = call_tool(&mut s, 4, "key", json!({"combo": "a", "window": 5})).await;
        assert!(reply_text(&r).contains("window must be a string"), "{r}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
    });
}

#[test]
fn no_window_means_no_activation() {
    local(async {
        let mut s = session("window-absent");
        set_active(&s, 0);
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains("active window app 'konsole' is not in"),
            "{r}"
        );
        assert!(reply_text(&r).contains("pass window="), "{r}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        assert_eq!(s.active.borrow().0, "konsole");
    });
}

#[test]
fn activation_and_input_hold_the_input_lock_together() {
    local(async {
        let mut s = session("window-lock");
        set_active(&s, 0);
        let calls = [
            (2, json!({"combo": "a", "window": "todo"})),
            (3, json!({"combo": "b"})),
        ];
        for (id, args) in calls {
            send(
                &mut s,
                json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
                "params": {"name": "key", "arguments": args}}),
            )
            .await;
        }
        let replies = replies_within(&mut s, Duration::from_millis(500)).await;
        assert_eq!(replies.len(), 2, "{replies:?}");
        assert_eq!(
            *s.keys.borrow(),
            vec![
                "activate todo.txt — Fake",
                "down a",
                "up a",
                "down b",
                "up b"
            ]
        );
        // Inside a batch too (each step takes the lock itself).
        s.keys.borrow_mut().clear();
        set_active(&s, 0);
        let steps = json!({"steps": [
            {"tool": "key", "args": {"combo": "c", "window": "todo"}},
            {"tool": "key", "args": {"combo": "d"}},
        ]});
        let r = call_tool(&mut s, 4, "batch", steps).await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert!(
            reply_text(&r).contains("[1] key: activated 'todo.txt — Fake'; sent c"),
            "{r}"
        );
        assert_eq!(
            *s.keys.borrow(),
            vec![
                "activate todo.txt — Fake",
                "down c",
                "up c",
                "down d",
                "up d"
            ]
        );
    });
}

#[test]
fn apps_lists_allowed_windows_and_blocked_names_on_one_line() {
    let w = |title: &str, active: bool| backend::WindowEntry {
        kind: "frame".into(),
        title: title.into(),
        active,
    };
    let app = |name: &str, windows| AppEntry {
        name: name.into(),
        windows,
    };
    let list = || {
        vec![
            app("kwin", vec![w("", false)]),
            app("konsole", vec![w("~ : claude", false)]),
            app(
                "Firefox",
                vec![w("Page — Mozilla Firefox", true), w("", false)],
            ),
            app("konsole", vec![w("other", false)]),
            app("plasmashell", vec![w("Desktop", false), w("", false)]),
            app("idle", vec![]),
        ]
    };
    let file = PathBuf::from("/home/u/.config/desktop-mcp/allow.txt");
    let allow = Policy::parse("firefox");
    assert_eq!(
        apps_text(list(), &allow, &file, "restart note"),
        "Firefox (allowed)\n  - frame: 'Page — Mozilla Firefox' [active]\n\
         blocked: kwin, konsole, plasmashell"
    );
    // An untitled window is listed when it is the active one; so is
    // a blocked app's.
    let mut l = list();
    l[1].windows[0].active = true;
    l[2].windows[0].active = false;
    l[2].windows[1].active = true;
    assert_eq!(
        apps_text(l, &allow, &file, "restart note"),
        "Firefox (allowed)\n  - frame: 'Page — Mozilla Firefox'\n  - frame: '' [active]\n\
         blocked: kwin, konsole [active], plasmashell"
    );
    // Nothing allowed: where the allowlist is, and the note.
    assert_eq!(
        apps_text(list(), &Policy::default(), &file, "restart note"),
        "blocked: kwin, konsole, Firefox [active], plasmashell\n\
         no allowed app has a window; allowlist file: \
         /home/u/.config/desktop-mcp/allow.txt\nrestart note"
    );
}

#[test]
fn window_reached_checks_asked_fields_only() {
    let w = WindowGeo {
        x: 100.0,
        y: 80.0,
        width: 700.0,
        height: 450.4,
        ..WindowGeo::default()
    };
    let ask = |x, width, state: Option<&str>| WindowChange {
        x,
        width,
        state: state.map(str::to_string),
        ..WindowChange::default()
    };
    assert!(window_reached(&w, &ask(Some(100.0), Some(700.0), None)));
    assert!(window_reached(&w, &ask(None, None, Some("restore"))));
    assert!(!window_reached(&w, &ask(Some(300.0), None, None)));
    assert!(!window_reached(&w, &ask(None, None, Some("maximize"))));
    let max = WindowGeo {
        maximized: true,
        ..w.clone()
    };
    assert!(window_reached(&max, &ask(None, None, Some("maximize"))));
    assert!(!window_reached(&max, &ask(None, None, Some("restore"))));
}
