//! Element ids: reuse and staleness.

use serde_json::json;

use crate::backend::Info;
use crate::server::refs::name_is_stable;
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{
    actions_run, call_tool, error_text, fake_frame, focus_id, local, printed_ids, reply_text,
    session,
};

#[test]
fn a_name_that_could_not_be_read_does_not_make_an_id_stale() {
    local(async {
        let mut s = session("stale-unread");
        let id = focus_id(&mut s, 2).await;
        // The app is busy: its name read times out, which used to read
        // as "" and so as renamed.
        s.reads.unreadable_name.set(true);
        let r = call_tool(&mut s, 3, "act", json!({"id": id})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).starts_with("Press -> ok"), "{r}");
        // The role still tells another element.
        s.focus.borrow_mut().role = "check box".into();
        let r = call_tool(&mut s, 4, "act", json!({"id": id})).await;
        assert!(reply_text(&r).contains(": stale id"), "{r}");
        // Read again, a name read as empty is a change.
        s.focus.borrow_mut().role = "push button".into();
        s.reads.unreadable_name.set(false);
        s.focus.borrow_mut().name = String::new();
        let r = call_tool(&mut s, 5, "act", json!({"id": id})).await;
        assert!(reply_text(&r).contains(": stale id"), "{r}");
    });
}

#[test]
fn a_renamed_or_changed_element_is_stale_and_not_acted_on() {
    local(async {
        let mut s = session("stale");
        let id = focus_id(&mut s, 2).await;
        s.focus.borrow_mut().name = "Cancel".into();
        let r = call_tool(&mut s, 3, "act", json!({"id": id})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert_eq!(
            reply_text(&r).lines().next().unwrap(),
            format!(
                "Error executing tool act: stale id {id} (was push button \"OK\", \
                 now push button \"Cancel\"); call tree/find again; nothing sent"
            )
        );
        assert!(reply_text(&r).contains("\nnow: "), "{r}");
        // Reads and pointer tools check too.
        for (n, tool) in [(4, "get_text"), (5, "click"), (6, "focus")] {
            let r = call_tool(&mut s, n, tool, json!({"id": id})).await;
            assert!(reply_text(&r).contains(": stale id"), "{tool}: {r}");
        }
        // Same name, other role: a reused object path.
        s.focus.borrow_mut().name = "OK".into();
        s.focus.borrow_mut().role = "check box".into();
        let r = call_tool(&mut s, 7, "act", json!({"id": id})).await;
        assert!(reply_text(&r).contains("now check box \"OK\""), "{r}");
        // Gone: the backend no longer knows the object.
        *s.focus.borrow_mut() = Info::default();
        let r = call_tool(&mut s, 8, "act", json!({"id": id})).await;
        assert!(reply_text(&r).contains("now gone"), "{r}");
        assert_eq!(actions_run(&s), 0);
        assert!(!s.keys.borrow().iter().any(|k| k.contains("move")));
    });
}

#[test]
fn names_that_follow_content_are_not_compared() {
    local(async {
        let mut s = session("volatile");
        *s.focus.borrow_mut() = Info {
            role: "entry".into(),
            name: "Search".into(),
            actions: vec!["Activate".into()],
            ..Info::default()
        };
        let entry = focus_id(&mut s, 2).await;
        s.focus.borrow_mut().name = "Search: rust".into();
        let r = call_tool(&mut s, 3, "act", json!({"id": entry})).await;
        assert_eq!(
            reply_text(&r),
            "Activate -> ok; effect: no visible change",
            "{r}"
        );
        // An unnamed element may gain a name; its role still counts.
        *s.focus.borrow_mut() = Info {
            role: "push button".into(),
            actions: vec!["Press".into()],
            ..Info::default()
        };
        let unnamed = focus_id(&mut s, 4).await;
        s.focus.borrow_mut().name = "Play".into();
        let r = call_tool(&mut s, 5, "act", json!({"id": unnamed})).await;
        assert_eq!(
            reply_text(&r),
            "Press -> ok; effect: no visible change",
            "{r}"
        );
        assert_eq!(actions_run(&s), 2);
    });
}

#[test]
fn stable_names_exclude_editable_and_titled_roles() {
    let info = |role: &str, name: &str, states: Vec<&'static str>| Info::<u32> {
        role: role.into(),
        name: name.into(),
        states,
        ..Info::default()
    };
    assert!(name_is_stable(&info("push button", "OK", vec![])));
    assert!(name_is_stable(&info("list item", "a.txt", vec![])));
    assert!(!name_is_stable(&info("push button", "", vec![])));
    assert!(!name_is_stable(&info("frame", "Untitled - Kate", vec![])));
    assert!(!name_is_stable(&info("page tab", "Loading…", vec![])));
    assert!(!name_is_stable(&info("section", "x", vec!["editable"])));
}

#[test]
fn reading_an_element_again_keeps_its_id_until_it_changes() {
    local(async {
        let mut s = session("stable-ids");
        let find = json!({"app": "fake", "query": "OK"});
        let first = printed_ids(reply_text(
            &call_tool(&mut s, 2, "find", find.clone()).await,
        ));
        let again = printed_ids(reply_text(&call_tool(&mut s, 3, "find", find).await));
        assert_eq!(first.len(), 1);
        assert_eq!(first, again);
        assert_eq!(focus_id(&mut s, 4).await, first[0]);
        // Renamed: a new id, and the old one stays stale.
        s.focus.borrow_mut().name = "Cancel".into();
        let r = call_tool(&mut s, 5, "find", json!({"app": "fake", "query": "Cancel"})).await;
        let renamed = printed_ids(reply_text(&r));
        assert_ne!(renamed, first, "{r}");
        let r = call_tool(&mut s, 6, "act", json!({"id": first[0]})).await;
        assert!(reply_text(&r).contains(": stale id"), "{r}");
        let r = call_tool(&mut s, 7, "act", json!({"id": renamed[0]})).await;
        assert_eq!(
            reply_text(&r),
            "Press -> ok; effect: no visible change",
            "{r}"
        );
        // A volatile name may change and keep the id.
        *s.focus.borrow_mut() = Info {
            role: "entry".into(),
            name: "Search".into(),
            showing: true,
            ..Info::default()
        };
        let entry = focus_id(&mut s, 8).await;
        s.focus.borrow_mut().name = "Search: rust".into();
        assert_eq!(focus_id(&mut s, 9).await, entry);
    });
}

#[test]
fn a_stale_id_lists_elements_of_its_role_and_name_without_acting() {
    local(async {
        let mut s = session("stale-same");
        fake_frame(&s, true, &[40]);
        s.nodes
            .borrow_mut()
            .insert(40, fake_node("push button", "Gönder", &[]));
        let r = call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "Gönder"})).await;
        assert!(
            reply_text(&r).starts_with("[1] push button \"Gönder\""),
            "{r}"
        );
        // The page re-rendered: the button is a new object.
        fake_frame(&s, true, &[41, 42]);
        {
            let mut n = s.nodes.borrow_mut();
            n.remove(&40);
            n.insert(41, fake_node("push button", "Gönder", &[]));
            // Other role or name: not offered.
            n.insert(42, fake_node("link", "Gönder", &[]));
        }
        let r = call_tool(&mut s, 3, "act", json!({"id": 1})).await;
        let text = error_text(&r);
        assert!(
            text.starts_with(
                "stale id 1 (was push button \"Gönder\", now gone or not answering); \
                 not acted on. visible now with its role and name (pass one id):\n\
                 [2] push button \"Gönder\""
            ),
            "{text}"
        );
        assert!(!text.contains("link"), "{text}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // None left of its role and name: call tree/find again.
        s.nodes.borrow_mut().remove(&41);
        let r = call_tool(&mut s, 4, "act", json!({"id": 1})).await;
        assert_eq!(
            error_text(&r).lines().next().unwrap(),
            "stale id 1 (was push button \"Gönder\", now gone or not answering); \
             call tree/find again; nothing sent"
        );
    });
}
