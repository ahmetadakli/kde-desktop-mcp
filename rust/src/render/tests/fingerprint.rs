//! Tests of `render::fingerprint`.

use crate::backend::Cache;
use crate::render::fingerprint::{digits_folded, fingerprint, steady_fingerprint};
use crate::render::tests::support::{node, sample};

#[test]
fn fingerprint_follows_visible_content_only() {
    let cache = sample();
    let fp = fingerprint(&cache, &["/w"]);
    assert_eq!(fp, fingerprint(&sample(), &["/w"]));
    let mut renamed = sample();
    renamed.get_mut("/b1").unwrap().name = "Save".into();
    assert_ne!(fp, fingerprint(&renamed, &["/w"]));
    let mut texted = sample();
    texted.get_mut("/b2").unwrap().text = Some("more".into());
    assert_ne!(fp, fingerprint(&texted, &["/w"]));
    // The hidden button may change freely.
    let mut hidden = sample();
    hidden.get_mut("/h").unwrap().name = "other".into();
    assert_eq!(fp, fingerprint(&hidden, &["/w"]));
}

#[test]
fn steady_fingerprint_ignores_clocks_media_and_live_regions() {
    let page = |clock: &str, log: &str, heading: &str| {
        let mut c = Cache::new();
        c.insert(
            "/d",
            node(
                "document web",
                "News",
                true,
                &[],
                &["/h", "/t", "/log", "/v"],
            ),
        );
        c.insert("/h", node("heading", heading, true, &[], &[]));
        let mut t = node("label", "", true, &[], &[]);
        t.text = Some(clock.into());
        c.insert("/t", t);
        c.insert("/log", node("log", "", true, &[], &["/e"]));
        c.insert("/e", node("paragraph", log, true, &[], &[]));
        c.insert("/v", node("video", "", true, &[], &[]));
        c
    };
    let sfp = |c: &Cache<&'static str>, r: &[&'static str]| steady_fingerprint(c, r).unwrap();
    let fp = sfp(&page("12:04:59", "a", "Top"), &["/d"]);
    // The clock ticked and the log grew: the same page.
    assert_eq!(fp, sfp(&page("12:05:00", "b", "Top"), &["/d"]));
    assert_ne!(
        fingerprint(&page("12:04:59", "a", "Top"), &["/d"]),
        fingerprint(&page("12:05:00", "b", "Top"), &["/d"])
    );
    // Its real content changed.
    assert_ne!(fp, sfp(&page("12:04:59", "a", "Bottom"), &["/d"]));
    // A live region going away changes it too.
    let mut gone = page("12:04:59", "a", "Top");
    gone.get_mut("/d").unwrap().children.pop();
    assert_ne!(fp, sfp(&gone, &["/d"]));
    // Elements not read yet are named, for reading them.
    let mut short = page("12:04:59", "a", "Top");
    short.remove("/h");
    assert_eq!(
        steady_fingerprint(&short, &["/d"]).unwrap_err().1,
        vec!["/h"]
    );
    assert_eq!(digits_folded("3 of 120, 4.5 s"), "0 of 0, 0.0 s");
}
