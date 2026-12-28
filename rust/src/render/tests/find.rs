//! Tests of `render::find`.

use crate::render::closest::{closest, word_similarity};
use crate::render::find::{find, find_offscreen};
use crate::render::format::{Printed, format};
use crate::render::locate::locate;
use crate::render::roles::DOCUMENT_ROLES;
use crate::render::tests::support::{node, opts, page, sample, web_page};
use crate::render::text::{fold, unaccent};
use crate::render::walk::walk;
use crate::render::windows::{first_with_role, showing_documents};

#[test]
fn find_is_depth_first_with_reversed_siblings() {
    let cache = sample();
    // The frame is a window title: after every other hit.
    let hits = find(&cache, &["/w"], "", "", 10).unwrap();
    assert_eq!(hits, vec!["/p", "/b2", "/b1", "/w"]);
    let hits = find(&cache, &["/w"], "KAYDET", "push button", 10).unwrap();
    assert_eq!(hits, vec!["/b1"]);
}

#[test]
fn fold_ignores_case_turkish_i_whitespace_and_invisible_characters() {
    assert_eq!(fold("  İKİNCİ\u{a0}\u{a0}Derece\n"), "ikinci derece");
    assert_eq!(fold("Işık"), "işik");
    assert_eq!(
        fold("a\u{fffc}b soft\u{ad}hy\u{200b}phen"),
        "a b softhyphen"
    );
    assert_eq!(fold("Don\u{2019}t \u{201c}x\u{201d}"), "don't \"x\"");
    assert_eq!(
        unaccent(&fold("Çözüm Yöntemleri ĞÜŞ")),
        "cozum yontemleri gus"
    );
}

#[test]
fn web_names_match_across_case_turkish_i_and_no_break_spaces() {
    let cache = page();
    // Turkish İ lower-cases to i plus a combining dot: still "ikinci".
    assert_eq!(
        locate(&cache, &["/w"], "ikinci derece", "", true).unwrap(),
        Some("/h")
    );
    // No-break spaces and padding do not keep a name from being exact.
    assert_eq!(
        locate(&cache, &["/w"], "sık sorulan sorular", "link", true).unwrap(),
        Some("/l")
    );
    assert_eq!(
        find(&cache, &["/w"], "SIK SORULAN", "", 10).unwrap(),
        vec!["/l"]
    );
    // Text of a paragraph, past its child placeholders and soft hyphens.
    assert_eq!(
        find(&cache, &["/w"], "ikinci dereceden denklemlerin", "", 10).unwrap(),
        vec!["/para"]
    );
}

#[test]
fn page_documents_rank_as_titles() {
    let cache = page();
    // The document is named after the page, like its tab: content first.
    assert_eq!(
        find(&cache, &["/w"], "çözüm", "", 10).unwrap(),
        vec!["/para", "/w", "/d"]
    );
    assert_eq!(
        locate(&cache, &["/w"], "çözüm yöntemleri", "", true).unwrap(),
        Some("/d")
    );
    assert_eq!(
        locate(&cache, &["/w"], "çözüm yöntemleri", "", false).unwrap(),
        None
    );
    assert_eq!(
        locate(&cache, &["/w"], "çözüm", "document web", false).unwrap(),
        Some("/d")
    );
}

#[test]
fn loose_matches_count_only_when_nothing_else_does() {
    let cache = page();
    // Words in any order, accents aside (siblings come reversed, see
    // find_is_depth_first_with_reversed_siblings).
    assert_eq!(
        find(&cache, &["/w"], "denklemler ikinci", "", 10).unwrap(),
        vec!["/para", "/h"]
    );
    assert_eq!(
        locate(&cache, &["/w"], "cozumu", "", true).unwrap(),
        Some("/para")
    );
    // A title's plain match beats a loose match of content.
    assert_eq!(
        find(&cache, &["/w"], "yöntemleri", "", 10).unwrap(),
        vec!["/w", "/d"]
    );
    assert_eq!(
        locate(&cache, &["/w"], "yontemleri", "", true).unwrap(),
        Some("/w")
    );
    // An empty word list matches nothing loosely.
    assert_eq!(
        find(&cache, &["/w"], "zzz", "", 10).unwrap(),
        Vec::<&str>::new()
    );
}

#[test]
fn offscreen_search_reports_only_elements_out_of_view() {
    let mut cache = page();
    assert_eq!(locate(&cache, &["/w"], "13 yanıt", "", true).unwrap(), None);
    // "/gone" was never fetched (hidden): skipped, not asked for.
    cache.get_mut("/d").unwrap().children.push("/gone");
    assert_eq!(
        find_offscreen(&cache, &["/d"], "13 yanit", "", 5),
        vec!["/off"]
    );
    assert_eq!(
        find_offscreen(&cache, &["/d"], "yanıt", "push button", 5),
        vec!["/off"]
    );
    assert!(find_offscreen(&cache, &["/d"], "yanıt", "link", 5).is_empty());
    // Showing matches are not off-screen ones.
    assert!(find_offscreen(&cache, &["/d"], "ikinci", "", 5).is_empty());
    assert_eq!(showing_documents(&cache, &["/w"]), vec!["/d"]);
}

#[test]
fn closest_offers_similar_names_best_first() {
    assert_eq!(
        word_similarity("diferansyel", "diferansiyel"),
        1.0 - 1.0 / 12.0
    );
    assert_eq!(word_similarity("", ""), 1.0);
    let cache = page();
    // Typos: the heading comes closest; titles are left out.
    assert_eq!(
        closest(&cache, &["/w"], "ikinci dereceli denklemlr", 5),
        vec!["/h", "/para"]
    );
    // `role` is not applied: a link offered to a query for a button.
    assert_eq!(closest(&cache, &["/w"], "sorular", 5), vec!["/l"]);
    // Nothing similar: nothing offered.
    assert!(closest(&cache, &["/w"], "watch later", 5).is_empty());
    assert_eq!(closest(&cache, &["/w"], "", 5), Vec::<&str>::new());
}

#[test]
fn window_and_tab_titles_rank_last() {
    let mut cache = sample();
    cache.insert("/t", node("page tab", "Kaydet", true, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/t", "/b1", "/b2", "/h"];
    // find lists titles after the rest, and drops them first.
    assert_eq!(
        find(&cache, &["/w"], "kaydet", "", 10).unwrap(),
        vec!["/b1", "/t"]
    );
    assert_eq!(find(&cache, &["/w"], "kaydet", "", 1).unwrap(), vec!["/b1"]);
    assert_eq!(
        find(&cache, &["/w"], "kaydet", "page tab", 10).unwrap(),
        vec!["/t"]
    );
    // locate takes a content match over an exact title, a title only
    // when nothing else matches, and no title at all with `titles` off.
    assert_eq!(
        locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
        Some("/b1")
    );
    assert_eq!(
        locate(&cache, &["/w"], "ayde", "", true).unwrap(),
        Some("/b1")
    );
    assert_eq!(
        locate(&cache, &["/w"], "win", "", true).unwrap(),
        Some("/w")
    );
    assert_eq!(locate(&cache, &["/w"], "win", "", false).unwrap(), None);
    assert_eq!(
        locate(&cache, &["/w"], "win", "frame", false).unwrap(),
        Some("/w")
    );
    assert_eq!(
        locate(&cache, &["/w"], "kaydet", "page tab", false).unwrap(),
        Some("/t")
    );
    // An exact title beats a partial one.
    cache.insert("/t2", node("page tab", "Kaydet sekmesi", true, &[], &[]));
    cache.insert("/t3", node("page tab", "Sekme", true, &[], &[]));
    cache.get_mut("/p").unwrap().children = vec!["/t2", "/t3"];
    assert_eq!(
        locate(&cache, &["/w"], "sekme", "", true).unwrap(),
        Some("/t3")
    );
}

#[test]
fn every_missing_node_is_reported_in_one_pass() {
    let mut cache = sample();
    cache.insert("/q", node("panel", "", true, &[], &["/c"]));
    cache.get_mut("/w").unwrap().children = vec!["/p", "/q"];
    cache.remove("/b2");
    // Two branches, each with a node not fetched yet.
    let mut lines = Vec::new();
    let missing = walk(&cache, &["/w"], 1, &opts(300), None, &mut lines).unwrap_err();
    assert_eq!(missing, vec!["/b2", "/c"]);
    let mut missing = find(&cache, &["/w"], "zz", "", 10).unwrap_err();
    missing.sort();
    assert_eq!(missing, vec!["/b2", "/c"]);
    let mut missing = locate(&cache, &["/w"], "zz", "", true).unwrap_err();
    missing.sort();
    assert_eq!(missing, vec!["/b2", "/c"]);
    let mut missing = first_with_role(&cache, &["/w"], &DOCUMENT_ROLES).unwrap_err();
    missing.sort();
    assert_eq!(missing, vec!["/b2", "/c"]);
    // A match found while nodes are missing is not final yet.
    assert!(locate(&cache, &["/w"], "kaydet", "", true).is_err());
    cache.insert("/b2", node("text", "b2", true, &[], &[]));
    cache.insert("/c", node("push button", "Kaydet", true, &[], &[]));
    assert_eq!(
        locate(&cache, &["/w"], "kaydet", "", true).unwrap(),
        Some("/b1")
    );
}

#[test]
fn find_output_uses_the_same_action_rules() {
    let cache = web_page();
    let printed: Vec<Printed<&str>> = ["/link", "/lab2", "/btn2"]
        .iter()
        .enumerate()
        .map(|(k, id)| Printed::Node {
            depth: 0,
            rid: k as u64 + 1,
            info: &cache[id],
        })
        .collect();
    assert_eq!(
        format(&printed),
        "[1] link \"Home\"\n[2] label \"Share\" actions=click\n[3] button \"Share\""
    );
}
