//! file_dialog and its paths.

use std::path::PathBuf;

use serde_json::json;

use crate::backend;
use crate::backend::FileDialog;
use crate::server::paths::{expand_path, expand_path_with};
use crate::server::tests::support::{call_tool, dialog, local, session};
use crate::server::tools::file_dialog::{check_dialog_path, file_dialog_owner};

#[test]
fn file_dialogs_are_filled_only_for_allowed_apps() {
    let allowed = vec!["firefox".to_string(), "kate".to_string()];
    let owner = |d: &FileDialog<u32>| file_dialog_owner(d, &allowed);
    let portal = "xdg-desktop-portal-kde";
    let title = "Dosya gönder - Google Gemini — Mozilla Firefox";
    // The compositor's transient parent decides when it is known.
    assert_eq!(
        owner(&dialog(portal, "x", Some("Firefox"))).unwrap(),
        "firefox"
    );
    assert!(owner(&dialog(portal, title, Some("telegram-desktop"))).is_err());
    assert!(owner(&dialog(portal, title, Some(""))).is_err());
    // Without a parent the title is not trusted, even when it names an
    // allowed window.
    assert!(owner(&dialog(portal, title, None)).is_err());
    // An allowed app's own dialog; any other app's is refused.
    assert_eq!(owner(&dialog("Kate", "Aç", None)).unwrap(), "kate");
    assert!(owner(&dialog("telegram-desktop", title, Some("firefox"))).is_err());
}

#[test]
fn dialog_paths_expand_home_and_must_be_absolute() {
    let home = std::path::Path::new("/home/u");
    let exp = |p: &str| expand_path(p, Some(home));
    assert_eq!(
        exp("~/İndirilenler/deneme3.mp4").unwrap(),
        PathBuf::from("/home/u/İndirilenler/deneme3.mp4")
    );
    assert_eq!(exp(" ~ ").unwrap(), PathBuf::from("/home/u"));
    assert_eq!(exp("/tmp/a b.txt").unwrap(), PathBuf::from("/tmp/a b.txt"));
    assert!(exp("~root/x").is_err());
    assert!(exp("relative/x").is_err());
    assert!(exp("/tmp/a\nb").is_err());
    assert!(exp("").is_err());
    assert!(expand_path("~/x", None).is_err());
    // On Windows `~\` expands too; elsewhere a backslash is part of
    // a file name.
    let home = std::path::Path::new("/home/u");
    let win = |p: &str| expand_path_with(p, Some(home), &['/', '\\']);
    assert_eq!(
        win("~\\Belgeler\\a.txt").unwrap(),
        home.join("Belgeler\\a.txt")
    );
    assert_eq!(win("~/a.txt").unwrap(), home.join("a.txt"));
    assert!(expand_path_with("~\\a", Some(home), &['/']).is_err());
}

#[test]
fn open_needs_an_existing_path_and_save_a_folder() {
    let dir = std::env::temp_dir().join(format!("desktop-mcp-fd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("there.txt");
    std::fs::write(&file, "x").unwrap();
    let missing = dir.join("missing.txt");
    assert!(check_dialog_path(&file, "open").is_ok());
    assert!(check_dialog_path(&missing, "open").is_err());
    assert!(check_dialog_path(&missing, "save").is_ok());
    assert!(check_dialog_path(&file, "save").is_ok());
    assert!(check_dialog_path(&dir, "save").is_err());
    assert!(check_dialog_path(&dir.join("no/such.txt"), "save").is_err());
    assert!(check_dialog_path(&file, "delete").is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn file_dialog_needs_a_backend_that_has_them() {
    local(async {
        let mut s = session("filedialog");
        let r = call_tool(&mut s, 2, "file_dialog", json!({"path": "/"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(backend::NO_FILE_DIALOG), "{text}");
        assert!(text.ends_with("; nothing sent"), "{text}");
    });
}
