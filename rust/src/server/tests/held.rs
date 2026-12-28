//! Modifiers, hold and drag: everything pressed is released.

use std::time::Duration;

use serde_json::json;

use crate::server::held::{canon_key, chord_keys, modifiers_arg};
use crate::server::surfaces::opens_surface;
use crate::server::tests::fake::{FAIL_X, SLOW_X};
use crate::server::tests::support::{
    call_tool, local, log, replies_within, reply_text, send, session, set_active,
};
use crate::server::tools::drag::DRAG_STEPS;

#[test]
fn modifiers_go_down_before_the_click_and_up_after_it_in_reverse() {
    local(async {
        let mut s = session("modifiers");
        let r = call_tool(
            &mut s,
            2,
            "mouse",
            json!({"x": 5, "y": 5, "button": "middle", "clicks": 3,
                   "modifiers": ["ctrl", "Shift"]}),
        )
        .await;
        assert_eq!(reply_text(&r), "pointer at (5,5) in fake with ctrl+shift");
        assert_eq!(
            log(&s),
            [
                "keydown ctrl",
                "keydown shift",
                "click middle x3",
                "keyup shift",
                "keyup ctrl"
            ]
        );
        s.keys.borrow_mut().clear();
        // A chord string works too; scroll and click take them as well.
        let r = call_tool(
            &mut s,
            3,
            "scroll",
            json!({"app": "fake", "query": "OK", "amount": 2, "modifiers": "control"}),
        )
        .await;
        assert!(
            reply_text(&r).ends_with("scrolled 2 at 0,0 with ctrl"),
            "{r}"
        );
        let r = call_tool(
            &mut s,
            4,
            "click",
            json!({"app": "fake", "query": "OK", "modifiers": ["alt"]}),
        )
        .await;
        assert!(
            reply_text(&r).ends_with("clicked left x1 at 0,0 with alt"),
            "{r}"
        );
        assert_eq!(
            log(&s),
            [
                "keydown ctrl",
                "scroll 2",
                "keyup ctrl",
                "keydown alt",
                "click left x1",
                "keyup alt"
            ]
        );
        // Anything but ctrl/shift/alt/meta fails before any input.
        s.keys.borrow_mut().clear();
        let r = call_tool(
            &mut s,
            5,
            "mouse",
            json!({"x": 5, "y": 5, "modifiers": ["ctrl", "a"]}),
        )
        .await;
        assert!(reply_text(&r).contains("unknown modifier 'a'"), "{r}");
        assert!(log(&s).is_empty(), "{:?}", log(&s));
    });
}

#[test]
fn modifiers_are_parsed_from_lists_and_chords() {
    assert_eq!(modifiers_arg(&json!({})), Ok(vec![]));
    assert_eq!(
        modifiers_arg(&json!({"modifiers": ["Control", "win", "ctrl"]})),
        Ok(vec!["ctrl".to_string(), "meta".to_string()])
    );
    assert_eq!(
        modifiers_arg(&json!({"modifiers": "shift+alt"})),
        Ok(vec!["shift".to_string(), "alt".to_string()])
    );
    assert!(modifiers_arg(&json!({"modifiers": [1]})).is_err());
    assert!(modifiers_arg(&json!({"modifiers": ["enter"]})).is_err());
}

#[test]
fn key_names_are_one_name_per_key() {
    assert_eq!(chord_keys("ctrl+Page_Down"), vec!["ctrl", "pagedown"]);
    for name in ["page_up", "Page-Up", "PgUp", "prior", "pageup"] {
        assert_eq!(canon_key(name), "pageup", "{name}");
    }
    for name in ["page_down", "pgdn", "pgdown", "next"] {
        assert_eq!(canon_key(name), "pagedown", "{name}");
    }
    assert_eq!(canon_key("-"), "-");
    // The context-menu key opens a menu, by any of its names.
    for combo in ["menu", "Menu", "apps", "context_menu"] {
        assert!(opens_surface("key", &json!({"combo": combo})), "{combo}");
    }
}

#[test]
fn held_keys_and_buttons_are_listed_and_left_alone() {
    local(async {
        let mut s = session("hold");
        let r = call_tool(&mut s, 2, "hold", json!({"key": "shift"})).await;
        assert_eq!(reply_text(&r), "holding shift in fake; held: shift");
        let r = call_tool(&mut s, 3, "hold", json!({"button": "left"})).await;
        assert_eq!(reply_text(&r), "holding left in fake; held: shift, left");
        // A held modifier is not pressed or released again by a click,
        // nor a held key by a chord.
        let r = call_tool(
            &mut s,
            4,
            "mouse",
            json!({"x": 1, "y": 1, "button": "right", "modifiers": ["shift", "ctrl"]}),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "pointer at (1,1) in fake with shift+ctrl; held: shift, left"
        );
        let r = call_tool(&mut s, 5, "key", json!({"combo": "shift+a"})).await;
        assert!(reply_text(&r).starts_with("sent shift+a x1 to fake"), "{r}");
        assert!(reply_text(&r).ends_with("; held: shift, left"), "{r}");
        // Moving with the button held drags; read-only tools say it too.
        let r = call_tool(&mut s, 6, "mouse", json!({"x": 9, "y": 9, "clicks": 0})).await;
        assert_eq!(
            reply_text(&r),
            "pointer at (9,9) in fake; held: shift, left"
        );
        let r = call_tool(&mut s, 7, "cursor_position", json!({})).await;
        assert_eq!(reply_text(&r), "cursor at (12,34); held: shift, left");
        let r = call_tool(&mut s, 8, "hold", json!({"key": "shift", "down": false})).await;
        assert_eq!(reply_text(&r), "released shift; held: left");
        let r = call_tool(&mut s, 9, "hold", json!({"down": false})).await;
        assert_eq!(reply_text(&r), "released left; nothing held");
        let r = call_tool(&mut s, 10, "hold", json!({"down": false})).await;
        assert_eq!(reply_text(&r), "nothing was held; nothing sent");
        assert_eq!(
            log(&s),
            [
                "keydown shift",
                "press left",
                "keydown ctrl",
                "click right x1",
                "keyup ctrl",
                "down a",
                "up a",
                "keyup shift",
                "release left"
            ]
        );
    });
}

#[test]
fn hold_presses_only_into_an_allowed_window_but_always_releases() {
    local(async {
        let mut s = session("hold-allow");
        let r = call_tool(&mut s, 2, "hold", json!({"key": "ctrl+alt"})).await;
        assert_eq!(reply_text(&r), "holding ctrl+alt in fake; held: ctrl, alt");
        set_active(&s, 0);
        let r = call_tool(&mut s, 3, "hold", json!({"key": "meta"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        // The failure released what was held.
        assert!(reply_text(&r).ends_with("; released alt, ctrl"), "{r}");
        let r = call_tool(&mut s, 4, "hold", json!({"key": "alt", "down": false})).await;
        assert_eq!(reply_text(&r), "released alt; nothing held");
        assert_eq!(
            log(&s),
            [
                "keydown ctrl",
                "keydown alt",
                "keyup alt",
                "keyup ctrl",
                "keyup alt"
            ]
        );
        for bad in [
            json!({}),
            json!({"key": "a", "button": "left"}),
            json!({"button": "x"}),
        ] {
            let r = call_tool(&mut s, 5, "hold", bad).await;
            assert_eq!(r["result"]["isError"], true, "{r}");
        }
    });
}

#[test]
fn a_failed_call_releases_its_modifiers_and_everything_held() {
    local(async {
        let mut s = session("hold-fail");
        call_tool(&mut s, 2, "hold", json!({"key": "ctrl"})).await;
        let r = call_tool(
            &mut s,
            3,
            "mouse",
            json!({"x": FAIL_X, "y": 0, "modifiers": ["alt"]}),
        )
        .await;
        assert_eq!(
            reply_text(&r).lines().next().unwrap(),
            "Error executing tool mouse: pointer failed; maybe sent: look before retrying; \
             released ctrl"
        );
        assert_eq!(
            log(&s),
            ["keydown ctrl", "keydown alt", "keyup alt", "keyup ctrl"]
        );
        // Clicking a held button would release it: refused, and the
        // failure releases it.
        call_tool(&mut s, 4, "hold", json!({"button": "left"})).await;
        let r = call_tool(&mut s, 5, "mouse", json!({"x": 1, "y": 1})).await;
        assert!(
            reply_text(&r).contains("the left button is held; release it with hold"),
            "{r}"
        );
        assert!(
            reply_text(&r)
                .lines()
                .next()
                .unwrap()
                .ends_with("; released left"),
            "{r}"
        );
        let r = call_tool(&mut s, 6, "cursor_position", json!({})).await;
        assert_eq!(reply_text(&r), "cursor at (12,34)");
    });
}

#[test]
fn a_cancelled_call_leaves_nothing_held() {
    local(async {
        let mut s = session("hold-cancel");
        call_tool(&mut s, 2, "hold", json!({"key": "shift"})).await;
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {
                "name": "mouse",
                "arguments": {"x": SLOW_X, "y": 0, "modifiers": ["ctrl"]}}}),
        )
        .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(log(&s), ["keydown shift", "keydown ctrl"]);
        send(
            &mut s,
            json!({"jsonrpc": "2.0", "method": "notifications/cancelled",
                   "params": {"requestId": 3}}),
        )
        .await;
        let r = call_tool(&mut s, 4, "cursor_position", json!({})).await;
        assert_eq!(r["id"], 4, "{r}");
        assert_eq!(reply_text(&r), "cursor at (12,34)");
        assert_eq!(
            log(&s),
            ["keydown shift", "keydown ctrl", "keyup ctrl", "keyup shift"]
        );
    });
}

#[test]
fn end_of_input_releases_what_is_held() {
    local(async {
        let mut s = session("hold-eof");
        call_tool(&mut s, 2, "hold", json!({"button": "right"})).await;
        drop(std::mem::replace(&mut s.stdin, tokio::io::duplex(1).0));
        replies_within(&mut s, Duration::from_secs(1)).await;
        assert_eq!(log(&s), ["press right", "release right"]);
    });
}

#[test]
fn drag_moves_in_steps_and_releases() {
    local(async {
        let mut s = session("drag");
        let r = call_tool(
            &mut s,
            2,
            "drag",
            json!({"from_x": 0, "from_y": 0, "to_x": 120, "to_y": 60}),
        )
        .await;
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "dragged left from (0,0) to (120,60) in fake");
        let log = s.keys.borrow().clone();
        assert_eq!(log[..2], ["move 0,0", "press left"]);
        assert_eq!(log[log.len() - 2..], ["move 120,60", "release left"]);
        assert_eq!(log.len(), 2 + DRAG_STEPS as usize + 1);
        // Screenshot pixels: (50, 25) of the fake's 2x image at (10, 20).
        call_tool(&mut s, 3, "screenshot", json!({"inline": false})).await;
        let r = call_tool(
            &mut s,
            4,
            "drag",
            json!({"from_x": 0, "from_y": 0, "to_x": 50, "to_y": 25, "image": true}),
        )
        .await;
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "dragged left from (11,21) to (111,71) in fake");
        let _ = std::fs::remove_file(
            std::env::temp_dir().join(format!("desktop-mcp-test-{}-drag.png", std::process::id())),
        );
    });
}
