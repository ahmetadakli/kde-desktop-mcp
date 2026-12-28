//! Picking an element: ties, synonyms, misses.

use serde_json::json;

use crate::backend::{Cache, Info};
use crate::server::locate::{AMBIGUOUS_SHOWN, frame_in};
use crate::server::tests::fake::{FAKE_FOCUS, fake_node};
use crate::server::tests::support::{
    Session, call_tool, error_text, fake_frame, fake_mail, is_error, local, reply_text, session,
};

#[test]
fn find_takes_a_role_without_a_query() {
    local(async {
        let mut s = session("find-role");
        let r = call_tool(
            &mut s,
            2,
            "find",
            json!({"app": "fake", "role": "push button"}),
        )
        .await;
        assert!(reply_text(&r).contains("push button \"OK\""), "{r}");
        let r = call_tool(&mut s, 3, "find", json!({"app": "fake"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("(or pass `role`)"), "{r}");
    });
}

#[test]
fn no_matches_and_failures_say_what_is_on_screen() {
    local(async {
        let mut s = session("where");
        let r = call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "zzz"})).await;
        let text = reply_text(&r);
        assert!(text.starts_with("no matches\nnow: "), "{text}");
        assert!(text.contains("focus: [1] push button \"OK\""), "{text}");
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "zzz"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("\nnow: "), "{r}");
        // Not for the allowlist: that is the user's setup, not the screen.
        let r = call_tool(&mut s, 4, "find", json!({"app": "nope", "query": "x"})).await;
        assert!(!reply_text(&r).contains("\nnow: "), "{r}");
    });
}

#[test]
fn a_missed_query_offers_the_closest_names_with_ids() {
    local(async {
        let mut s = session("closest");
        let r = call_tool(&mut s, 2, "find", json!({"app": "fake", "query": "okk"})).await;
        let text = reply_text(&r);
        assert!(text.starts_with("no matches; closest:\n["), "{r}");
        assert!(text.contains("push button \"OK\""), "{r}");
        let r = call_tool(&mut s, 3, "find", json!({"app": "fake", "query": "zzz"})).await;
        assert!(reply_text(&r).starts_with("no matches\nnow: "), "{r}");
        // A tool given `query` fails, naming the candidates.
        let r = call_tool(
            &mut s,
            4,
            "get_text",
            json!({"app": "fake", "query": "okk"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("matches 'okk'; closest:\n[") && text.contains("\"OK\""),
            "{r}"
        );
    });
}

#[test]
fn a_browser_page_button_is_picked_over_the_chrome_and_the_reply_says_so() {
    local(async {
        let mut s = session("chrome");
        // A tab's close button in the tab strip, and the page's.
        fake_frame(&s, true, &[50, 51]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(50, fake_node("page tab list", "", &[52]));
            n.insert(51, fake_node("document web", "Ödeme", &[53]));
            n.insert(52, fake_node("push button", "Kapat", &[]));
            n.insert(53, fake_node("push button", "Kapat", &[]));
        }
        let q = json!({"app": "fake", "query": "Kapat", "role": "push button"});
        let r = call_tool(&mut s, 2, "act", q).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r)
                .starts_with("[1] push button \"Kapat\" (picked over 1 browser-chrome match):"),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 53");
    });
}

#[test]
fn firefoxs_own_close_button_is_not_picked_over_the_pages() {
    local(async {
        let mut s = session("own-close");
        // Firefox's title bar buttons beside its tabs, and the page's
        // icon button "close Kapat": only partly the query.
        fake_frame(&s, true, &[50, 51]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(50, fake_node("tool bar", "", &[54, 55, 56, 57]));
            n.insert(54, fake_node("page tab list", "", &[]));
            n.insert(55, fake_node("push button", "Simge durumuna küçült", &[]));
            n.insert(56, fake_node("push button", "Ekranı kapla", &[]));
            n.insert(57, fake_node("push button", "Kapat", &[]));
            n.insert(51, fake_node("document web", "Sohbet", &[53]));
            n.insert(53, fake_node("push button", "close Kapat", &[]));
        }
        let q = json!({"app": "fake", "query": "Kapat"});
        let r = call_tool(&mut s, 2, "act", q).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).starts_with(
                "[1] push button \"close Kapat\" (picked over 1 browser-chrome match):"
            ),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 53");
        // find lists the page's first.
        let q = json!({"app": "fake", "query": "Kapat"});
        let r = call_tool(&mut s, 3, "find", q).await;
        let text = reply_text(&r);
        let page = text.find("close Kapat").unwrap_or_else(|| panic!("{text}"));
        let own = text.find("\"Kapat\"").unwrap_or_else(|| panic!("{text}"));
        assert!(page < own, "{text}");
    });
}

#[test]
fn a_click_in_a_background_window_names_the_window_to_pass() {
    local(async {
        let mut s = session("background");
        fake_frame(&s, true, &[40]);
        s.nodes
            .borrow_mut()
            .insert(40, fake_node("push button", "Kaydet", &[]));
        s.background.set(true);
        let q = json!({"app": "fake", "query": "Kaydet"});
        // The way up to the window is not known: the plain refusal.
        let r = call_tool(&mut s, 2, "click", q.clone()).await;
        assert_eq!(
            error_text(&r).lines().next().unwrap(),
            "element's window is not active; call activate_window first; nothing sent"
        );
        s.shown.parents.borrow_mut().insert(40, FAKE_FOCUS);
        let r = call_tool(&mut s, 3, "click", q).await;
        assert_eq!(
            error_text(&r).lines().next().unwrap(),
            "element's window 'notes.txt — Fake' is not active; pass \
             window='notes.txt — Fake' or use act; nothing sent"
        );
        // By id too, and nothing was clicked.
        let r = call_tool(&mut s, 4, "click", json!({"id": 1})).await;
        assert!(
            error_text(&r).starts_with("element's window 'notes.txt — Fake' is not active"),
            "{r}"
        );
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
    });
}

#[test]
fn an_ambiguous_query_is_refused_by_input_tools_with_the_candidates() {
    local(async {
        let mut s = session("ambiguous");
        fake_frame(&s, true, &[40, 41, 42]);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("push button", "Delete", &[]));
            n.insert(41, fake_node("push button", "Delete", &[]));
            // Only shows the name: a button of the name beats it.
            let mut label = fake_node("label", "Delete", &[]);
            label.actions.clear();
            n.insert(42, label);
        }
        let q = json!({"app": "fake", "query": "Delete"});
        let r = call_tool(&mut s, 2, "act", q.clone()).await;
        // The read has no action names (as on Linux): the lines have
        // them read, so a button does not say `actions=none`.
        assert_eq!(
            error_text(&r),
            "ambiguous: 2 elements in 'fake' match 'Delete'; nothing sent. pass one id:\n\
             [1] push button \"Delete\" at 0,0\n\
             [2] push button \"Delete\" at 0,0"
        );
        let mut call = 3;
        for tool in ["click", "focus", "scroll"] {
            let r = call_tool(&mut s, call, tool, q.clone()).await;
            assert!(error_text(&r).starts_with("ambiguous: 2 elements"), "{r}");
            call += 1;
        }
        let r = call_tool(
            &mut s,
            call,
            "set_text",
            json!({"app": "fake", "query": "Delete", "text": "x"}),
        )
        .await;
        assert!(error_text(&r).starts_with("ambiguous: 2 elements"), "{r}");
        // Nothing was sent.
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // A read takes the first and says so.
        let r = call_tool(&mut s, 10, "get_text", q.clone()).await;
        assert!(
            reply_text(&r).starts_with("[1] push button \"Delete\" (first of 2 matches):"),
            "{r}"
        );
        // The id from the list acts.
        let r = call_tool(&mut s, 11, "act", json!({"id": 2})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 41");
        // One of them has no on-screen area: the other is the target.
        s.no_area.borrow_mut().push(41);
        let r = call_tool(&mut s, 12, "act", q.clone()).await;
        assert!(
            reply_text(&r).starts_with("[1] push button \"Delete\""),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 40");
        // The same with the app's window behind the terminal, where a
        // centre is not measured (KDE, Hyprland): the size still counts.
        s.background.set(true);
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 13, "act", q.clone()).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 40");
        // Both with an area there: refused, without positions.
        s.no_area.borrow_mut().clear();
        let r = call_tool(&mut s, 14, "act", q.clone()).await;
        assert_eq!(
            error_text(&r),
            "ambiguous: 2 elements in 'fake' match 'Delete'; nothing sent. pass one id:\n\
             [1] push button \"Delete\"\n\
             [2] push button \"Delete\""
        );
        s.background.set(false);
        // With `role` and more candidates than are listed.
        let kids: Vec<u32> = (100..110).collect();
        fake_frame(&s, true, &kids);
        for k in &kids {
            s.nodes
                .borrow_mut()
                .insert(*k, fake_node("push button", "Delete", &[]));
        }
        let r = call_tool(
            &mut s,
            15,
            "act",
            json!({"app": "fake", "query": "Delete", "role": "push button"}),
        )
        .await;
        let text = error_text(&r);
        assert!(
            text.starts_with("ambiguous: 10 elements in 'fake' match 'Delete' with role 'push button'; nothing sent. pass one id:\n"),
            "{text}"
        );
        assert_eq!(text.lines().count(), 1 + AMBIGUOUS_SHOWN + 1, "{text}");
        assert!(text.ends_with("\n… 4 more"), "{text}");
        // No "now:" context line: the candidates say where they are.
        assert!(!text.contains("\nnow: "), "{text}");
    });
}

#[test]
fn the_window_argument_and_the_active_window_break_a_tie_between_windows() {
    local(async {
        let mut s = session("ambiguous-windows");
        fake_frame(&s, false, &[40]);
        s.more_windows.borrow_mut().push(50);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("push button", "Save", &[]));
            let mut todo = fake_node("frame", "todo.txt — Fake", &[51]);
            todo.states = vec!["active"];
            n.insert(50, todo);
            n.insert(51, fake_node("push button", "Save", &[]));
        }
        let q = json!({"app": "fake", "query": "Save"});
        let r = call_tool(&mut s, 2, "act", q.clone()).await;
        assert!(
            reply_text(&r).starts_with("[1] push button \"Save\""),
            "{r}"
        );
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 51");
        // Neither window active (a terminal in front): refused, with the
        // windows.
        s.nodes.borrow_mut().get_mut(&50).unwrap().states.clear();
        let r = call_tool(&mut s, 3, "act", q.clone()).await;
        let text = error_text(&r);
        assert!(
            text.contains("pass one id, or window= its title:"),
            "{text}"
        );
        assert!(
            text.contains("\"Save\" at 0,0 in 'notes.txt — Fake'\n"),
            "{text}"
        );
        assert!(text.ends_with("in 'todo.txt — Fake'"), "{text}");
        // The window argument names it.
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"app": "fake", "query": "Save", "window": "todo"}),
        )
        .await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 51");
        // The named window beats one still marked ACTIVE (the toolkit
        // not yet caught up with `window` bringing todo to the front).
        fake_frame(&s, true, &[40]);
        s.keys.borrow_mut().clear();
        let r = call_tool(
            &mut s,
            5,
            "act",
            json!({"app": "fake", "query": "Save", "window": "todo"}),
        )
        .await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 51");
    });
}

#[test]
fn a_dialog_breaks_a_tie_with_its_parent_window() {
    local(async {
        let mut s = session("ambiguous-dialog");
        fake_frame(&s, false, &[40]);
        s.more_windows.borrow_mut().push(60);
        {
            let mut n = s.nodes.borrow_mut();
            n.insert(40, fake_node("push button", "OK", &[]));
            n.insert(60, fake_node("dialog", "Save — Fake", &[61]));
            n.insert(61, fake_node("push button", "OK", &[]));
            n.insert(70, fake_node("dialog", "Overwrite? — Fake", &[71]));
            n.insert(71, fake_node("push button", "OK", &[]));
        }
        let q = json!({"app": "fake", "query": "OK"});
        let r = call_tool(&mut s, 2, "click", q.clone()).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        let r = call_tool(&mut s, 3, "act", q.clone()).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 61");
        // Stacked dialogs: the one opened last.
        s.more_windows.borrow_mut().push(70);
        let r = call_tool(&mut s, 4, "act", q.clone()).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow().last().unwrap(), "action 0 on 71");
    });
}

#[test]
fn frame_in_finds_the_window_from_the_nodes_read() {
    let mut cache: Cache<u32> = Cache::new();
    let node = |role: &str, kids: &[u32]| Info {
        role: role.into(),
        children: kids.to_vec(),
        ..Info::default()
    };
    cache.insert(1, node("frame", &[2]));
    cache.insert(2, node("panel", &[3, 4]));
    cache.insert(3, node("dialog", &[5]));
    cache.insert(5, node("push button", &[]));
    cache.insert(4, node("push button", &[]));
    assert_eq!(frame_in(&cache, &5), Some(3));
    assert_eq!(frame_in(&cache, &4), Some(1));
    assert_eq!(frame_in(&cache, &1), Some(1));
    assert_eq!(frame_in(&cache, &9), None);
    // A top-level that is no frame (a plain Qt widget: "filler") is
    // the window when the walk reaches the application.
    let mut app: Cache<u32> = Cache::new();
    app.insert(10, node("application", &[11, 12]));
    app.insert(11, node("filler", &[13]));
    app.insert(12, node("filler", &[14]));
    app.insert(13, node("push button", &[]));
    app.insert(14, node("label", &[]));
    assert_eq!(frame_in(&app, &13), Some(11));
    assert_eq!(frame_in(&app, &14), Some(12));
    // Listed by two parents: not known for sure.
    cache.insert(6, node("panel", &[4]));
    assert_eq!(frame_in(&cache, &4), None);
    // A cycle ends.
    cache.insert(7, node("panel", &[8]));
    cache.insert(8, node("panel", &[7]));
    assert_eq!(frame_in(&cache, &8), None);
    // A button in a web page's modal (role dialog under the page): the
    // browser's frame, whose ACTIVE state counts, not the modal's.
    cache.insert(10, node("frame", &[11]));
    cache.insert(11, node("internal frame", &[12]));
    cache.insert(12, node("document web", &[13]));
    cache.insert(13, node("section", &[14]));
    cache.insert(14, node("dialog", &[15]));
    cache.insert(15, node("push button", &[]));
    assert_eq!(frame_in(&cache, &15), Some(10));
    assert_eq!(frame_in(&cache, &14), Some(10));
}

#[test]
fn a_role_that_names_nothing_matches_through_its_synonyms() {
    local(async {
        let mut s = session("role-synonyms");
        fake_mail(&s);
        let r = call_tool(
            &mut s,
            2,
            "find",
            json!({"app": "fake", "query": "invoice", "role": "row"}),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "role 'row' matched as 'table row':\n[1] table row \"Invoice March\" actions=Press",
            "{r}"
        );
        // The role as given wins: no note.
        let r = call_tool(
            &mut s,
            3,
            "find",
            json!({"app": "fake", "query": "invoice", "role": "Table Cell"}),
        )
        .await;
        assert_eq!(
            reply_text(&r),
            "[2] table cell \"Invoice March\" actions=Press",
            "{r}"
        );
        let r = call_tool(
            &mut s,
            4,
            "act",
            json!({"app": "fake", "query": "invoice", "role": "gridcell"}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with(
                "[2] table cell \"Invoice March\" actions=Press (role 'gridcell' matched as 'table cell'): Press -> ok"
            ),
            "{r}"
        );
        let r = call_tool(
            &mut s,
            5,
            "wait_for",
            json!({"app": "fake", "query": "lunch", "role": "listitem", "timeout_ms": 200}),
        )
        .await;
        assert!(
            reply_text(&r).ends_with(
                "[3] table row \"Lunch\" actions=Press (role 'listitem' matched as 'table row')"
            ),
            "{r}"
        );
        // A role nothing of the query has: the roles it has instead.
        let r = call_tool(
            &mut s,
            6,
            "find",
            json!({"app": "fake", "query": "archive", "role": "button"}),
        )
        .await;
        assert!(
            reply_text(&r).starts_with(
                "no matches with role 'button'; it matches elements of role 'link' \
                 (pass that role, or none):\n[4] link \"Archive\" actions=Press\n"
            ),
            "{r}"
        );
        let r = call_tool(
            &mut s,
            7,
            "act",
            json!({"app": "fake", "query": "archive", "role": "checkbox"}),
        )
        .await;
        assert!(
            reply_text(&r).contains(
                "no visible element in 'fake' matches 'archive' with role 'checkbox'; \
                 it matches elements of role 'link'"
            ),
            "{r}"
        );
    });
}

/// `fake_mail` plus elements scrolled out of view in its page, and a
/// visible link that shares a name with one of them.
fn fake_mail_below(s: &Session) {
    fake_mail(s);
    let hidden = |role: &str, name: &str| Info {
        showing: false,
        ..fake_node(role, name, &[])
    };
    let mut n = s.nodes.borrow_mut();
    n.insert(45, hidden("heading", "Issues"));
    n.insert(46, fake_node("link", "Issues", &[]));
    n.insert(47, hidden("push button", "Next page"));
    n.insert(48, hidden("link", "New issue"));
    n.insert(49, hidden("push button", "Delete"));
    n.insert(50, fake_node("toggle button", "Delete mode", &[]));
    n.get_mut(&40)
        .unwrap()
        .children
        .extend([45, 46, 47, 48, 49, 50]);
}

#[test]
fn a_miss_offers_the_role_scrolled_out_of_view_first() {
    local(async {
        let mut s = session("miss-offscreen-role");
        fake_mail_below(&s);
        // The heading asked for is below the fold; a visible link of
        // the same name is not offered instead.
        let r = call_tool(
            &mut s,
            2,
            "find",
            json!({"app": "fake", "query": "issues", "role": "heading"}),
        )
        .await;
        let t = reply_text(&r);
        assert!(
            t.starts_with(
                "no visible matches with role 'heading'\noff-screen, scrolled out of view \
                 (act and get_text work on them; act action=scroll_to before click):\n"
            ),
            "{r}"
        );
        assert!(t.contains("heading \"Issues\""), "{r}");
        assert!(!t.contains("link"), "{r}");
        // Its synonyms off-screen too, said as such.
        let r = call_tool(
            &mut s,
            3,
            "find",
            json!({"app": "fake", "query": "next page", "role": "button"}),
        )
        .await;
        let t = reply_text(&r);
        assert!(
            t.contains("off-screen, scrolled out of view (role 'button' matched as 'push button')"),
            "{r}"
        );
        assert!(t.contains("push button \"Next page\""), "{r}");
        // Neither visible nor off-screen in that role: off-screen ones
        // of another role, with it.
        let r = call_tool(
            &mut s,
            4,
            "find",
            json!({"app": "fake", "query": "new issue", "role": "button"}),
        )
        .await;
        let t = reply_text(&r);
        assert!(
            t.starts_with(
                "no visible matches with role 'button'\noff-screen, scrolled out of view, \
                 of role 'link' (pass that role, or none; act action=scroll_to before click):\n"
            ),
            "{r}"
        );
        assert!(t.contains("link \"New issue\""), "{r}");
        // An input tool's miss offers the same.
        let r = call_tool(
            &mut s,
            5,
            "act",
            json!({"app": "fake", "query": "issues", "role": "heading"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        let t = reply_text(&r);
        assert!(t.contains("off-screen, scrolled out of view"), "{r}");
        assert!(t.contains("heading \"Issues\""), "{r}");
    });
}

#[test]
fn a_synonym_never_stands_in_for_the_role_scrolled_out_of_view() {
    local(async {
        let mut s = session("synonym-offscreen");
        fake_mail_below(&s);
        let before = s.keys.borrow().len();
        // The push button is below the fold; the visible toggle button
        // only matches through the synonyms: not pressed.
        let r = call_tool(
            &mut s,
            2,
            "act",
            json!({"app": "fake", "query": "Delete", "role": "push button"}),
        )
        .await;
        assert!(is_error(&r), "{r}");
        let t = reply_text(&r);
        assert!(
            t.contains(
                "no visible element in 'fake' matches 'Delete' with role 'push button'\n\
                 off-screen, scrolled out of view"
            ),
            "{r}"
        );
        assert!(t.contains("push button \"Delete\""), "{r}");
        assert_eq!(s.keys.borrow().len(), before, "nothing sent");
        // Without the push button anywhere, the synonym serves.
        s.nodes.borrow_mut().remove(&49);
        let r = call_tool(
            &mut s,
            3,
            "act",
            json!({"app": "fake", "query": "Delete", "role": "push button"}),
        )
        .await;
        assert!(
            reply_text(&r).contains("(role 'push button' matched as 'toggle button')"),
            "{r}"
        );
    });
}
