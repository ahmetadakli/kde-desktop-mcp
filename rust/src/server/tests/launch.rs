//! launch.

use serde_json::{Value as Json, json};

use crate::server::call::indicator_label;
use crate::server::tests::support::{call_tool, local, session};
use crate::{backend, delivery};

#[test]
fn launch_checks_the_allowlist_before_starting_anything() {
    local(async {
        let mut s = session("launch");
        let text = |r: &Json| {
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap()
                .to_string()
        };
        let r = call_tool(&mut s, 2, "launch", json!({"app": "Evil"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(text(&r).contains("app 'evil' is not in"), "{r}");
        let r = call_tool(&mut s, 3, "launch", json!({"app": "fake", "args": [1]})).await;
        assert!(text(&r).contains("args must be a list of strings"), "{r}");
        // Allowed: it reaches the backend, which cannot launch here.
        let r = call_tool(&mut s, 4, "launch", json!({"app": " Fake ", "args": ["x"]})).await;
        let t = text(&r);
        assert!(t.contains(backend::NO_LAUNCH), "{t}");
        assert!(
            t.ends_with("; nothing sent") && !t.contains(delivery::MAYBE_SENT),
            "{t}"
        );
    });
    assert_eq!(
        indicator_label("launch", &json!({"app": "kate"})).as_deref(),
        Some("launching kate")
    );
}
