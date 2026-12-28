//! Sample trees several tests use.

use crate::backend::{Cache, Info};
use crate::render::nodes::Line;
use crate::render::walk::{WalkOpts, walk};

const BORING: &[&str] = &["filler", "panel"];

pub(super) fn node(
    role: &str,
    name: &str,
    showing: bool,
    states: &[&'static str],
    kids: &[&'static str],
) -> Info<&'static str> {
    Info {
        role: role.into(),
        name: name.into(),
        states: states.to_vec(),
        showing,
        children: kids.to_vec(),
        ..Default::default()
    }
}

pub(super) fn sample() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert("/w", node("frame", "Win", true, &["active"], &["/p"]));
    c.insert("/p", node("panel", "", true, &[], &["/b1", "/b2", "/h"]));
    let mut b1 = node("push button", "Kaydet", true, &[], &[]);
    b1.actions = vec!["Press".into(), "".into()];
    c.insert("/b1", b1);
    let mut b2 = node("text", "line\nbreak", true, &["focused", "disabled"], &[]);
    b2.text = Some("içerik \"x\"".into());
    c.insert("/b2", b2);
    c.insert("/h", node("push button", "hidden", false, &[], &[]));
    c
}

pub(super) fn opts(budget: usize) -> WalkOpts {
    WalkOpts {
        max_depth: 12,
        budget,
        only_showing: true,
        boring_roles: BORING,
        interactive: false,
    }
}

/// A browser window as Firefox shows it: tool bars with the tab strip
/// (a close button per tab), a disabled "İleri", the new-tab and
/// bookmark buttons, then the page with its own buttons.
pub(super) fn browser() -> Cache<&'static str> {
    let mut c = Cache::new();
    let w = node(
        "frame",
        "Ödeme — Mozilla Firefox",
        true,
        &["active"],
        &["/bar", "/if"],
    );
    c.insert("/w", w);
    let bar = &["/tabs", "/back", "/fwd0", "/new", "/mark"];
    c.insert("/bar", node("tool bar", "Gezinme", true, &[], bar));
    c.insert(
        "/tabs",
        node("page tab list", "", true, &[], &["/t1", "/t2"]),
    );
    c.insert("/t1", node("page tab", "Ödeme", true, &[], &["/x1"]));
    c.insert("/x1", node("push button", "Kapat", true, &[], &[]));
    c.insert("/t2", node("page tab", "İzinler", true, &[], &["/x2"]));
    c.insert("/x2", node("push button", "Kapat", true, &[], &[]));
    c.insert("/back", node("push button", "Geri", true, &[], &[]));
    c.insert(
        "/fwd0",
        node("push button", "İleri", true, &["disabled"], &[]),
    );
    c.insert(
        "/new",
        node("push button", "Yeni sekme aç (Ctrl+T)", true, &[], &[]),
    );
    let mark = node(
        "push button",
        "Bu sayfayı yer imlerine ekle (Ctrl+D)",
        true,
        &[],
        &[],
    );
    c.insert("/mark", mark);
    c.insert("/if", node("internal frame", "", true, &[], &["/doc"]));
    let page = &["/plus", "/fwd", "/close"];
    c.insert("/doc", node("document web", "Ödeme", true, &[], page));
    let mut plus = node("push button", "Artır", true, &[], &[]);
    plus.text = Some("+".into());
    c.insert("/plus", plus);
    let mut fwd = node("push button", "İleri", true, &[], &[]);
    fwd.text = Some("İleri ".into());
    c.insert("/fwd", fwd);
    c.insert("/close", node("push button", "Kapat", true, &[], &[]));
    c
}

pub(super) fn lines(want: &[(usize, &str)]) -> Vec<(usize, String)> {
    want.iter().map(|(d, s)| (*d, s.to_string())).collect()
}

/// A web page: the window holds a document named after the page, a
/// heading, a link whose name has a no-break space, a paragraph with
/// text only and a button scrolled out of view.
pub(super) fn page() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert(
        "/w",
        node("frame", "Çözüm Yöntemleri — Firefox", true, &[], &["/d"]),
    );
    c.insert(
        "/d",
        node(
            "document web",
            "Çözüm Yöntemleri",
            true,
            &[],
            &["/h", "/l", "/para", "/off"],
        ),
    );
    c.insert(
        "/h",
        node("heading", "İKİNCİ Derece Denklemler", true, &[], &[]),
    );
    c.insert(
        "/l",
        node("link", "\u{a0}Sık Sorulan\u{a0} Sorular ", true, &[], &[]),
    );
    let mut para = node("paragraph", "", true, &[], &[]);
    para.text = Some("Bu bölümde \u{fffc} ikinci  dereceden\u{ad} denklemlerin çözümü".into());
    c.insert("/para", para);
    c.insert("/off", node("push button", "13 yanıt", false, &[], &[]));
    c
}

pub(super) fn with_actions(mut n: Info<&'static str>, actions: &[&str]) -> Info<&'static str> {
    n.actions = actions.iter().map(|a| a.to_string()).collect();
    n
}

/// (depth, id) of the walk's node lines.
pub(super) fn walked(
    cache: &Cache<&'static str>,
    roots: &[&'static str],
    o: &WalkOpts,
) -> Vec<(usize, &'static str)> {
    let mut lines = Vec::new();
    walk(cache, roots, 1, o, None, &mut lines).unwrap();
    lines
        .iter()
        .filter_map(|l| match l {
            Line::Node { depth, id } => Some((*depth, *id)),
            _ => None,
        })
        .collect()
}

/// A Firefox page in miniature: nameless landmarks and forms around
/// content, labels around same-named buttons, nameless images inside
/// buttons, empty scroll panes.
pub(super) fn web_page() -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert(
        "/doc",
        with_actions(
            node("document web", "Page", true, &[], &["/lm", "/sp", "/nav"]),
            &["click"],
        ),
    );
    c.insert(
        "/lm",
        node("landmark", "", true, &[], &["/form", "/lab2", "/sec"]),
    );
    c.insert("/form", node("form", "", true, &[], &["/lab"]));
    c.insert("/lab", node("label", "Like", true, &[], &["/btn"]));
    c.insert(
        "/btn",
        with_actions(node("button", "Like", true, &[], &["/img"]), &["press"]),
    );
    c.insert("/img", node("image", "", true, &[], &[]));
    c.insert(
        "/lab2",
        with_actions(node("label", "Share", true, &[], &["/btn2"]), &["click"]),
    );
    c.insert(
        "/btn2",
        with_actions(node("button", "Share", true, &[], &[]), &["press"]),
    );
    c.insert(
        "/sec",
        with_actions(node("section", "", true, &[], &["/sep"]), &["click"]),
    );
    c.insert("/sep", node("separator", "", true, &[], &[]));
    c.insert("/sp", node("scroll pane", "", true, &[], &[]));
    c.insert("/nav", node("landmark", "Navigation", true, &[], &["/p"]));
    c.insert("/p", node("paragraph", "", true, &[], &["/link"]));
    c.insert(
        "/link",
        with_actions(node("link", "Home", true, &[], &[]), &["jump"]),
    );
    c
}

pub(super) fn texted(
    role: &str,
    name: &str,
    text: Option<&str>,
    kids: &[&'static str],
) -> Info<&'static str> {
    let mut n = node(role, name, true, &[], kids);
    n.text = text.map(str::to_string);
    n
}
