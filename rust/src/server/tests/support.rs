//! A server session over the fake backend, and helpers several tests use.

use std::cell::RefCell;
use std::collections::HashMap;
use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream};

use crate::backend::{FileDialog, Info};
use crate::server::Server;
use crate::server::protocol::run_loop;
use crate::server::tests::fake::{
    FAKE_WINDOWS, FakeBackend, FakeReads, FakeSemantic, FakeShown, Frame, fake_node,
};
use crate::{backend, selfguard, takeover};

pub(crate) struct Session {
    pub(crate) stdin: DuplexStream,
    pub(crate) stdout: tokio::io::Lines<BufReader<DuplexStream>>,
    pub(crate) keys: Rc<RefCell<Vec<String>>>,
    pub(crate) focus: Rc<RefCell<Info<u32>>>,
    pub(crate) focus_app: Rc<RefCell<String>>,
    pub(crate) field: Rc<RefCell<Option<String>>>,
    pub(crate) active: Rc<RefCell<(String, String)>>,
    pub(crate) takeover: std::sync::Arc<takeover::Takeover>,
    pub(crate) nodes: Rc<RefCell<HashMap<u32, Info<u32>>>>,
    pub(crate) reads: Rc<FakeReads>,
    pub(crate) reveal: Rc<std::cell::Cell<Option<u32>>>,
    pub(crate) lag: Rc<std::cell::Cell<u64>>,
    pub(crate) more_windows: Rc<RefCell<Vec<u32>>>,
    pub(crate) no_area: Rc<RefCell<Vec<u32>>>,
    pub(crate) background: Rc<std::cell::Cell<bool>>,
    pub(crate) shown: Rc<FakeShown>,
    pub(crate) sem: Rc<FakeSemantic>,
    pub(crate) client: Rc<RefCell<selfguard::SelfClient>>,
    pub(crate) views: Rc<RefCell<HashMap<u32, selfguard::TermView>>>,
    pub(crate) frames: Rc<RefCell<HashMap<u32, Frame>>>,
    pub(crate) terms: Rc<RefCell<Vec<backend::Terminal>>>,
    pub(crate) tab_front: Rc<RefCell<String>>,
}

/// `run_loop` over in-memory pipes, on the current LocalSet.
pub(crate) fn session(name: &str) -> Session {
    let allow_file = std::env::temp_dir().join(format!(
        "desktop-mcp-test-{}-{name}.txt",
        std::process::id()
    ));
    std::fs::write(&allow_file, "fake\n").unwrap();
    let keys = Rc::new(RefCell::new(Vec::new()));
    let focus = Rc::new(RefCell::new(Info {
        role: "push button".into(),
        name: "OK".into(),
        showing: true,
        actions: vec!["Press".into()],
        ..Info::default()
    }));
    let focus_app = Rc::new(RefCell::new("fake".to_string()));
    let field = Rc::new(RefCell::new(None));
    let active = Rc::new(RefCell::new((
        FAKE_WINDOWS[1].0.to_string(),
        FAKE_WINDOWS[1].1.to_string(),
    )));
    let takeover = std::sync::Arc::new(takeover::Takeover::new(
        Duration::from_millis(1500),
        Some("meta+alt+esc"),
    ));
    let nodes = Rc::new(RefCell::new(HashMap::new()));
    let reads = Rc::new(FakeReads::default());
    let reveal = Rc::new(std::cell::Cell::new(None));
    let lag = Rc::new(std::cell::Cell::new(0));
    let more_windows = Rc::new(RefCell::new(Vec::new()));
    let no_area = Rc::new(RefCell::new(Vec::new()));
    let background = Rc::new(std::cell::Cell::new(false));
    let shown = Rc::new(FakeShown::default());
    let sem = Rc::new(FakeSemantic::default());
    let client = Rc::new(RefCell::new(selfguard::SelfClient::default()));
    let views = Rc::new(RefCell::new(HashMap::new()));
    let frames = Rc::new(RefCell::new(HashMap::new()));
    let terms = Rc::new(RefCell::new(Vec::new()));
    let tab_front = Rc::new(RefCell::new(String::new()));
    let server = Rc::new(Server::new(FakeBackend {
        tab_front: tab_front.clone(),
        terms: terms.clone(),
        frames: frames.clone(),
        client: client.clone(),
        views: views.clone(),
        shown: shown.clone(),
        sem: sem.clone(),
        lag: lag.clone(),
        reveal: reveal.clone(),
        more_windows: more_windows.clone(),
        no_area: no_area.clone(),
        background: background.clone(),
        reads: reads.clone(),
        takeover: takeover.clone(),
        allow_file,
        keys: keys.clone(),
        focus: focus.clone(),
        focus_app: focus_app.clone(),
        clipboard: RefCell::new(String::new()),
        field: field.clone(),
        active: active.clone(),
        nodes: nodes.clone(),
    }));
    let (stdin, server_in) = tokio::io::duplex(64 * 1024);
    let (server_out, client_out) = tokio::io::duplex(64 * 1024);
    tokio::task::spawn_local(run_loop(server, BufReader::new(server_in), server_out));
    Session {
        stdin,
        stdout: BufReader::new(client_out).lines(),
        keys,
        focus,
        focus_app,
        field,
        active,
        takeover,
        nodes,
        reads,
        reveal,
        lag,
        more_windows,
        no_area,
        background,
        shown,
        sem,
        client,
        views,
        frames,
        terms,
        tab_front,
    }
}

pub(crate) async fn send(s: &mut Session, msg: Json) {
    s.stdin
        .write_all(format!("{msg}\n").as_bytes())
        .await
        .unwrap();
}

pub(crate) fn ping(id: u64) -> Json {
    json!({"jsonrpc": "2.0", "id": id, "method": "ping"})
}

/// Every reply until stdout closes or `limit` passes, by id.
pub(crate) async fn replies_within(s: &mut Session, limit: Duration) -> Vec<Json> {
    let mut out = Vec::new();
    let _ = tokio::time::timeout(limit, async {
        while let Ok(Some(line)) = s.stdout.next_line().await {
            out.push(serde_json::from_str::<Json>(&line).unwrap());
        }
    })
    .await;
    out
}

pub(crate) fn ids(replies: &[Json]) -> Vec<Json> {
    replies.iter().map(|r| r["id"].clone()).collect()
}

pub(crate) fn local<F: Future<Output = ()>>(f: F) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(tokio::task::LocalSet::new().run_until(f));
}

pub(crate) async fn call_tool(s: &mut Session, id: u64, name: &str, args: Json) -> Json {
    send(
        s,
        json!({"jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": name, "arguments": args}}),
    )
    .await;
    let line = tokio::time::timeout(Duration::from_secs(5), s.stdout.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

pub(crate) fn set_active(s: &Session, i: usize) {
    let (app, title) = FAKE_WINDOWS[i];
    *s.active.borrow_mut() = (app.into(), title.into());
}

pub(crate) fn log(s: &Session) -> Vec<String> {
    s.keys.borrow().clone()
}

pub(crate) fn dialog(app: &str, title: &str, parent: Option<&str>) -> FileDialog<u32> {
    FileDialog {
        window: 1,
        app: app.into(),
        titles: vec![title.into()],
        parent: parent.map(str::to_string),
        field: 2,
        accept: None,
    }
}

pub(crate) fn reply_text(r: &Json) -> &str {
    r["result"]["content"][0]["text"].as_str().unwrap()
}

/// Issue an id for the fake's focused element (through the focus note of
/// `key`) and return it.
pub(crate) async fn focus_id(s: &mut Session, call: u64) -> i64 {
    let r = call_tool(s, call, "key", json!({"combo": "a"})).await;
    let text = reply_text(&r);
    let at = text.find("focus: [").expect(text) + "focus: [".len();
    text[at..].split(']').next().unwrap().parse().unwrap()
}

pub(crate) fn actions_run(s: &Session) -> usize {
    s.keys
        .borrow()
        .iter()
        .filter(|k| k.starts_with("action"))
        .count()
}

/// The fake window holding `kids` (nodes the test adds).
pub(crate) fn fake_window(s: &Session, kids: &[u32]) {
    *s.focus.borrow_mut() = Info {
        role: "frame".into(),
        name: "notes.txt — Fake".into(),
        showing: true,
        states: vec!["active"],
        children: kids.to_vec(),
        ..Info::default()
    };
}

pub(crate) fn with_states(mut info: Info<u32>, states: &[&'static str]) -> Info<u32> {
    info.states = states.to_vec();
    info
}

pub(crate) fn with_actions(mut info: Info<u32>, actions: &[&str]) -> Info<u32> {
    info.actions = actions.iter().map(|a| a.to_string()).collect();
    info
}

pub(crate) fn is_error(r: &Json) -> bool {
    r["result"]["isError"] == json!(true)
}

/// A combo box (10, or the focus element) named after its value, with
/// a hidden list (11) of three entries (12-14) whose action is Qt's
/// Toggle.
pub(crate) fn fake_combo(s: &Session, focused: bool, name: &str, actions: &[&str]) {
    let mut combo = fake_node("combo box", name, &[11]);
    combo.actions = vec!["Show Menu".into()];
    if focused {
        *s.focus.borrow_mut() = combo;
    } else {
        fake_window(s, &[10]);
        s.nodes.borrow_mut().insert(10, combo);
    }
    let mut n = s.nodes.borrow_mut();
    let mut list = fake_node("list", "", &[12, 13, 14]);
    list.showing = false;
    n.insert(11, list);
    for (id, label) in [(12, "UTF-8"), (13, "UTF-16"), (14, "ISO-8859-1")] {
        let mut item = with_actions(fake_node("list item", label, &[]), actions);
        item.showing = false;
        n.insert(id, item);
    }
}

/// The id printed just before `"label"` in `text`.
pub(crate) fn id_before(text: &str, label: &str) -> i64 {
    let at = text.find(&format!("\"{label}\"")).expect(text);
    let open = text[..at].rfind('[').expect(text);
    text[open + 1..].split(']').next().unwrap().parse().unwrap()
}

/// The `[N]` ids in a reply, in order.
pub(crate) fn printed_ids(text: &str) -> Vec<i64> {
    text.split('[')
        .filter_map(|p| p.split(']').next()?.parse().ok())
        .collect()
}

/// Run a batch and return (is error, its lines).
pub(crate) async fn run_batch(s: &mut Session, id: u64, steps: Json) -> (bool, Vec<String>) {
    let r = call_tool(s, id, "batch", json!({ "steps": steps })).await;
    let lines = reply_text(&r).lines().map(String::from).collect();
    (r["result"]["isError"] == true, lines)
}

/// The user types every 100 ms for `ms`.
pub(crate) fn keep_typing(t: &std::sync::Arc<takeover::Takeover>, ms: u64) {
    let t = t.clone();
    tokio::task::spawn_local(async move {
        let start = Instant::now();
        while start.elapsed() < Duration::from_millis(ms) {
            t.user_input(Instant::now(), takeover::Device::Keyboard);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    });
}

/// Replace the allowlist of the session made by `session(name)`.
pub(crate) fn set_allow(name: &str, text: &str) {
    let file = std::env::temp_dir().join(format!(
        "desktop-mcp-test-{}-{name}.txt",
        std::process::id()
    ));
    std::fs::write(file, text).unwrap();
}

/// Claude Code in Konsole's tab pts/0 (the server below it), as in
/// the 2026-11-13 incident.
pub(crate) fn agent_in_konsole(s: &Session) {
    *s.client.borrow_mut() = selfguard::SelfClient::walk(60, |pid| match pid {
        60 => Some((50, "claude".into(), Some("pts/0".into()))),
        50 => Some((100, "fish".into(), Some("pts/0".into()))),
        100 => Some((1, "konsole".into(), None)),
        _ => None,
    });
}

pub(crate) fn konsole_tab(s: &Session, shown: &str) {
    s.views.borrow_mut().insert(
        100,
        selfguard::TermView {
            ptys: vec!["pts/0".into(), "pts/5".into()],
            shown: Some(shown.into()),
            tabs: Some(vec!["pts/0".into(), "pts/5".into()]),
            ..Default::default()
        },
    );
}

/// The next message the server writes.
pub(crate) async fn next(s: &mut Session) -> Json {
    let line = tokio::time::timeout(Duration::from_secs(2), s.stdout.next_line())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(&line).unwrap()
}

/// The fake window as a frame with two buttons, "Save" and "Open",
/// and change events on.
pub(crate) fn fake_reads(s: &Session) {
    *s.focus.borrow_mut() = Info {
        role: "frame".into(),
        name: "notes.txt — Fake".into(),
        showing: true,
        children: vec![30, 31],
        ..Info::default()
    };
    let mut nodes = s.nodes.borrow_mut();
    nodes.insert(30, fake_node("push button", "Save", &[]));
    nodes.insert(31, fake_node("push button", "Open", &[]));
    s.reads.live.set(true);
}

pub(crate) fn prefetches(s: &Session) -> u32 {
    s.reads.prefetches.get()
}

/// `fake_reads`, as a web page (Firefox's toolkit) whose app sends
/// change events.
pub(crate) fn fake_page(s: &Session) {
    fake_reads(s);
    s.reads.events.set(true);
    *s.sem.toolkit.borrow_mut() = "gecko".into();
}

/// The fake app's first window: a frame "notes.txt — Fake" (active
/// with `active`) holding `kids`.
pub(crate) fn fake_frame(s: &Session, active: bool, kids: &[u32]) {
    *s.focus.borrow_mut() = Info {
        states: if active { vec!["active"] } else { vec![] },
        ..fake_node("frame", "notes.txt — Fake", kids)
    };
}

/// The message of an error reply, without the "Error executing tool"
/// prefix.
pub(crate) fn error_text(r: &Json) -> &str {
    assert_eq!(r["result"]["isError"], true, "{r}");
    let text = reply_text(r);
    text.split_once(": ").map_or(text, |(_, m)| m)
}

/// A web mail page in the fake: a table of rows and cells.
pub(crate) fn fake_mail(s: &Session) {
    *s.focus.borrow_mut() = Info {
        role: "frame".into(),
        name: "Inbox — Mail".into(),
        showing: true,
        children: vec![39],
        ..Info::default()
    };
    *s.sem.toolkit.borrow_mut() = "Gecko".into();
    let mut nodes = s.nodes.borrow_mut();
    nodes.insert(39, fake_node("document web", "Inbox", &[40]));
    nodes.insert(40, fake_node("table", "", &[41, 43]));
    nodes.insert(41, fake_node("table row", "Invoice March", &[42]));
    nodes.insert(42, fake_node("table cell", "Invoice March", &[]));
    nodes.insert(43, fake_node("table row", "Lunch", &[]));
    nodes.insert(44, fake_node("link", "Archive", &[]));
    nodes.get_mut(&40).unwrap().children.push(44);
}

pub(crate) fn page(title: &str, url: &str, busy: bool) -> backend::Page {
    backend::Page {
        title: title.into(),
        url: url.into(),
        busy,
    }
}
