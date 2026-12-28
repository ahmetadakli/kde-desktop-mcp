//! Tests of the Linux backend's pure parts.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::json;
use zbus::zvariant::OwnedObjectPath;

use crate::backend::{Backend, NO_AREA, NOT_ACTIVE, ShotTarget};
use crate::linux::apps::APP_ROOT;
use crate::linux::atspi::Obj;
use crate::linux::file_dialog::{is_file_dialog_button, is_file_name_field};
use crate::linux::focus::{FOCUS_RETRY_AFTER, FocusMethod, FocusRecord};
use crate::linux::geometry::{
    box_holds, clip_offset, may_cover, pick_scroll_container, screen_center, scrolled_away,
};
use crate::linux::indicator_proc::IndicatorProc;
use crate::linux::paste::PutBack;
use crate::linux::shot::{hypr_target, kde_target, still_target, temp_png, tool_wrote};
use crate::linux::window_list::{active_index, same_caption};
use crate::linux::{LinuxBackend, kwin};

thread_local! {
    static PUT_BACK: std::cell::RefCell<Vec<(Vec<u8>, bool)>> = const {
        std::cell::RefCell::new(Vec::new())
    };
}

fn record(bytes: &[u8], secret: bool) -> bool {
    PUT_BACK.with(|p| p.borrow_mut().push((bytes.to_vec(), secret)));
    true
}

#[test]
fn a_paste_dropped_half_way_puts_the_clipboard_back() {
    let saved = Some((b"copied".to_vec(), true));
    // The call is cancelled while the paste waits: dropped with the
    // text still in it.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    rt.block_on(async {
        let paste = async {
            let _back = PutBack {
                saved: saved.clone(),
                restore: record,
            };
            std::future::pending::<()>().await;
        };
        let cut = tokio::time::timeout(Duration::from_millis(1), paste).await;
        assert!(cut.is_err());
    });
    assert_eq!(
        PUT_BACK.with(|p| p.take()),
        vec![(b"copied".to_vec(), true)]
    );
    // Taken (put back by the paste, or left on purpose): nothing more.
    let mut back = PutBack {
        saved,
        restore: record,
    };
    assert_eq!(back.take(), Some((b"copied".to_vec(), true)));
    drop(back);
    assert!(PUT_BACK.with(|p| p.take()).is_empty());
}

#[test]
fn a_hit_needs_a_box_that_holds_the_point_and_no_popup_over_it() {
    assert!(box_holds((10, 20, 30, 40), 10, 20));
    assert!(box_holds((10, 20, 30, 40), 39, 59));
    // Right and bottom edges are outside; no area holds nothing.
    assert!(!box_holds((10, 20, 30, 40), 40, 30));
    assert!(!box_holds((10, 20, 30, 40), 15, 60));
    assert!(!box_holds((10, 20, 0, 40), 10, 30));
    assert!(!box_holds((-1, -1, -1, -1), -1, -1));
    for role in ["frame", "dialog", "tool tip", "filler"] {
        assert!(!may_cover(role), "{role}");
    }
    for role in ["menu", "popup menu", "window", "list"] {
        assert!(may_cover(role), "{role}");
    }
}

fn chain(list: &[(&str, bool)]) -> Vec<(String, bool)> {
    list.iter().map(|(r, s)| (r.to_string(), *s)).collect()
}

#[test]
fn the_wheel_scrolls_a_page_not_a_list_in_it() {
    // Qt: the list view scrolls itself.
    let qt = chain(&[("list", true), ("filler", true), ("frame", true)]);
    assert_eq!(pick_scroll_container(&qt), Some(0));
    // Firefox: a <ul> in the page; the page scrolls.
    let web = chain(&[("list", true), ("section", true), ("document web", true)]);
    assert_eq!(pick_scroll_container(&web), Some(2));
    // A scroll pane (a scrolling <div>) between them.
    let div = chain(&[
        ("table", true),
        ("scroll pane", true),
        ("document web", true),
    ]);
    assert_eq!(pick_scroll_container(&div), Some(1));
    // A closed popup's list is not showing: the next one that is.
    let gtk = chain(&[("list", false), ("scroll pane", true), ("frame", true)]);
    assert_eq!(pick_scroll_container(&gtk), Some(1));
    assert_eq!(pick_scroll_container(&chain(&[("frame", true)])), None);
}

#[test]
fn a_qt_row_scrolled_away_is_not_hidden() {
    assert!(scrolled_away(true, None));
    // Qt: invisible, in a list that shows.
    assert!(scrolled_away(false, Some(("tree", true))));
    // A closed combo box's list, a collapsed group.
    assert!(!scrolled_away(false, Some(("list", false))));
    assert!(!scrolled_away(false, Some(("group", true))));
    assert!(!scrolled_away(false, None));
}

#[test]
fn the_wheel_point_stays_inside_the_window() {
    let win = (0, 0, 800, 600);
    // Inside: its own centre.
    assert_eq!(clip_offset((100, 100, 200, 200), win), Some((0, 0)));
    // A page 3000 high from y=50: the middle of 50..600.
    assert_eq!(clip_offset((0, 50, 800, 3000), win), Some((0, 325 - 1550)));
    assert_eq!(clip_offset((0, 700, 800, 100), win), None);
}

#[test]
fn an_element_without_an_area_says_so_in_a_background_window() {
    let origin = Ok((100.0, 50.0));
    let zero = Ok((10, 10, 0, 20));
    let sized = Ok((10, 10, 20, 20));
    assert_eq!(
        screen_center(false, zero.clone(), &origin),
        Err(NO_AREA.into())
    );
    assert_eq!(screen_center(true, zero, &origin), Err(NO_AREA.into()));
    assert_eq!(
        screen_center(false, sized.clone(), &origin),
        Err(NOT_ACTIVE.into())
    );
    assert_eq!(screen_center(true, sized, &origin), Ok((120, 70)));
    assert_eq!(
        screen_center(false, Err("gone".into()), &origin),
        Err(NOT_ACTIVE.into())
    );
}

#[test]
fn one_unfocusable_element_does_not_turn_focus_off_for_the_app() {
    let g = FocusMethod::GrabFocus;
    let mut rec = FocusRecord::default();
    assert!(rec.should_try(":1.5", "label", g));
    rec.note(":1.5", "label", g, false);
    // Other roles in the app, and a second try on the role, still go.
    assert!(rec.should_try(":1.5", "push button", g));
    assert!(rec.should_try(":1.5", "label", g));
    rec.note(":1.5", "label", g, false);
    // Failed twice in a row on labels there: skipped, for labels only,
    // in that app only, for that method only.
    assert!(!rec.should_try(":1.5", "label", g));
    assert!(rec.should_try(":1.5", "text", g));
    assert!(rec.should_try(":1.9", "label", g));
    assert!(rec.should_try(":1.5", "label", FocusMethod::SetFocusAction));
}

#[test]
fn a_skipped_focus_method_is_retried_and_a_success_restores_it() {
    let g = FocusMethod::GrabFocus;
    let mut rec = FocusRecord::default();
    rec.note(":1.5", "text", g, false);
    rec.note(":1.5", "text", g, false);
    for _ in 0..FOCUS_RETRY_AFTER {
        assert!(!rec.should_try(":1.5", "text", g));
    }
    // The probe after the skips; it works, so the method is back.
    assert!(rec.should_try(":1.5", "text", g));
    rec.note(":1.5", "text", g, true);
    assert!(rec.should_try(":1.5", "text", g));
    rec.note(":1.5", "text", g, false);
    assert!(
        rec.should_try(":1.5", "text", g),
        "one failure after a success"
    );
    // A failed probe keeps it skipped.
    rec.note(":1.5", "text", g, false);
    assert!(!rec.should_try(":1.5", "text", g));
}

#[test]
fn file_dialog_parts_are_matched_by_qt_ids() {
    // As seen in xdg-desktop-portal-kde and kdialog (KF6).
    let base = "QApplication.FileDialog.KFileWidget.QSplitter.QWidget";
    assert!(is_file_name_field(&format!(
        "{base}.KUrlComboBox.KLineEdit"
    )));
    assert!(is_file_name_field(
        "QApplication.KDEPlatformFileDialog.KFileWidget.QSplitter.QWidget.KUrlComboBox.KLineEdit"
    ));
    // Kate's in-app dialog on Qt 6: only the editable combo box is there.
    assert!(is_file_name_field(
        "QApplication.KDEPlatformFileDialog.KFileWidget.QSplitter.QWidget.KUrlComboBox"
    ));
    assert!(!is_file_name_field(
        "QApplication.KDEPlatformFileDialog.KFileWidget.QSplitter.QWidget.QWidget.KUrlNavigator.KUrlComboBox"
    ));
    // The URL navigator's edit, the filter combo, a search field.
    assert!(!is_file_name_field(&format!(
        "{base}.QWidget.KUrlNavigator.KUrlComboBox.KLineEdit"
    )));
    assert!(!is_file_name_field(&format!(
        "{base}.KFileFilterCombo.KLineEdit"
    )));
    assert!(!is_file_name_field(&format!("{base}.QWidget.QLineEdit")));
    assert!(!is_file_name_field(
        "QApplication.MainWindow.KUrlComboBox.KLineEdit"
    ));
    assert!(is_file_dialog_button(&format!("{base}.QPushButton")));
    assert!(!is_file_dialog_button("QApplication.Settings.QPushButton"));
}

/// An indicator whose child is `program` (with nothing to read), already
/// exited.
async fn exited_indicator(program: &str) -> IndicatorProc {
    use tokio::io::AsyncBufReadExt;
    let mut child = tokio::process::Command::new(program)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let (stdin, stdout) = (child.stdin.take().unwrap(), child.stdout.take().unwrap());
    let mut lines = tokio::io::BufReader::new(stdout).lines();
    assert!(lines.next_line().await.unwrap().is_none());
    // Wait for the exit without reaping it, as after an idle exit.
    while std::fs::read_to_string(format!("/proc/{}/stat", child.id().unwrap()))
        .is_ok_and(|st| !st.contains(") Z "))
    {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    IndicatorProc {
        child: Some((child, stdin, lines)),
        off: false,
    }
}

#[tokio::test(flavor = "current_thread")]
async fn indicator_may_come_back_after_its_idle_exit_only() {
    // Exit code 0 (idle exit): dropped, but not turned off for good.
    let mut ind = exited_indicator("true").await;
    assert!(!ind.send("hide", false).await);
    assert!(ind.child.is_none() && !ind.off);
    // A child that failed keeps the indicator off.
    let mut ind = exited_indicator("false").await;
    assert!(!ind.send("show x", true).await);
    assert!(ind.child.is_none() && ind.off);
    assert!(!ind.spawn());
}

#[test]
fn raised_window_is_found_by_title_or_as_the_only_one() {
    let w = |n: &str, a: bool| (n.to_string(), a);
    // Kate's frame name spaces the dash differently from KWin's caption.
    let seen = [w("a.txt  — Kate", true), w("b.txt  — Kate", true)];
    assert_eq!(active_index("b.txt — Kate", &seen), Some(1));
    // The window that was in front still says ACTIVE: not yet.
    let seen = [w("a.txt — Kate", true), w("b.txt — Kate", false)];
    assert_eq!(active_index("b.txt — Kate", &seen), None);
    // One window: its ACTIVE state is enough, whatever its name.
    assert_eq!(active_index("Mozilla Firefox", &[w("x", true)]), Some(0));
    assert_eq!(active_index("Mozilla Firefox", &[w("x", false)]), None);
    assert_eq!(active_index("x", &[]), None);
}

#[test]
fn client_app_name_prefers_atspi_name_by_pid() {
    let names = HashMap::from([(4242, "kate".to_string()), (6161, "Firefox".to_string())]);
    let kate = json!({"pid": 4242, "class": "org.kde.kate"});
    let firefox = json!({"pid": 6161, "class": "firefox"});
    // No accessibility: fall back to the window class.
    let xterm = json!({"pid": 5151, "class": "XTerm"});
    assert_eq!(LinuxBackend::client_app_name(&names, &kate), "kate");
    assert_eq!(LinuxBackend::client_app_name(&names, &firefox), "firefox");
    assert_eq!(LinuxBackend::client_app_name(&names, &xterm), "xterm");
    assert_eq!(LinuxBackend::client_app_name(&names, &json!({})), "");
}

#[test]
fn a_screenshot_target_is_named_by_its_process_then_its_class() {
    let names = HashMap::from([(4242, "Firefox".to_string())]);
    let frame = |pid: Option<u32>, handle: Option<&str>| kwin::Frame {
        area: (1.0, 2.0, 30.0, 40.0),
        client: Some((1.0, 12.0)),
        handle: handle.map(str::to_string),
        pid,
        caption: "Inbox".into(),
        class: "org.mozilla.firefox".into(),
    };
    let t = kde_target(&names, frame(Some(4242), Some("{a-b}"))).unwrap();
    assert_eq!(t.app, "firefox");
    assert_eq!(t.handle, "{a-b}");
    assert_eq!(t.area, Some((1.0, 2.0, 30.0, 40.0)));
    assert_eq!(t.client, Some((1.0, 12.0)));
    assert_eq!(t.describe(), "'Inbox' (class 'org.mozilla.firefox')");
    // Without accessibility (or a pid): the class, which the user can
    // allowlist.
    assert!(!t.by_class);
    let t = kde_target(&names, frame(None, Some("{a-b}"))).unwrap();
    assert_eq!((t.app.as_str(), t.by_class), ("org.mozilla.firefox", true));
    // A Flatpak's window: named by the AT-SPI window of that title.
    assert!(same_caption("Inbox", "Inbox"));
    assert!(same_caption("Inbox — Telegram", "Inbox"));
    assert!(!same_caption("Inboxes", "Inbox"));
    assert!(!same_caption("Inbox", ""));
    // No handle: nothing to capture this window by.
    let e = kde_target(&names, frame(Some(4242), None)).unwrap_err();
    assert!(
        e.contains("no capture handle") && e.contains("'Inbox'"),
        "{e}"
    );
    let c = json!({"pid": 4242, "class": "firefox", "title": "Inbox",
                   "address": "0x55", "at": [10, 20], "size": [300, 200]});
    let t = hypr_target(&names, &c);
    assert_eq!(
        (t.app.as_str(), t.handle.as_str(), t.area),
        ("firefox", "0x55", Some((10.0, 20.0, 300.0, 200.0)))
    );
}

#[test]
fn a_capture_of_whatever_is_in_front_needs_the_checked_window_there() {
    let t = ShotTarget {
        caption: "Inbox".into(),
        handle: "{a}".into(),
        ..ShotTarget::default()
    };
    assert!(still_target(&t, Some("{a}")).is_ok());
    let e = still_target(&t, Some("{b}")).unwrap_err();
    assert!(e.contains("changed from 'Inbox'"), "{e}");
    assert!(still_target(&t, None).is_err());
}

#[test]
fn a_capture_tool_failure_says_why() {
    use std::os::unix::process::ExitStatusExt;
    let (path, file) = temp_png().unwrap();
    drop(file);
    let out = |code: i32, err: &str| {
        Ok(std::process::Output {
            status: std::process::ExitStatus::from_raw(code << 8),
            stdout: Vec::new(),
            stderr: err.as_bytes().to_vec(),
        })
    };
    let missing = Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    assert_eq!(
        tool_wrote("grim", missing, &path).unwrap_err(),
        "grim is not installed"
    );
    let e = tool_wrote("spectacle", out(1, "cannot connect\n"), &path).unwrap_err();
    assert!(
        e.starts_with("spectacle failed (") && e.ends_with("): cannot connect"),
        "{e}"
    );
    // Success with an empty file is no image; the file goes.
    let (path, file) = temp_png().unwrap();
    drop(file);
    assert_eq!(
        tool_wrote("grim", out(0, ""), &path).unwrap_err(),
        "grim wrote no image"
    );
    assert!(!path.exists());
    let (path, file) = temp_png().unwrap();
    drop(file);
    std::fs::write(&path, b"png").unwrap();
    assert!(tool_wrote("grim", out(0, ""), &path).is_ok());
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn names_by_pid_keeps_the_first_app_of_a_process() {
    let app = |bus: &str| Obj::new(bus, OwnedObjectPath::try_from(APP_ROOT).unwrap());
    let apps = vec![
        (Some(7), app(":1.1"), "kate".to_string(), Vec::new()),
        (Some(7), app(":1.2"), "other".to_string(), Vec::new()),
        (None, app(":1.3"), "sandboxed".to_string(), Vec::new()),
    ];
    let names = LinuxBackend::names_by_pid(&apps);
    assert_eq!(names, HashMap::from([(7, "kate".to_string())]));
}

/// Read-only timing of the reads an effect fingerprint makes, on the
/// live desktop: `cargo test --release -- --ignored --nocapture fingerprint_timing`.
#[test]
#[ignore]
fn fingerprint_timing() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let b = LinuxBackend::new().await.unwrap();
        let time = |name: &str, t: std::time::Instant, n: u32| {
            let ms = t.elapsed().as_secs_f64() * 1000.0 / f64::from(n);
            println!("{name}: {ms:.2} ms");
        };
        let n = 20;
        let _ = b.list_apps().await;
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(b.list_apps().await);
        }
        time("list_apps", t, n);
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(b.active_app().await);
        }
        time("active_app", t, n);
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(b.focused().await);
        }
        time("focused", t, n);
        let t = std::time::Instant::now();
        for _ in 0..n {
            std::hint::black_box(tokio::join!(b.list_apps(), b.focused()));
        }
        time("list_apps + focused", t, n);
        let apps = b.list_apps().await;
        println!(
            "{} apps, {} windows",
            apps.len(),
            apps.iter().map(|a| a.windows.len()).sum::<usize>()
        );
    });
}
