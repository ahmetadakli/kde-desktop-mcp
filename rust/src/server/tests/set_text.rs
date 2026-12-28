//! get_text and set_text.

use std::time::Instant;

use serde_json::{Value as Json, json};

use crate::backend::Info;
use crate::server::tests::fake::{FAKE_WINDOWS, fake_node};
use crate::server::tests::support::{
    Session, agent_in_konsole, call_tool, focus_id, konsole_tab, local, reply_text, session,
    set_allow,
};
use crate::server::tools::set_text::{Fit, text_fit, written_matches};
use crate::server::waits::SET_TEXT_VERIFY;

#[test]
fn get_text_says_where_a_cut_reply_goes_on() {
    local(async {
        let mut s = session("get-text-cut");
        *s.field.borrow_mut() = Some("çağ 0123456789".into());
        let args = |extra: Json| {
            let mut a = json!({"app": "fake", "query": "OK"});
            a.as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            a
        };
        let r = call_tool(&mut s, 2, "get_text", args(json!({"limit": 6}))).await;
        let text = reply_text(&r);
        assert!(
            text.ends_with(":\nçağ 01\n… cut at character 6; get_text with offset=6 reads on"),
            "{r}"
        );
        let r = call_tool(
            &mut s,
            3,
            "get_text",
            args(json!({"limit": 6, "offset": 6})),
        )
        .await;
        assert!(
            reply_text(&r)
                .ends_with(":\n234567\n… cut at character 12; get_text with offset=12 reads on"),
            "{r}"
        );
        // The rest fits: no note.
        let r = call_tool(&mut s, 4, "get_text", args(json!({"offset": 12}))).await;
        assert!(reply_text(&r).ends_with(":\n89"), "{r}");
        let r = call_tool(&mut s, 5, "get_text", args(json!({"limit": 14}))).await;
        assert!(reply_text(&r).ends_with(":\nçağ 0123456789"), "{r}");
    });
}

#[test]
fn set_text_readback_tolerates_line_endings_only() {
    assert!(written_matches("a\nb", "a\r\nb\n"));
    assert!(written_matches("", ""));
    assert!(!written_matches("hello world", "hello"));
    assert!(!written_matches("Ahmet", "ahmet"));
}

#[test]
fn set_text_tells_formatting_and_masks_from_wrong_values() {
    use Fit::*;
    assert_eq!(text_fit("05551234567", "0555 123 45 67"), Formatted);
    assert_eq!(text_fit("05551234567", "(0555) 123-45-67"), Formatted);
    assert_eq!(text_fit("tr12ab", "TR12 AB"), Formatted);
    assert_eq!(text_fit("0555abc12", "055512"), Filtered("abc".into()));
    assert_eq!(text_fit("+90 555", "90555"), Filtered("+".into()));
    // Cut short, a sign or a decimal point lost, other text: wrong.
    assert_eq!(text_fit("abcdef", "abc"), Wrong);
    assert_eq!(text_fit("05551234567", "0555123"), Wrong);
    // A length limit, though the value holds no digits.
    assert_eq!(text_fit("username2024", "username"), Wrong);
    assert_eq!(text_fit("abc123", "abc"), Wrong);
    assert_eq!(text_fit("1.5", "15"), Wrong);
    assert_eq!(text_fit("-5", "5"), Wrong);
    assert_eq!(text_fit("a+b@x.com", "ab@x.com"), Wrong);
    assert_eq!(
        text_fit("deliveredto:ahmet+853@gmail.com", "ahmet+853@gmail.com "),
        Wrong
    );
    assert_eq!(text_fit("05551234567", ""), Wrong);
    assert_eq!(text_fit("0555", "0556"), Wrong);
    assert_eq!(text_fit("12", "123"), Wrong);
}

#[test]
fn set_text_types_right_away_where_writes_did_nothing_before() {
    local(async {
        let mut s = session("inert");
        *s.field.borrow_mut() = Some("old".into());
        let id = focus_id(&mut s, 2).await;
        let reads = |s: &Session| s.keys.borrow().iter().filter(|k| *k == "read").count();
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "set_text", json!({"id": id, "text": "one"})).await;
        let first = start.elapsed();
        assert!(reply_text(&r).contains("ok (verified; typed"), "{r}");
        assert!(first >= SET_TEXT_VERIFY, "{first:?}");
        assert_eq!(s.field.borrow().as_deref(), Some("one"));
        // Known now: one look at the field, then typing, then verified.
        s.keys.borrow_mut().clear();
        let start = Instant::now();
        let r = call_tool(&mut s, 4, "set_text", json!({"id": id, "text": "two"})).await;
        assert!(reply_text(&r).contains("ok (verified; typed"), "{r}");
        assert!(start.elapsed() < SET_TEXT_VERIFY, "{:?}", start.elapsed());
        assert_eq!(s.field.borrow().as_deref(), Some("two"));
        assert_eq!(reads(&s), 2, "{:?}", s.keys.borrow());
        // Text with a newline is never retyped: the usual wait, unchanged.
        let start = Instant::now();
        let r = call_tool(&mut s, 5, "set_text", json!({"id": id, "text": "a\nb"})).await;
        assert!(
            reply_text(&r).starts_with(
                "Error executing tool set_text: it could not be typed: text with a line \
                 break is never typed (Enter could submit it); the field still holds \"two\": \
                 nothing changed; nothing sent\n"
            ),
            "{r}"
        );
        assert!(start.elapsed() >= SET_TEXT_VERIFY);
        assert_eq!(s.field.borrow().as_deref(), Some("two"));
    });
}

#[test]
fn set_text_says_nothing_changed_when_it_could_not_type() {
    local(async {
        let mut s = session("untyped");
        *s.field.borrow_mut() = Some(String::new());
        let id = focus_id(&mut s, 2).await;
        // A window not on the allowlist in front: the write did nothing
        // and typing was refused, so the field is as it was and a retry
        // is safe.
        *s.active.borrow_mut() = (FAKE_WINDOWS[0].0.into(), FAKE_WINDOWS[0].1.into());
        s.keys.borrow_mut().clear();
        let r = call_tool(
            &mut s,
            3,
            "set_text",
            json!({"id": id, "text": "05551234567"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.starts_with("Error executing tool set_text: it could not be typed: "),
            "{r}"
        );
        assert!(
            text.contains("; the field still holds \"\": nothing changed; nothing sent"),
            "{r}"
        );
        assert!(!text.contains("maybe sent"), "{r}");
        assert_eq!(s.field.borrow().as_deref(), Some(""));
        assert!(!s.keys.borrow().iter().any(|k| k.starts_with("down")));
        // A field already holding the start of the text: what typing
        // would have added is no mask the field applied.
        *s.field.borrow_mut() = Some("Room".into());
        let r = call_tool(&mut s, 4, "set_text", json!({"id": id, "text": "Room 12"})).await;
        assert!(
            reply_text(&r).contains("the field still holds \"Room\": nothing changed"),
            "{r}"
        );
    });
}

#[test]
fn set_text_never_types_into_the_agents_own_tab() {
    local(async {
        let mut s = session("untyped-self");
        set_allow("untyped-self", "fake\nkonsole\n");
        *s.field.borrow_mut() = Some(String::new());
        agent_in_konsole(&s);
        konsole_tab(&s, "pts/0");
        let id = focus_id(&mut s, 2).await;
        *s.active.borrow_mut() = (FAKE_WINDOWS[0].0.into(), FAKE_WINDOWS[0].1.into());
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 3, "set_text", json!({"id": id, "text": "rm -rf x"})).await;
        let text = reply_text(&r);
        assert!(text.contains("it could not be typed: "), "{text}");
        assert!(
            text.contains("is konsole's tab running this agent (pts/0)"),
            "{text}"
        );
        assert!(text.contains("nothing changed; nothing sent"), "{text}");
        assert_eq!(s.field.borrow().as_deref(), Some(""));
        assert!(!s.keys.borrow().iter().any(|k| k.starts_with("down")));
    });
}

#[test]
fn set_text_types_into_firefox_without_trying_its_write() {
    local(async {
        let mut s = session("gecko");
        *s.field.borrow_mut() = Some("old".into());
        *s.sem.toolkit.borrow_mut() = "gecko".into();
        let id = focus_id(&mut s, 2).await;
        s.keys.borrow_mut().clear();
        let start = Instant::now();
        let r = call_tool(&mut s, 3, "set_text", json!({"id": id, "text": "new"})).await;
        assert_eq!(
            reply_text(&r),
            "ok (verified; typed: accessibility writes have no effect in Gecko apps)",
            "{r}"
        );
        assert!(start.elapsed() < SET_TEXT_VERIFY, "{:?}", start.elapsed());
        assert!(
            !s.keys.borrow().contains(&"write".to_string()),
            "{:?}",
            s.keys.borrow()
        );
        // In the background, nothing at all goes out.
        *s.active.borrow_mut() = (FAKE_WINDOWS[0].0.into(), FAKE_WINDOWS[0].1.into());
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 4, "set_text", json!({"id": id, "text": "x"})).await;
        assert!(
            reply_text(&r).contains("the field still holds \"new\": nothing changed; nothing sent"),
            "{r}"
        );
        assert_eq!(*s.keys.borrow(), ["read", "read"]);
    });
}

#[test]
fn set_text_clears_a_field_with_backspace_when_the_write_did_nothing() {
    local(async {
        let mut s = session("clear");
        *s.field.borrow_mut() = Some("draft".into());
        let id = focus_id(&mut s, 2).await;
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 3, "set_text", json!({"id": id, "text": ""})).await;
        assert_eq!(
            reply_text(&r),
            "ok (verified; typed, the accessibility write had no effect)",
            "{r}"
        );
        assert_eq!(s.field.borrow().as_deref(), Some(""));
        let keys = s.keys.borrow();
        assert!(keys.contains(&"down ctrl+a".to_string()), "{keys:?}");
        assert!(keys.contains(&"down backspace".to_string()), "{keys:?}");
    });
}

#[test]
fn set_text_warns_of_a_mask_and_fails_a_value_cut_short() {
    local(async {
        let mut s = session("mask");
        *s.field.borrow_mut() = Some(String::new());
        s.sem.mask.set(Some(|t| {
            t.chars().filter(char::is_ascii_digit).take(8).collect()
        }));
        let id = focus_id(&mut s, 2).await;
        let r = call_tool(
            &mut s,
            3,
            "set_text",
            json!({"id": id, "text": "0555abc12"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], false, "{r}");
        assert_eq!(
            reply_text(&r),
            "ok with a warning: the field dropped \"abc\", which it does not accept; it \
             holds \"055512\" (6 chars, 9 asked; typed, the accessibility write had no effect)"
        );
        let r = call_tool(
            &mut s,
            4,
            "set_text",
            json!({"id": id, "text": "05551234567"}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r)
                .contains("written, but the field now holds \"05551234\" (8 chars, 11 asked"),
            "{r}"
        );
    });
}

#[test]
fn set_text_says_why_text_with_a_line_break_was_cut_and_that_it_was_sent() {
    local(async {
        let mut s = session("multiline");
        *s.field.borrow_mut() = Some(String::new());
        // A single-line field keeps the first line of what is written.
        s.sem
            .write
            .set(Some(|t| t.split('\n').next().unwrap_or("").to_string()));
        let id = focus_id(&mut s, 2).await;
        s.keys.borrow_mut().clear();
        let r = call_tool(
            &mut s,
            3,
            "set_text",
            json!({"id": id, "text": "Merhaba,\nyarın görüşelim."}),
        )
        .await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(
            text.starts_with(
                "Error executing tool set_text: written, but the field now holds \
                 \"Merhaba,\" (8 chars, 25 asked); it holds no line break: a single-line \
                 field takes none; not typed instead: text with a line break is never \
                 typed (Enter could submit it); sent: the field changed, look before \
                 retrying\n"
            ),
            "{r}"
        );
        assert!(!text.contains("maybe sent"), "{r}");
        // Not typed: nothing but the write went out.
        let keys = s.keys.borrow();
        assert!(!keys.iter().any(|k| k.starts_with("down")), "{keys:?}");
        assert_eq!(keys.iter().filter(|k| *k == "write").count(), 1);
    });
}

#[test]
fn set_text_waits_for_a_late_focus_then_clicks_the_field() {
    local(async {
        let mut s = session("late-focus");
        *s.sem.toolkit.borrow_mut() = "gecko".into();
        s.nodes.borrow_mut().insert(
            30,
            Info {
                states: vec!["editable"],
                ..fake_node("entry", "Telefon alanı", &[])
            },
        );
        s.focus.borrow_mut().children = vec![30];
        // The grab lands a few reads late: no click.
        s.sem.focus_late.set(3);
        let r = call_tool(
            &mut s,
            2,
            "set_text",
            json!({"app": "fake", "query": "Telefon alanı", "text": "0555"}),
        )
        .await;
        if cfg!(target_os = "linux") {
            assert!(reply_text(&r).contains("ok (verified"), "{r}");
            assert_eq!(s.field.borrow().as_deref(), Some("0555"));
            assert!(!s.keys.borrow().iter().any(|k| k.starts_with("click")));
        }
        // It never lands: a click on the field gives it the focus.
        *s.field.borrow_mut() = None;
        s.sem.click_focuses.set(true);
        let r = call_tool(
            &mut s,
            3,
            "set_text",
            json!({"app": "fake", "query": "Telefon alanı", "text": "0555 1"}),
        )
        .await;
        if cfg!(target_os = "linux") {
            assert!(reply_text(&r).contains("ok (verified"), "{r}");
            assert_eq!(s.field.borrow().as_deref(), Some("0555 1"));
            assert!(s.keys.borrow().iter().any(|k| k == "click left x1"));
        }
    });
}

#[test]
fn a_label_named_stands_for_its_field_where_a_field_is_needed() {
    local(async {
        let mut s = session("label-for");
        *s.field.borrow_mut() = Some(String::new());
        {
            let mut nodes = s.nodes.borrow_mut();
            // <label for="red">Red gerekçesi</label> beside the entry.
            nodes.insert(33, fake_node("label", "Red gerekçesi", &[]));
            nodes.insert(
                30,
                Info {
                    states: vec!["editable"],
                    ..fake_node("entry", "Not · reddederken zorunlu", &[])
                },
            );
        }
        s.focus.borrow_mut().children = vec![33, 30];
        s.sem
            .labels
            .borrow_mut()
            .insert(30, vec!["Red gerekçesi".into()]);
        let r = call_tool(
            &mut s,
            2,
            "set_text",
            json!({"app": "fake", "query": "Red gerekçesi", "text": "red"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.starts_with("[1] entry \"Not · reddederken zorunlu\""),
            "{r}"
        );
        assert!(
            text.contains("(labelled 'Red gerekçesi'): ok (verified"),
            "{r}"
        );
        assert_eq!(s.field.borrow().as_deref(), Some("red"));
        // Reads, and a role naming the label, keep the label.
        let r = call_tool(
            &mut s,
            3,
            "get_text",
            json!({"app": "fake", "query": "Red gerekçesi"}),
        )
        .await;
        assert!(reply_text(&r).contains("label \"Red gerekçesi\""), "{r}");
        let r = call_tool(
            &mut s,
            4,
            "focus",
            json!({"app": "fake", "query": "Red gerekçesi", "role": "label"}),
        )
        .await;
        assert!(!reply_text(&r).contains("(labelled"), "{r}");
    });
}

#[test]
fn set_text_finds_a_field_by_its_label_placeholder_or_description() {
    local(async {
        let mut s = session("labels");
        *s.field.borrow_mut() = Some(String::new());
        {
            let mut nodes = s.nodes.borrow_mut();
            let entry = |name: &str| Info {
                states: vec!["editable"],
                ..fake_node("entry", name, &[])
            };
            nodes.insert(30, entry("Not · reddederken zorunlu"));
            nodes.insert(31, entry("Sicil no"));
            nodes.insert(32, entry(""));
            nodes.insert(33, fake_node("label", "Telefon", &[]));
        }
        s.focus.borrow_mut().children = vec![30, 31, 32, 33];
        {
            let mut labels = s.sem.labels.borrow_mut();
            labels.insert(30, vec!["Red gerekçesi".into()]);
            labels.insert(31, vec!["Personelin sicil numarası".into()]);
            labels.insert(32, vec!["Telefon".into(), "05XX XXX XX XX".into()]);
        }
        let r = call_tool(
            &mut s,
            2,
            "set_text",
            json!({"app": "fake", "query": "Red gerekçesi", "text": "red"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(text.contains("entry \"Not · reddederken zorunlu\""), "{r}");
        assert!(
            text.contains("(labelled 'Red gerekçesi'): ok (verified"),
            "{r}"
        );
        // A placeholder, with a role; the label element itself is no
        // field, and its name does not win over the entry's label.
        let r = call_tool(
            &mut s,
            3,
            "get_text",
            json!({"app": "fake", "query": "05xx xxx", "role": "textbox"}),
        )
        .await;
        assert!(
            reply_text(&r).contains("(labelled '05XX XXX XX XX')"),
            "{r}"
        );
        // Words in any order, without accents.
        let r = call_tool(
            &mut s,
            4,
            "get_text",
            json!({"app": "fake", "query": "sicil personelin"}),
        )
        .await;
        assert!(reply_text(&r).contains("entry \"Sicil no\""), "{r}");
        // A name match still comes first; a miss still says so.
        let r = call_tool(
            &mut s,
            5,
            "get_text",
            json!({"app": "fake", "query": "Telefon"}),
        )
        .await;
        assert!(reply_text(&r).contains("label \"Telefon\""), "{r}");
        let r = call_tool(
            &mut s,
            6,
            "get_text",
            json!({"app": "fake", "query": "Adres"}),
        )
        .await;
        assert!(
            reply_text(&r).contains("no visible element in 'fake' matches 'Adres'"),
            "{r}"
        );
    });
}
