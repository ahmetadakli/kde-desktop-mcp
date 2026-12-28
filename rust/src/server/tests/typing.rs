//! key, type_text and the clipboard.

use serde_json::{Value as Json, json};

use crate::backend::Info;
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{call_tool, error_text, focus_id, local, reply_text, session};

#[test]
fn clipboard_round_trips_and_needs_an_allowed_window() {
    local(async {
        let mut s = session("clipboard");
        let text = |r: &Json| {
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let r = call_tool(&mut s, 2, "clipboard_get", json!({})).await;
        assert_eq!(text(&r), "(the clipboard is empty)");
        let r = call_tool(&mut s, 3, "clipboard_set", json!({"text": "çağ €\n😀"})).await;
        assert_eq!(text(&r), "clipboard set to 7 chars");
        let r = call_tool(&mut s, 4, "clipboard_get", json!({})).await;
        assert_eq!(text(&r), "çağ €\n😀");
        let r = call_tool(&mut s, 5, "clipboard_get", json!({"limit": 2})).await;
        assert_eq!(text(&r), "ça\n(cut at 2 chars)");
        // Nothing is read or written while the app in front is not allowed.
        let allow = std::env::temp_dir().join(format!(
            "desktop-mcp-test-{}-clipboard.txt",
            std::process::id()
        ));
        std::fs::write(&allow, "other\n").unwrap();
        for (id, tool, args) in [
            (6, "clipboard_get", json!({})),
            (7, "clipboard_set", json!({"text": "x"})),
        ] {
            let r = call_tool(&mut s, id, tool, args).await;
            assert_eq!(r["result"]["isError"], true, "{r}");
            assert!(text(&r).contains("not in"), "{r}");
        }
        std::fs::write(&allow, "fake\n").unwrap();
        let r = call_tool(&mut s, 8, "clipboard_get", json!({})).await;
        assert_eq!(text(&r), "çağ €\n😀");
    });
}

#[test]
fn typing_reports_focus_and_warns_off_a_text_field() {
    local(async {
        let mut s = session("focusnote");
        // An app's own widget: maybe it takes text, maybe not.
        s.focus.borrow_mut().role = "panel".into();
        let r = call_tool(&mut s, 2, "type_text", json!({"text": "hi"})).await;
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(
            text.starts_with("typed 2 chars into fake; focus: [1] panel \"OK\""),
            "{text}"
        );
        assert!(
            text.contains("(not an editable field: check where the text went)"),
            "{text}"
        );
        let r = call_tool(&mut s, 3, "key", json!({"combo": "a"})).await;
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        // The same element again: the same id.
        assert!(text.contains("; focus: [1] panel \"OK\""), "{text}");
        assert!(!text.contains("not an editable"), "{text}");
    });
}

#[test]
fn typing_into_an_element_that_takes_no_text_is_refused_before_sending() {
    local(async {
        let mut s = session("type-no-field");
        // Ferdium: the focus on a chat's search results, not its box.
        *s.focus.borrow_mut() = Info {
            states: vec!["focused"],
            actions: Vec::new(),
            ..fake_node("section", "Arama sonuçları.", &[])
        };
        *s.field.borrow_mut() = Some(String::new());
        let args = json!({"text": "Merhaba, yarın görüşelim mi?"});
        let r = call_tool(&mut s, 2, "type_text", args.clone()).await;
        assert!(
            error_text(&r).starts_with(
                "the focus is on [1] section \"Arama sonuçları.\", which takes no text; \
                 nothing sent. Focus the text field first (click or focus it, or key tab), \
                 then type; key sends shortcuts\n"
            ),
            "{r}"
        );
        assert_eq!(s.field.borrow().as_deref(), Some(""));
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // A newline alone is Enter, which a button or a list takes.
        let r = call_tool(&mut s, 3, "type_text", json!({"text": "\n"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(*s.keys.borrow(), vec!["down enter", "up enter"]);
        // Marked editable (a contenteditable section), a terminal, or a
        // role that may take text (a spreadsheet's cell): typed.
        for (role, states) in [
            ("section", vec!["focused", "editable"]),
            ("terminal", vec!["focused"]),
            ("table cell", vec!["focused"]),
            ("frame", vec!["active"]),
        ] {
            *s.field.borrow_mut() = Some(String::new());
            {
                let mut f = s.focus.borrow_mut();
                f.role = role.into();
                f.states = states;
            }
            let r = call_tool(&mut s, 4, "type_text", args.clone()).await;
            assert_ne!(r["result"]["isError"], true, "{role}: {r}");
            assert_eq!(
                s.field.borrow().as_deref(),
                Some("Merhaba, yarın görüşelim mi?"),
                "{role}"
            );
        }
        // The focus another app holds (one read before the switch to
        // this one) is no reason to refuse.
        s.focus.borrow_mut().role = "push button".into();
        *s.focus_app.borrow_mut() = "other".into();
        *s.field.borrow_mut() = Some(String::new());
        let r = call_tool(&mut s, 5, "type_text", json!({"text": "x"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.field.borrow().as_deref(), Some("x"));
    });
}

#[test]
fn a_trailing_newline_is_pressed_as_enter() {
    local(async {
        let mut s = session("type-enter");
        s.focus.borrow_mut().role = "entry".into();
        let r = call_tool(&mut s, 2, "type_text", json!({"text": "abc\n"})).await;
        assert!(
            reply_text(&r).contains("typed 3 chars into fake, then pressed Enter"),
            "{r}"
        );
        assert!(
            s.keys
                .borrow()
                .ends_with(&["down enter".to_string(), "up enter".to_string()])
        );
        let r = call_tool(&mut s, 3, "type_text", json!({"text": "a\nb"})).await;
        assert!(
            reply_text(&r).starts_with("typed 3 chars into fake;"),
            "{r}"
        );
    });
}

#[test]
fn focus_in_an_app_not_allowed_is_not_reported() {
    local(async {
        let mut s = session("focusapp");
        *s.focus_app.borrow_mut() = "secret".into();
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_eq!(reply_text(&r), "sent a x1 to fake", "{r}");
        // Focus moved to another allowed app: the id is tagged with it.
        *s.focus_app.borrow_mut() = "Fake".into();
        let id = focus_id(&mut s, 3).await;
        let r = call_tool(&mut s, 4, "act", json!({"id": id})).await;
        assert_eq!(
            reply_text(&r),
            "Press -> ok; effect: no visible change",
            "{r}"
        );
    });
}
