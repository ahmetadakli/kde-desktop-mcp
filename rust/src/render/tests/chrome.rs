//! Tests of `render::chrome`.

use crate::backend::Cache;
use crate::render::chrome::chrome_line;
use crate::render::nodes::Line;
use crate::render::tests::support::{browser, lines, node, opts};
use crate::render::walk::{WalkOpts, walk};

/// `browser()` with its first tab selected and an address bar.
fn browser_with_address_bar() -> Cache<&'static str> {
    let mut c = browser();
    c.get_mut("/t1").unwrap().states = vec!["selected"];
    let bar = c.get_mut("/bar").unwrap();
    bar.children.push("/url");
    c.insert("/url", node("entry", "Adres", true, &["editable"], &[]));
    c
}

/// The walk's lines as (depth, id), a chrome line as (depth, "chrome:
/// <bar>=<counts> ...").
fn chrome_walk(
    c: &Cache<&'static str>,
    roots: &[&'static str],
    o: &WalkOpts,
    after: Option<&'static str>,
) -> Vec<(usize, String)> {
    let mut lines = Vec::new();
    walk(c, roots, 1, o, after.as_ref(), &mut lines).unwrap();
    lines
        .into_iter()
        .filter_map(|l| match l {
            Line::Node { depth, id } => Some((depth, id.to_string())),
            Line::Chrome { depth, bars } => {
                let bars: Vec<String> = bars.iter().map(|(id, n)| format!("{id}={n}")).collect();
                Some((depth, format!("chrome: {}", bars.join(" "))))
            }
            Line::Raw(_) => None,
        })
        .collect()
}

#[test]
fn a_browsers_tool_bars_share_a_line_but_the_tab_and_address_bar() {
    let c = browser_with_address_bar();
    let page = [
        (2, "/if"),
        (3, "/doc"),
        (4, "/plus"),
        (4, "/fwd"),
        (4, "/close"),
    ];
    let mut want = vec![
        (1, "/w"),
        (2, "chrome: /bar=page tab ×2, push button ×5, entry ×1"),
        (2, "/t1"),
        (2, "/url"),
    ];
    want.extend(page);
    assert_eq!(chrome_walk(&c, &["/w"], &opts(300), None), lines(&want));
    // From the window as root (observe=tree), the same; from the bar,
    // all of it.
    assert_eq!(
        chrome_walk(&c, &["/bar", "/if"], &opts(300), None)[0],
        (
            1,
            "chrome: /bar=page tab ×2, push button ×5, entry ×1".into()
        )
    );
    let bar = chrome_walk(&c, &c["/bar"].children, &opts(300), None);
    assert_eq!(bar.len(), 10);
    // Interactive: the chrome line stays, with the window as context.
    let o = WalkOpts {
        interactive: true,
        ..opts(300)
    };
    let got = chrome_walk(&c, &["/w"], &o, None);
    assert_eq!(got[..4], lines(&want[..4])[..]);
    // A page cut after the address bar goes on with the page.
    assert_eq!(
        chrome_walk(&c, &["/w"], &opts(300), Some("/url")),
        lines(&page)
    );
}

#[test]
fn a_browsers_tool_bars_collapse_through_nameless_wrappers() {
    let mut c = browser_with_address_bar();
    c.get_mut("/w").unwrap().children = vec!["/p1", "/if"];
    c.insert("/p1", node("panel", "", true, &[], &["/bar"]));
    c.get_mut("/if").unwrap().children = vec!["/f1"];
    c.insert("/f1", node("filler", "", true, &[], &["/doc"]));
    let got = chrome_walk(&c, &["/w"], &opts(300), None);
    assert_eq!(
        got[..3],
        lines(&[
            (1, "/w"),
            (2, "chrome: /bar=page tab ×2, push button ×5, entry ×1"),
            (2, "/t1"),
        ])[..]
    );
}

#[test]
fn tool_bars_print_in_full_without_a_page_or_with_the_focus() {
    // Focus in a bar: it is in use.
    let mut c = browser_with_address_bar();
    c.get_mut("/url").unwrap().states = vec!["focused", "editable"];
    let got = chrome_walk(&c, &["/w"], &opts(300), None);
    assert!(got.iter().all(|(_, l)| !l.starts_with("chrome")));
    assert_eq!(got[1], (2, "/bar".into()));
    // No web page next to the bars: an app's own tool bars.
    let mut c = browser_with_address_bar();
    c.get_mut("/doc").unwrap().role = "text".into();
    let got = chrome_walk(&c, &["/w"], &opts(300), None);
    assert_eq!(got[1], (2, "/bar".into()));
    // An empty bar is dropped as before, not summed up.
    let mut c = browser_with_address_bar();
    c.get_mut("/w").unwrap().children.insert(0, "/empty");
    c.insert("/empty", node("tool bar", "", true, &[], &[]));
    let got = chrome_walk(&c, &["/w"], &opts(300), None);
    assert_eq!(
        got[1],
        (
            2,
            "chrome: /bar=page tab ×2, push button ×5, entry ×1".into()
        )
    );
}

#[test]
fn the_chrome_line_names_each_bar_by_id() {
    let named = node("tool bar", "Gezinme", true, &[], &[]);
    let nameless = node("tool bar", "", true, &[], &[]);
    assert_eq!(
        chrome_line(
            1,
            &[(6, &named, "page tab ×11, button ×3"), (25, &nameless, "")]
        ),
        " browser tool bars, tree(root_id=<id>) lists one: \
         [6] \"Gezinme\": page tab ×11, button ×3; [25]"
    );
}
