//! doctor.

use serde_json::{Value as Json, json};

use crate::server::tests::support::{call_tool, local, reply_text, session, set_allow};

#[test]
fn doctor_confirm_hint_names_an_app_of_the_platform() {
    local(async {
        let mut s = session("doctor-hint");
        let r = call_tool(&mut s, 2, "doctor", json!({})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("none (add e.g. 'confirm: key:fake' to the allowlist)"),
            "{text}"
        );
        assert!(!text.contains("konsole"), "{text}");
    });
}

#[test]
fn doctor_ends_with_a_summary_line_and_sends_it_structured() {
    local(async {
        let mut s = session("doctor-summary");
        let r = call_tool(&mut s, 2, "doctor", json!({})).await;
        let text = reply_text(&r);
        let last: Json = serde_json::from_str(text.lines().last().unwrap()).unwrap();
        let structured = &r["result"]["structuredContent"];
        assert_eq!(structured["version"], env!("CARGO_PKG_VERSION"), "{r}");
        assert_eq!(structured["platform"], std::env::consts::OS);
        assert_eq!(structured["blockers"], json!([]));
        let checks = structured["checks"].as_array().unwrap();
        let failed: Vec<&Json> = checks
            .iter()
            .filter(|c| c["ok"] == false)
            .map(|c| &c["name"])
            .collect();
        assert!(
            structured["next_step"]
                .as_str()
                .unwrap()
                .starts_with("ready"),
            "{r}"
        );
        let allowlist = checks.iter().find(|c| c["name"] == "allowlist").unwrap();
        assert_eq!(allowlist["ok"], true);
        // Each check's detail is in the text once, as its report line.
        let detail = allowlist["detail"].as_str().unwrap();
        assert_eq!(text.matches(detail).count(), 1, "{text}");
        assert_eq!(last["failed"], json!(failed));
        assert_eq!(last["next_step"], structured["next_step"]);
        assert!(last.get("checks").is_none(), "{last}");
        // An empty allowlist blocks everything.
        set_allow("doctor-summary", "");
        let r = call_tool(&mut s, 3, "doctor", json!({})).await;
        let structured = &r["result"]["structuredContent"];
        assert_eq!(structured["blockers"], json!(["allowlist"]), "{r}");
        assert!(
            structured["next_step"]
                .as_str()
                .unwrap()
                .contains("allowlist file"),
            "{r}"
        );
        // Other tools send no structured content.
        let r = call_tool(&mut s, 4, "apps", json!({})).await;
        assert!(r["result"].get("structuredContent").is_none(), "{r}");
    });
}

#[test]
fn doctor_lists_the_file_and_names_apps_allowed_through_an_alias() {
    local(async {
        let mut s = session("doctor-alias");
        let r = call_tool(&mut s, 2, "doctor", json!({})).await;
        let text = reply_text(&r);
        assert!(
            text.contains("(1 apps: fake); allowed through an alias: hosted"),
            "{text}"
        );
    });
}
