//! tree.

use serde_json::json;

use crate::backend::Info;
use crate::render;
use crate::server::tests::fake::fake_node;
use crate::server::tests::support::{call_tool, local, reply_text, session};
use crate::server::tools::tree::{TREE_FILE_HEAD, continuation, tree_to_file};

#[test]
fn tree_continuation_repeats_the_call_after_the_last_element() {
    let a = json!({"app": "Firefox", "document": true, "interactive": true, "max_nodes": 50});
    assert_eq!(
        continuation(&a, "firefox", Some(42), 7, false),
        "… 7 more nodes; continue with tree(app=\"firefox\", document=true, \
         interactive=true, max_nodes=50, after=42)"
    );
    let a = json!({"root_id": 9, "max_chars": 5000});
    assert_eq!(
        continuation(&a, "kate", Some(12), 3, true),
        "… 3+ more nodes; continue with tree(root_id=9, max_chars=5000, after=12)"
    );
    assert_eq!(
        continuation(&a, "kate", Some(12), 0, true),
        "… more nodes; continue with tree(root_id=9, max_chars=5000, after=12)"
    );
    assert_eq!(continuation(&a, "kate", None, 0, true), render::TRUNCATED);
    // To a file, max_nodes=300 is no longer the default.
    let a = json!({"app": "kate", "to_file": true, "max_nodes": 300});
    assert_eq!(
        continuation(&a, "kate", Some(5), 0, true),
        "… more nodes; continue with tree(app=\"kate\", to_file=true, max_nodes=300, after=5)"
    );
}

#[test]
fn tree_to_file_writes_the_same_lines_and_ids() {
    local(async {
        let mut s = session("tree-file");
        let r = call_tool(&mut s, 2, "tree", json!({"app": "fake"})).await;
        let inline = reply_text(&r);
        let r = call_tool(&mut s, 3, "tree", json!({"app": "fake", "to_file": true})).await;
        let text = reply_text(&r);
        let rest = text.strip_prefix("tree written to ").expect(text);
        let path = rest.split(" (").next().unwrap();
        let written = std::fs::read_to_string(path).unwrap();
        let _ = std::fs::remove_file(path);
        // The same text as inline, so the same ids.
        assert_eq!(written, inline);
        assert!(
            text.contains(&format!(
                "({} bytes, {} lines; ",
                written.len(),
                written.lines().count()
            )),
            "{text}"
        );
        let head = written
            .lines()
            .take(TREE_FILE_HEAD)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains(&head), "{text}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let meta = std::fs::metadata(std::path::Path::new(path).parent().unwrap()).unwrap();
            assert_eq!(meta.permissions().mode() & 0o077, 0);
        }
    });
}

#[test]
fn a_cut_tree_file_says_so_in_the_reply() {
    local(async {
        let cut = "… 9+ more nodes; continue with tree(app=\"fake\", to_file=true, after=40)";
        let lines: Vec<String> = (0..40).map(|i| format!("[{i}] label \"x\"")).collect();
        let text = format!("{}\n{cut}", lines.join("\n"));
        let reply = tree_to_file(text.clone(), Some(cut.into())).await.unwrap();
        let path = reply.strip_prefix("tree written to ").unwrap();
        let _ = std::fs::remove_file(path.split(" (").next().unwrap());
        assert!(
            reply.ends_with(&format!("in the file; the file is cut:\n{cut}")),
            "{reply}"
        );
        // Whole: nothing more to say.
        let reply = tree_to_file(text, None).await.unwrap();
        let path = reply.strip_prefix("tree written to ").unwrap();
        let _ = std::fs::remove_file(path.split(" (").next().unwrap());
        assert!(reply.ends_with("more lines in the file"), "{reply}");
    });
}

#[test]
fn tree_with_screenshot_adds_the_active_window_image() {
    local(async {
        let mut s = session("tree-shot");
        let r = call_tool(
            &mut s,
            2,
            "tree",
            json!({"app": "fake", "screenshot": true}),
        )
        .await;
        let content = r["result"]["content"].as_array().unwrap();
        assert_eq!(content.len(), 2, "{r}");
        assert_eq!(content[1]["type"], json!("image"));
        let text = reply_text(&r);
        assert!(text.starts_with("fake\n [1] push button \"OK\""), "{r}");
        assert!(text.contains("\nscreenshot: "), "{r}");
        // Another app in front: the tree alone, and why.
        *s.active.borrow_mut() = ("konsole".into(), "~ : bash — Konsole".into());
        let r = call_tool(
            &mut s,
            3,
            "tree",
            json!({"app": "fake", "screenshot": true}),
        )
        .await;
        assert_eq!(r["result"]["content"].as_array().unwrap().len(), 1, "{r}");
        assert!(reply_text(&r).contains("no screenshot: the active window is not fake's"));
    });
}

#[test]
fn a_browsers_tool_bars_print_on_one_line_with_ids_to_expand() {
    local(async {
        let mut s = session("browser-chrome");
        *s.focus.borrow_mut() = Info {
            role: "frame".into(),
            name: "Page — Firefox".into(),
            showing: true,
            children: vec![30, 33],
            ..Info::default()
        };
        {
            let mut nodes = s.nodes.borrow_mut();
            nodes.insert(30, fake_node("tool bar", "Tabs", &[31, 32]));
            let mut tab = fake_node("page tab", "Page", &[]);
            tab.states = vec!["selected"];
            nodes.insert(31, tab);
            nodes.insert(32, fake_node("page tab", "Other", &[]));
            nodes.insert(33, fake_node("internal frame", "", &[34]));
            nodes.insert(34, fake_node("document web", "Page", &[35]));
            nodes.insert(35, fake_node("push button", "OK", &[]));
        }
        let r = call_tool(&mut s, 2, "tree", json!({"app": "fake"})).await;
        let text = reply_text(&r);
        let line = text
            .lines()
            .find(|l| l.contains("browser tool bars"))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(line.ends_with("\"Tabs\": page tab ×2"), "{text}");
        assert!(text.contains("page tab \"Page\" {selected}"), "{text}");
        assert!(!text.contains("Other"), "{text}");
        assert!(text.contains("button \"OK\""), "{text}");
        // The bar's id lists it in full.
        let rid: u64 = line
            .split('[')
            .nth(1)
            .and_then(|r| r.split(']').next())
            .and_then(|r| r.parse().ok())
            .unwrap_or_else(|| panic!("{line}"));
        let r = call_tool(&mut s, 3, "tree", json!({"root_id": rid})).await;
        let text = reply_text(&r);
        assert!(text.contains("\"Other\""), "{text}");
        assert!(!text.contains("browser tool bars"), "{text}");
    });
}
