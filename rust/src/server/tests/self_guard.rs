//! No input to the agent's own terminal or window.

use serde_json::json;

use crate::server::tests::support::{
    Session, actions_run, agent_in_konsole, call_tool, konsole_tab, local, reply_text, session,
    set_allow,
};
use crate::server::tools::activate_window::terminal_query;
use crate::{backend, selfguard};

#[test]
fn a_terminal_tab_comes_to_the_front_by_its_command_or_directory() {
    local(async {
        let mut s = session("term-tab");
        set_allow("term-tab", "fake\nkonsole\n");
        agent_in_konsole(&s);
        konsole_tab(&s, "pts/0");
        let term = |tty: &str, command: &str| backend::Terminal {
            tty: tty.into(),
            command: command.into(),
            cwd: "~/kde-desktop-mcp".into(),
        };
        *s.terms.borrow_mut() = vec![term("pts/0", "claude"), term("pts/5", "cargo test")];
        let tabs = |s: &Session| -> Vec<String> {
            s.keys
                .borrow()
                .iter()
                .filter(|k| k.starts_with("tab "))
                .cloned()
                .collect()
        };
        // activate_window switches Konsole to that tab.
        let r = call_tool(&mut s, 2, "activate_window", json!({"terminal": "CARGO"})).await;
        assert_eq!(
            reply_text(&r),
            "active app now: konsole; tab pts/5: cargo test in ~/kde-desktop-mcp",
            "{r}"
        );
        assert_eq!(tabs(&s), vec!["tab pts/5"]);
        assert!(
            s.keys
                .borrow()
                .contains(&"activate ~ : bash — Konsole".to_string())
        );
        // A tab shown already is not switched to again.
        call_tool(&mut s, 3, "activate_window", json!({"terminal": "cargo"})).await;
        assert_eq!(tabs(&s).len(), 1);
        // An input tool's window "terminal:<what>": both tabs are in the
        // directory, the agent's own is passed over.
        konsole_tab(&s, "pts/0");
        *s.field.borrow_mut() = Some(String::new());
        let args = json!({"text": "make\n", "window": "terminal:kde-desktop-mcp"});
        let r = call_tool(&mut s, 4, "type_text", args).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).starts_with(
                "activated '~ : bash — Konsole', tab pts/5: cargo test in ~/kde-desktop-mcp; typed"
            ),
            "{r}"
        );
        assert_eq!(s.field.borrow().as_deref(), Some("make"));
        assert_eq!(tabs(&s), vec!["tab pts/5", "tab pts/5"]);
        // Input never switches to the agent's own tab.
        konsole_tab(&s, "pts/5");
        s.keys.borrow_mut().clear();
        let r = call_tool(
            &mut s,
            5,
            "key",
            json!({"combo": "a", "window": "terminal:claude"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("only the agent's own terminal tab (pts/0) runs or is in 'claude'"),
            "{text}"
        );
        assert!(text.contains("nothing sent"), "{text}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // activate_window alone may show it: no input goes there.
        let r = call_tool(&mut s, 6, "activate_window", json!({"terminal": "claude"})).await;
        assert!(
            reply_text(&r).ends_with("tab pts/0: claude in ~/kde-desktop-mcp"),
            "{r}"
        );
        // A terminal that cannot switch tabs: no input to whichever tab
        // shows when the window has others.
        s.views.borrow_mut().get_mut(&100).unwrap().tabs = None;
        let r = call_tool(
            &mut s,
            7,
            "key",
            json!({"combo": "a", "window": "terminal:cargo"}),
        )
        .await;
        assert!(
            reply_text(&r).contains("konsole cannot bring tab pts/5 to the front"),
            "{r}"
        );
        let r = call_tool(&mut s, 8, "activate_window", json!({"terminal": "cargo"})).await;
        assert!(reply_text(&r).contains("another tab may show"), "{r}");
        // Several Konsole windows: the one holding the tab is the one
        // whose tab in front has that title; input only when that is
        // clear.
        konsole_tab(&s, "pts/0");
        s.keys.borrow_mut().clear();
        *s.tab_front.borrow_mut() = "~ : bash".into();
        let r = call_tool(
            &mut s,
            10,
            "key",
            json!({"combo": "a", "window": "terminal:cargo"}),
        )
        .await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(tabs(&s), vec!["tab pts/5"]);
        konsole_tab(&s, "pts/0");
        s.keys.borrow_mut().clear();
        *s.tab_front.borrow_mut() = "~ : fish".into();
        let r = call_tool(
            &mut s,
            11,
            "key",
            json!({"combo": "a", "window": "terminal:cargo"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("konsole has several windows and which one holds tab pts/5"),
            "{text}"
        );
        assert!(text.contains("nothing sent"), "{text}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        let r = call_tool(&mut s, 12, "activate_window", json!({"terminal": "cargo"})).await;
        assert!(
            reply_text(&r).contains("may not be the one in front"),
            "{r}"
        );
        *s.tab_front.borrow_mut() = String::new();
        let r = call_tool(&mut s, 9, "activate_window", json!({"terminal": "zzz"})).await;
        assert!(
            reply_text(&r).contains("no terminal of an allowed app runs or is in 'zzz'"),
            "{r}"
        );
        assert_eq!(terminal_query("Terminal: pytest"), Some("pytest"));
        assert_eq!(terminal_query("notes.txt — Fake"), None);
    })
}

#[test]
fn input_never_goes_to_the_agents_own_terminal_tab() {
    local(async {
        let mut s = session("self-tab");
        set_allow("self-tab", "fake\nkonsole\n");
        agent_in_konsole(&s);
        konsole_tab(&s, "pts/0");
        *s.field.borrow_mut() = Some(String::new());
        let args = json!({"text": "sudo parted -s /dev/sda mklabel gpt\n", "window": "konsole"});
        let r = call_tool(&mut s, 2, "type_text", args.clone()).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("is konsole's tab running this agent (pts/0)"),
            "{text}"
        );
        assert!(text.contains("nothing sent"), "{text}");
        assert!(text.contains("'self-client: allow'"), "{text}");
        assert_eq!(
            s.field.borrow().as_deref(),
            Some(""),
            "typed into the agent"
        );
        for (id, tool, a) in [
            (3, "key", json!({"combo": "enter"})),
            (4, "mouse", json!({"x": 5, "y": 5})),
            (5, "hold", json!({"key": "ctrl"})),
        ] {
            let r = call_tool(&mut s, id, tool, a).await;
            assert!(reply_text(&r).contains("running this agent"), "{tool}: {r}");
        }
        assert!(
            s.keys.borrow().iter().all(|k| k.starts_with("activate")),
            "{:?}",
            s.keys.borrow()
        );
        // A batch stops there as at a refusal: its on_fail is not run.
        let r = call_tool(
            &mut s,
            6,
            "batch",
            json!({"steps": [{"tool": "key", "args": {"combo": "a"},
                              "on_fail": [{"tool": "key", "args": {"combo": "b"}}]}]}),
        )
        .await;
        assert!(reply_text(&r).contains("running this agent"), "{r}");
        assert!(!s.keys.borrow().iter().any(|k| k.contains("down")), "{r}");
        // Reads still work in that tab.
        let r = call_tool(&mut s, 7, "screenshot", json!({})).await;
        assert!(!reply_text(&r).contains("running this agent"), "{r}");
        // The user's other tab (pts/5), where they type sudo on purpose.
        konsole_tab(&s, "pts/5");
        let r = call_tool(&mut s, 8, "type_text", args).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(
            s.field.borrow().as_deref(),
            Some("sudo parted -s /dev/sda mklabel gpt")
        );
        // With the tab unknown, refused only when every tab is the agent's.
        s.views.borrow_mut().insert(
            100,
            selfguard::TermView {
                ptys: vec!["pts/0".into()],
                ..Default::default()
            },
        );
        let r = call_tool(&mut s, 9, "key", json!({"combo": "a"})).await;
        assert!(
            reply_text(&r).contains("every terminal in it runs this agent"),
            "{r}"
        );
        // Unknown with other tabs too (kitty, Konsole not answering):
        // still refused, as the agent's tab may be the one in front.
        s.views.borrow_mut().insert(
            100,
            selfguard::TermView {
                ptys: vec!["pts/0".into(), "pts/5".into()],
                ..Default::default()
            },
        );
        s.keys.borrow_mut().clear();
        let r = call_tool(&mut s, 10, "key", json!({"combo": "a"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("one of whose terminals runs this agent"),
            "{text}"
        );
        assert!(text.contains("pass window=<title or app>"), "{text}");
        assert!(!s.keys.borrow().iter().any(|k| k.contains("down")));
    });
}

#[test]
fn the_pointer_never_lands_on_the_agents_tab_beside_the_window_in_front() {
    local(async {
        let mut s = session("self-point");
        // Konsole is not even on the allowlist: its window is still seen.
        agent_in_konsole(&s);
        konsole_tab(&s, "pts/0");
        s.frames.borrow_mut().insert(100, (0.0, 0.0, 500.0, 800.0));
        s.frames
            .borrow_mut()
            .insert(200, (500.0, 0.0, 500.0, 800.0));
        // A middle click over the agent's tab would paste into it.
        let r = call_tool(
            &mut s,
            2,
            "mouse",
            json!({"x": 100, "y": 100, "button": "middle"}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.contains("(100,100) is outside the window in front, over konsole's window"),
            "{text}"
        );
        assert!(text.contains("nothing sent"), "{text}");
        let r = call_tool(
            &mut s,
            3,
            "drag",
            json!({"from_x": 600, "from_y": 100, "to_x": 100, "to_y": 100}),
        )
        .await;
        assert!(reply_text(&r).contains("over konsole's window"), "{r}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // Inside the window in front, or with the user's tab shown, it
        // goes through.
        let r = call_tool(&mut s, 4, "mouse", json!({"x": 600, "y": 100})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        konsole_tab(&s, "pts/5");
        let r = call_tool(&mut s, 5, "mouse", json!({"x": 100, "y": 100})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
    });
}

#[test]
fn a_terminals_paste_entry_is_refused_while_it_holds_the_agent() {
    local(async {
        let mut s = session("self-paste");
        set_allow("self-paste", "fake\nkonsole\n");
        agent_in_konsole(&s);
        // The user's tab in front: Paste still goes to a session of
        // the window that runs the agent, Copy Input To to all of them.
        konsole_tab(&s, "pts/5");
        *s.focus_app.borrow_mut() = "konsole".into();
        s.focus.borrow_mut().name = "Paste".into();
        let r = call_tool(&mut s, 2, "act", json!({"app": "fake", "query": "Paste"})).await;
        assert!(
            reply_text(&r).contains("that entry of konsole sends input into its terminals"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
        // Its other entries stay usable.
        s.focus.borrow_mut().name = "New Tab".into();
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "New Tab"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
    });
}

/// Claude Code as a background job (2026-11-22): the server below
/// `claude daemon run` > bg-pty-host > bg-spare (pts/6); the user's
/// `claude` client, no ancestor, in Konsole's (pid 100) tab pts/0.
fn agent_under_daemon(s: &Session, shown: &str) {
    let mut me = selfguard::SelfClient::walk(60, |pid| match pid {
        60 => Some((61, "claude".into(), Some("pts/6".into()))),
        61 => Some((62, "claude".into(), None)),
        62 => Some((1, "claude".into(), None)),
        _ => None,
    });
    me.mark_daemon(true, |pid| {
        let line = match pid {
            60 => "claude bg-spare --bg-spare /tmp/a.claim.sock",
            61 => "claude bg-pty-host --bg-pty-host /tmp/a.pty.sock",
            _ => "claude daemon run",
        };
        Some(("/v/claude/versions/2.1.330".into(), vec![line.into()]))
    });
    *s.client.borrow_mut() = me;
    s.views.borrow_mut().insert(
        100,
        selfguard::TermView {
            ptys: vec!["pts/0".into(), "pts/5".into()],
            shown: Some(shown.into()),
            tabs: Some(vec!["pts/0".into(), "pts/5".into()]),
            clients: vec!["pts/0".into()],
            name: "konsole".into(),
        },
    );
}

#[test]
fn under_a_daemon_no_tab_running_its_client_gets_input() {
    local(async {
        let mut s = session("self-daemon");
        set_allow("self-daemon", "fake\nkonsole\n");
        agent_under_daemon(&s, "pts/0");
        *s.active.borrow_mut() = ("konsole".into(), "~ : claude — Konsole".into());
        let r = call_tool(&mut s, 2, "key", json!({"combo": "shift"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("is konsole's tab running an interactive client (pts/0)"),
            "{text}"
        );
        assert!(text.contains("nothing sent"), "{text}");
        assert!(!s.keys.borrow().iter().any(|k| k.contains("down")));
        let r = call_tool(&mut s, 3, "doctor", json!({})).await;
        let text = reply_text(&r);
        assert!(
            text.contains(
                "client: claude (62) > claude (61) > claude (60) on pts/6; it runs under \
                 a background daemon"
            ),
            "{text}"
        );
        assert!(
            text.contains("client tabs: claude UI on pts/0 in konsole (100)"),
            "{text}"
        );
        // Reads work; the user's other tab takes input.
        let r = call_tool(&mut s, 4, "screenshot", json!({})).await;
        assert!(!reply_text(&r).contains("interactive client"), "{r}");
        agent_under_daemon(&s, "pts/5");
        let r = call_tool(&mut s, 5, "key", json!({"combo": "shift"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        // The opt-out lets it through.
        agent_under_daemon(&s, "pts/0");
        set_allow("self-daemon", "fake\nkonsole\nself-client: allow\n");
        let r = call_tool(&mut s, 6, "key", json!({"combo": "a"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
    });
}

#[test]
fn the_user_can_let_input_reach_the_agents_client() {
    local(async {
        let mut s = session("self-allow");
        set_allow("self-allow", "fake\nkonsole\nself-client: allow\n");
        agent_in_konsole(&s);
        konsole_tab(&s, "pts/0");
        *s.active.borrow_mut() = ("konsole".into(), "~ : bash — Konsole".into());
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(s.keys.borrow().contains(&"down a".to_string()));
        let r = call_tool(&mut s, 3, "doctor", json!({})).await;
        assert!(
            reply_text(&r).contains(
                "[ok] self-client guard: off ('self-client: allow' in the allowlist): \
                 input may reach the agent's own client, konsole (100) > fish (50) > \
                 claude (60) on pts/0"
            ),
            "{r}"
        );
    });
}

#[test]
fn the_client_window_and_its_elements_get_no_input() {
    local(async {
        let mut s = session("self-window");
        // The server runs under the Fake app of "notes.txt — Fake"
        // (pid 200), as under Claude Desktop.
        *s.client.borrow_mut() = selfguard::SelfClient::walk(300, |pid| match pid {
            300 => Some((200, "disclaimer".into(), None)),
            200 => Some((1, "fake".into(), None)),
            _ => None,
        });
        let r = call_tool(&mut s, 2, "key", json!({"combo": "a"})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("belongs to fake (200), the client running this agent"),
            "{text}"
        );
        // Its approval buttons: act and click refuse, reads work.
        let r = call_tool(&mut s, 3, "act", json!({"app": "fake", "query": "OK"})).await;
        assert!(
            reply_text(&r).contains("that element belongs to fake"),
            "{r}"
        );
        let r = call_tool(&mut s, 4, "click", json!({"app": "fake", "query": "OK"})).await;
        assert!(
            reply_text(&r).contains("that element belongs to fake"),
            "{r}"
        );
        assert_eq!(actions_run(&s), 0);
        let r = call_tool(&mut s, 5, "find", json!({"app": "fake", "query": "OK"})).await;
        assert!(reply_text(&r).contains("OK"), "{r}");
        assert_ne!(r["result"]["isError"], true, "{r}");
        // window="fake" picks the other Fake window, not the client's.
        let r = call_tool(&mut s, 6, "key", json!({"combo": "a", "window": "fake"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.active.borrow().1, "todo.txt — Fake");
        assert!(s.keys.borrow().contains(&"down a".to_string()));
        // Closing the client is refused before asking anyone.
        let r = call_tool(&mut s, 7, "close_window", json!({"query": "notes"})).await;
        assert!(
            reply_text(&r).contains("closing it would end the agent"),
            "{r}"
        );
        let r = call_tool(&mut s, 8, "doctor", json!({})).await;
        assert!(
            reply_text(&r).contains(
                "[ok] self-client guard: input never goes to the agent's own terminal \
                 tab or client window; client: fake (200) > disclaimer (300)"
            ),
            "{r}"
        );
    });
}
