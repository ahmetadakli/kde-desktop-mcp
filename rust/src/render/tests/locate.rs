//! Tests of `render::locate`.

use crate::backend::Cache;
use crate::render::find::find;
use crate::render::locate::{Matches, locate, locate_all};
use crate::render::tests::support::{browser, node, sample};

#[test]
fn locate_prefers_exact_names_in_document_order() {
    let mut cache = sample();
    cache.insert("/b3", node("push button", "Farklı Kaydet", true, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/b3", "/b1", "/b2", "/h"];
    assert_eq!(
        locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
        Some("/b1")
    );
    assert_eq!(
        locate(&cache, &["/w"], "farklı", "", true).unwrap(),
        Some("/b3")
    );
    assert_eq!(
        locate(&cache, &["/w"], "kaydet", "text", true).unwrap(),
        None
    );
    assert_eq!(locate(&cache, &["/w"], "hidden", "", true).unwrap(), None);
    cache.remove("/b2");
    assert_eq!(
        locate(&cache, &["/w"], "x", "", true).unwrap_err(),
        vec!["/b2"]
    );
}

/// Ids of what `locate_all` picked, with their windows.
fn picked(
    cache: &Cache<&'static str>,
    roots: &[&'static str],
    query: &str,
    role: &str,
    window: &str,
) -> Vec<(&'static str, &'static str)> {
    let m = locate_all(cache, roots, query, role, true, window)
        .unwrap()
        .unwrap();
    m.picked
}

#[test]
fn locate_all_returns_every_tie_of_the_best_rank() {
    let mut cache = sample();
    cache.insert("/b3", node("push button", "Kaydet", true, &[], &[]));
    cache.insert("/b4", node("push button", "Farklı Kaydet", true, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/b4", "/b1", "/h", "/b3"];
    // Exact names tie; the partial match and the hidden one do not count.
    assert_eq!(
        picked(&cache, &["/w"], "kaydet", "", ""),
        vec![("/b1", "/w"), ("/b3", "/w")]
    );
    assert_eq!(
        picked(&cache, &["/w"], "farklı", "", ""),
        vec![("/b4", "/w")]
    );
    // Partial matches tie when nothing matches exactly.
    assert_eq!(picked(&cache, &["/w"], "kayde", "", "").len(), 3);
}

#[test]
fn a_name_equal_to_the_query_beats_a_text_equal_to_it() {
    let mut cache = sample();
    // A page's icon button named "close Kapat" showing "Kapat", and a
    // button named "Kapat": no tie.
    let mut icon = node("push button", "close Kapat", true, &[], &[]);
    icon.text = Some("Kapat".into());
    cache.insert("/icon", icon);
    cache.insert("/b3", node("push button", "Kapat", true, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/icon", "/b3"];
    assert_eq!(
        picked(&cache, &["/w"], "kapat", "", ""),
        vec![("/b3", "/w")]
    );
    // The text still beats a name that only contains the query.
    cache.get_mut("/b3").unwrap().name = "Kapat ve çık".into();
    assert_eq!(
        picked(&cache, &["/w"], "kapat", "", ""),
        vec![("/icon", "/w")]
    );
    // Two texts equal to the query still tie.
    cache.get_mut("/b3").unwrap().name = "x Kapat".into();
    cache.get_mut("/b3").unwrap().text = Some("Kapat".into());
    assert_eq!(picked(&cache, &["/w"], "kapat", "", "").len(), 2);
    // find lists both kinds with the other exact and partial matches.
    assert_eq!(find(&cache, &["/w"], "kapat", "", 10).unwrap().len(), 2);
}

fn located(c: &Cache<&'static str>, query: &str, role: &str) -> Matches<&'static str> {
    locate_all(c, &["/w"], query, role, true, "")
        .unwrap()
        .unwrap()
}

#[test]
fn a_browser_page_beats_its_chrome_and_says_how_many_it_left_out() {
    let mut c = browser();
    // "+" is the text of the page's "Artır": exact, against the
    // chrome's "(Ctrl+T)" and "(Ctrl+D)".
    let m = located(&c, "+", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/plus", "/w")], 0));
    // The chrome's "İleri" is disabled; the page's has a trailing space.
    let m = located(&c, "İleri", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/fwd", "/w")], 0));
    // Two tabs' close buttons and the page's.
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 2));
    // Only chrome matches: still a tie, nothing left out.
    c.get_mut("/close").unwrap().name = "Tamam".into();
    let m = located(&c, "Kapat", "push button");
    assert_eq!(m.picked.len(), 2);
    assert_eq!(m.over_chrome, 0);
    // A window without a tab strip has no chrome: an app whose own
    // tool bar and document both have "Kapat".
    let mut c = browser();
    c.get_mut("/tabs").unwrap().role = "panel".into();
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked.len(), m.over_chrome), (3, 0));
}

/// `browser()` with Firefox's title bar buttons beside its tabs, and
/// the page's "Kapat" an icon button named "close Kapat".
fn browser_with_window_buttons() -> Cache<&'static str> {
    let mut c = browser();
    c.get_mut("/bar")
        .unwrap()
        .children
        .extend(["/min", "/max", "/wclose"]);
    let min = node("push button", "Simge durumuna küçült", true, &[], &[]);
    c.insert("/min", min);
    c.insert("/max", node("push button", "Ekranı kapla", true, &[], &[]));
    c.insert("/wclose", node("push button", "Kapat", true, &[], &[]));
    let mut close = node("push button", "close Kapat", true, &[], &[]);
    close.text = Some("close Kapat".into());
    c.insert("/close", close);
    c
}

#[test]
fn the_windows_own_buttons_and_the_chrome_lose_to_a_page_match_of_lower_rank() {
    let mut c = browser_with_window_buttons();
    // The window's "Kapat" and the tabs' match exactly, the page's
    // button only partly: the page's still wins, over the tabs' two
    // and the window's one.
    for role in ["push button", ""] {
        let m = located(&c, "Kapat", role);
        assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 3));
    }
    // Its text equal to the query: the same.
    c.get_mut("/close").unwrap().text = Some("Kapat".into());
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 3));
    // Without the page's button the tabs' tie; the window's is never
    // among them.
    c.get_mut("/close").unwrap().name = "Tamam".into();
    c.get_mut("/close").unwrap().text = None;
    let m = located(&c, "Kapat", "push button");
    assert_eq!(m.picked, vec![("/x1", "/w"), ("/x2", "/w")]);
    // Nothing else matches: the window's own button is found.
    let m = located(&c, "Ekranı kapla", "");
    assert_eq!((m.picked, m.over_chrome), (vec![("/max", "/w")], 0));
    c.get_mut("/t1").unwrap().children.clear();
    c.get_mut("/t2").unwrap().children.clear();
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/wclose", "/w")], 0));
    // A focused chrome button is still not taken over by the page.
    let mut c = browser_with_window_buttons();
    c.get_mut("/x1").unwrap().states = vec!["focused"];
    let m = located(&c, "Kapat", "push button");
    assert_eq!(m.picked, vec![("/x1", "/w")]);
}

#[test]
fn a_lone_close_button_beside_the_tabs_is_the_windows_own() {
    // GNOME's default: Firefox shows only "Kapat" beside its tabs.
    let mut c = browser();
    c.get_mut("/bar").unwrap().children.push("/wclose");
    c.insert("/wclose", node("push button", "Kapat", true, &[], &[]));
    c.get_mut("/t1").unwrap().children.clear();
    c.get_mut("/t2").unwrap().children.clear();
    c.get_mut("/close").unwrap().name = "close Kapat".into();
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/close", "/w")], 1));
    // Outside a browser a lone "Kapat" is an ordinary button: it wins
    // by its exact name.
    c.get_mut("/tabs").unwrap().role = "panel".into();
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/wclose", "/w")], 0));
}

#[test]
fn a_title_bars_buttons_lose_to_anything_else_that_matches() {
    let mut c = Cache::new();
    c.insert(
        "/w",
        node("frame", "Belge", true, &["active"], &["/tb", "/p"]),
    );
    c.insert(
        "/tb",
        node("title bar", "", true, &[], &["/min", "/max", "/x"]),
    );
    c.insert("/min", node("button", "Minimize", true, &[], &[]));
    c.insert("/max", node("button", "Maximize", true, &[], &[]));
    c.insert("/x", node("button", "Close", true, &[], &[]));
    c.insert("/p", node("panel", "", true, &[], &["/ct"]));
    c.insert("/ct", node("button", "Close tab", true, &[], &[]));
    assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/ct", "/w")]);
    assert_eq!(
        picked(&c, &["/w"], "close", "button", ""),
        vec![("/ct", "/w")]
    );
    // find lists the window's own last.
    assert_eq!(
        find(&c, &["/w"], "close", "", 10).unwrap(),
        vec!["/ct", "/x"]
    );
    // Only they match: found.
    assert_eq!(
        picked(&c, &["/w"], "maximize", "", ""),
        vec![("/max", "/w")]
    );
    // Two buttons named so side by side outside a title bar (KWin's
    // decoration as an app draws it): the same.
    c.get_mut("/tb").unwrap().role = "panel".into();
    c.get_mut("/max").unwrap().name = "Restore".into();
    assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/ct", "/w")]);
    // One alone is an ordinary button.
    c.get_mut("/min").unwrap().name = "Yeni".into();
    c.get_mut("/max").unwrap().name = "Aç".into();
    assert_eq!(picked(&c, &["/w"], "close", "", ""), vec![("/x", "/w")]);
}

#[test]
fn find_lists_a_browsers_page_before_its_chrome() {
    let c = browser_with_window_buttons();
    assert_eq!(
        find(&c, &["/w"], "kapat", "", 10).unwrap(),
        vec!["/close", "/x1", "/x2", "/wclose"]
    );
    // A plain app's matches stay in document order.
    let mut c = browser();
    c.get_mut("/tabs").unwrap().role = "panel".into();
    assert_eq!(
        find(&c, &["/w"], "kapat", "", 10).unwrap(),
        vec!["/x1", "/x2", "/close"]
    );
}

#[test]
fn the_focused_element_then_one_in_a_page_dialog_break_ties() {
    let mut c = browser();
    // The page's "Kapat" twice: in a modal dialog and on the page.
    c.get_mut("/doc").unwrap().children = vec!["/close", "/dlg"];
    c.insert(
        "/dlg",
        node("dialog", "İzin talebi", true, &[], &["/close2"]),
    );
    c.insert("/close2", node("push button", "Kapat", true, &[], &[]));
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/close2", "/w")], 2));
    // The focused one wins over the dialog's.
    c.get_mut("/close").unwrap().states = vec!["focused"];
    let m = located(&c, "Kapat", "push button");
    assert_eq!(m.picked, vec![("/close", "/w")]);
    // A focused chrome button is not taken over by the page.
    c.get_mut("/close").unwrap().states.clear();
    c.get_mut("/x1").unwrap().states = vec!["focused"];
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/x1", "/w")], 0));
    c.get_mut("/x1").unwrap().states.clear();
    // Without the dialog, two plain page buttons still tie.
    c.get_mut("/dlg").unwrap().role = "section".into();
    assert_eq!(located(&c, "Kapat", "push button").picked.len(), 2);
}

#[test]
fn a_dialog_in_the_browsers_window_beats_the_page_behind_it() {
    // Firefox's confirm(): a dialog beside the page, outside it.
    let mut c = browser();
    c.get_mut("/w").unwrap().children.push("/prompt");
    c.insert("/prompt", node("dialog", "", true, &[], &["/cancel"]));
    c.insert("/cancel", node("push button", "Kapat", true, &[], &[]));
    let m = located(&c, "Kapat", "push button");
    assert_eq!((m.picked, m.over_chrome), (vec![("/cancel", "/w")], 2));
}

#[test]
fn the_page_never_takes_a_field_of_the_browser() {
    // A page's look-alike of the address bar: a tie, refused.
    let mut c = browser();
    c.get_mut("/w").unwrap().children.push("/url");
    let bar = "Search or enter address";
    c.insert("/url", node("entry", bar, true, &["editable"], &[]));
    c.get_mut("/doc").unwrap().children.push("/fake");
    c.insert("/fake", node("entry", bar, true, &["editable"], &[]));
    let m = located(&c, bar, "");
    assert_eq!((m.picked.len(), m.over_chrome), (2, 0));
}

#[test]
fn a_field_holding_the_query_does_not_tie_with_the_button_named_so() {
    let mut c = browser();
    c.get_mut("/doc").unwrap().children = vec!["/q", "/go"];
    let mut q = node("entry", "Arama", true, &["focused", "editable"], &[]);
    q.text = Some("Ara".into());
    c.insert("/q", q);
    c.insert("/go", node("push button", "Ara", true, &[], &[]));
    assert_eq!(located(&c, "ara", "").picked, vec![("/go", "/w")]);
}

#[test]
fn an_empty_query_does_not_match_text_exactly() {
    // `role` alone names the first element of the role: a named one
    // without text is no exact hit of "".
    let c = browser();
    let m = located(&c, "", "document web");
    assert_eq!(m.picked, vec![("/doc", "/w")]);
}

/// Two windows of an app, each with a push button "OK": "/w1" (`r1`)
/// and "/w2" (`r2`, with `states`).
fn two_windows(r1: &str, r2: &str, states: &[&'static str]) -> Cache<&'static str> {
    let mut c = Cache::new();
    c.insert("/w1", node(r1, "notes.txt — Kate", true, &[], &["/a"]));
    c.insert("/a", node("push button", "OK", true, &[], &[]));
    c.insert("/w2", node(r2, "todo.txt — Kate", true, states, &["/b"]));
    c.insert("/b", node("push button", "OK", true, &[], &[]));
    c
}

#[test]
fn the_window_hint_then_the_active_window_break_ties_between_windows() {
    let roots = ["/w1", "/w2"];
    let cache = two_windows("frame", "frame", &["active"]);
    assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
    // Neither active: a tie, unless the window argument names one.
    let cache = two_windows("frame", "frame", &[]);
    assert_eq!(picked(&cache, &roots, "ok", "", "").len(), 2);
    assert_eq!(
        picked(&cache, &roots, "ok", "", "NOTES"),
        vec![("/a", "/w1")]
    );
    // A hint every window matches decides nothing.
    assert_eq!(picked(&cache, &roots, "ok", "", "kate").len(), 2);
    // The hint beats the active window (whose ACTIVE state may be left
    // over from before `window` raised the other one), and that a
    // dialog.
    let mut cache = two_windows("frame", "dialog", &[]);
    cache.get_mut("/w1").unwrap().states = vec!["active"];
    assert_eq!(
        picked(&cache, &roots, "ok", "", "todo"),
        vec![("/b", "/w2")]
    );
    // Without a hint, or one every window matches, the active window
    // beats the dialog.
    for hint in ["", "kate"] {
        assert_eq!(
            picked(&cache, &roots, "ok", "", hint),
            vec![("/a", "/w1")],
            "{hint}"
        );
    }
}

#[test]
fn a_dialog_and_then_the_last_dialog_break_ties_between_windows() {
    let roots = ["/w1", "/w2"];
    let cache = two_windows("frame", "dialog", &[]);
    assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
    let cache = two_windows("dialog", "frame", &[]);
    assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/a", "/w1")]);
    // Stacked dialogs: the one listed (opened) last.
    let cache = two_windows("dialog", "dialog", &[]);
    assert_eq!(picked(&cache, &roots, "ok", "", ""), vec![("/b", "/w2")]);
}

#[test]
fn an_element_one_operates_beats_one_that_only_shows_the_name() {
    let mut c = Cache::new();
    c.insert("/w", node("frame", "Win", true, &[], &["/l", "/e", "/s"]));
    c.insert("/l", node("label", "Ad", true, &[], &[]));
    c.insert("/e", node("entry", "Ad", true, &["editable"], &[]));
    c.insert("/s", node("section", "Ad", true, &[], &[]));
    assert_eq!(picked(&c, &["/w"], "ad", "", ""), vec![("/e", "/w")]);
    // Without one, they all stay.
    c.remove("/e");
    c.get_mut("/w").unwrap().children = vec!["/l", "/s"];
    assert_eq!(picked(&c, &["/w"], "ad", "", "").len(), 2);
}

#[test]
fn queries_do_not_match_role_names_unless_role_is_given() {
    let cache = sample();
    // "a" is in "frame" and "panel"; only names and text count.
    assert_eq!(
        find(&cache, &["/w"], "a", "", 10).unwrap(),
        vec!["/b2", "/b1"]
    );
    assert_eq!(
        find(&cache, &["/w"], "pan", "", 10).unwrap(),
        Vec::<&str>::new()
    );
    assert_eq!(locate(&cache, &["/w"], "pan", "", true).unwrap(), None);
    // With `role`, the role filter is exact and the role is searched.
    assert_eq!(
        find(&cache, &["/w"], "pan", "panel", 10).unwrap(),
        vec!["/p"]
    );
    assert_eq!(
        find(&cache, &["/w"], "button", "push button", 10).unwrap(),
        vec!["/b1"]
    );
    assert_eq!(
        find(&cache, &["/w"], "butt", "", 10).unwrap(),
        Vec::<&str>::new()
    );
}
