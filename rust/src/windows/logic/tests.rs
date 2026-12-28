//! Tests of the Windows backend's pure parts; they also run on Linux.

use super::clip_formats::{
    ClipKind, HINT_CLOUD, HINT_EXCLUDE, HINT_HISTORY, HINT_VIEWER_IGNORE, Keep, classify,
    clipboard_text, clipboard_units, content_names, keep_format, standard_format, until_nul,
};
use super::file_dialog::{DialogPart, dialog_part, single_line_edit};
use super::geometry::{
    Rect, bgra_to_rgb, borders, center, display_name, dpi_scale, inset, wanted_frame, window_pos,
    workspace_to_screen,
};
use super::keys::{
    KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, KeyEv, VK_RETURN, VK_TAB,
    combo_events, parse_combo, unicode_per_char, vk,
};
use super::programs::{
    app_path_value, command_args, exe_file, exe_stem, exit_code, expand_env, find_program,
    handoff_exit, program_dirs,
};
use super::props::{
    LEAF_NODE, PARTIALLY_EXPANDED, Props, TOGGLE_ON, hit_is_part, hit_owner, role_name, web_toolkit,
};
use super::store::{
    StoreMatch, manifest_apps, manifest_hosted, package_family, pick_store, store_rank,
};
use super::text::{preview, unix_newlines};
use super::window_list::{listed_window, pick_window, window_allowed, window_matches};

#[test]
fn only_single_line_edits_get_their_text_replaced() {
    assert!(single_line_edit("Edit", 0x5001_0080));
    assert!(single_line_edit("EDIT", 0));
    assert!(!single_line_edit("Edit", 0x5001_0084));
    assert!(!single_line_edit("RichEditD2DPT", 0));
    assert!(!single_line_edit("ComboBox", 0));
}

#[test]
fn file_dialog_parts_go_by_id_and_class() {
    assert_eq!(dialog_part("1001", "Edit"), Some(DialogPart::FileName));
    assert_eq!(dialog_part("1148", "Edit"), Some(DialogPart::FileName));
    assert_eq!(dialog_part("1", "Button"), Some(DialogPart::Accept));
    // The address bar, the Open dialog's ComboBox, Cancel and the
    // folder view's items are not.
    assert_eq!(dialog_part("1001", "ToolbarWindow32"), None);
    assert_eq!(dialog_part("1148", "ComboBox"), None);
    assert_eq!(dialog_part("2", "Button"), None);
    assert_eq!(dialog_part("1", "UIItem"), None);
}

#[test]
fn parses_keys_like_python() {
    assert_eq!(parse_combo("ctrl+s").unwrap(), vec![0x11, b'S' as u16]);
    assert_eq!(
        parse_combo("Ctrl + Shift + F5").unwrap(),
        vec![0x11, 0x10, 0x74]
    );
    assert_eq!(parse_combo("f24").unwrap(), vec![0x87]);
    assert_eq!(parse_combo("alt+4").unwrap(), vec![0x12, b'4' as u16]);
    assert_eq!(parse_combo("pgdn").unwrap(), vec![0x22]);
    assert_eq!(parse_combo("ctrl+F25").unwrap_err(), "unknown key 'F25'");
    assert_eq!(parse_combo("f").unwrap(), vec![b'F' as u16]);
    assert_eq!(parse_combo("f0").unwrap_err(), "unknown key 'f0'");
    assert_eq!(parse_combo("ctrl+ö").unwrap_err(), "unknown key 'ö'");
    assert!(parse_combo("ctrl+nosuchkey").is_err());
    for name in ["pageup", "page_up", "Page-Up", "pgup", "prior"] {
        assert_eq!(vk(name), Ok(0x21), "{name}");
    }
    for name in ["pagedown", "Page_Down", "pgdn", "pgdown", "next"] {
        assert_eq!(vk(name), Ok(0x22), "{name}");
    }
    assert_eq!(parse_combo("ctrl+page_down").unwrap(), vec![0x11, 0x22]);
    assert_eq!(vk("caps_lock"), Ok(0x14));
    // The context-menu key (VK_APPS), as main's "menu" means it.
    assert_eq!(vk("Menu"), Ok(0x5D));
    assert_eq!(vk("_"), Err("unknown key '_'".into()));
}

#[test]
fn combo_releases_in_reverse_with_extended_flags() {
    let (downs, ups) = combo_events(&parse_combo("ctrl+home").unwrap());
    assert_eq!(
        downs,
        vec![
            KeyEv {
                vk: 0x11,
                scan: 0,
                flags: 0
            },
            KeyEv {
                vk: 0x24,
                scan: 0,
                flags: KEYEVENTF_EXTENDEDKEY
            }
        ]
    );
    assert_eq!(
        ups,
        vec![
            KeyEv {
                vk: 0x24,
                scan: 0,
                flags: KEYEVENTF_EXTENDEDKEY | KEYEVENTF_KEYUP
            },
            KeyEv {
                vk: 0x11,
                scan: 0,
                flags: KEYEVENTF_KEYUP
            }
        ]
    );
}

#[test]
fn unicode_typing_sends_one_char_at_a_time() {
    let b = unicode_per_char("ğ😀\r\n\t");
    assert_eq!(b.len(), 4);
    assert_eq!(
        b[0],
        vec![
            KeyEv {
                vk: 0,
                scan: 0x011F,
                flags: KEYEVENTF_UNICODE
            },
            KeyEv {
                vk: 0,
                scan: 0x011F,
                flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
            }
        ]
    );
    // A surrogate pair goes down together, then up.
    let scans: Vec<(u16, u32)> = b[1].iter().map(|e| (e.scan, e.flags)).collect();
    assert_eq!(
        scans,
        vec![
            (0xD83D, KEYEVENTF_UNICODE),
            (0xDE00, KEYEVENTF_UNICODE),
            (0xD83D, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP),
            (0xDE00, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)
        ]
    );
    assert_eq!(
        b[2],
        vec![
            KeyEv {
                vk: VK_RETURN,
                scan: 0,
                flags: 0
            },
            KeyEv {
                vk: VK_RETURN,
                scan: 0,
                flags: KEYEVENTF_KEYUP
            }
        ]
    );
    assert_eq!(b[3][0].vk, VK_TAB);
    assert!(unicode_per_char("").is_empty());
}

#[test]
fn clipboard_formats_classify_like_linux_types() {
    let f = |v: &[(u32, &str)]| -> Vec<(u32, String)> {
        v.iter().map(|(i, n)| (*i, n.to_string())).collect()
    };
    assert_eq!(classify(&[]), ClipKind::Empty);
    // Only the history opt-outs left: nothing to read.
    assert_eq!(
        classify(&f(&[(0xC100, HINT_HISTORY), (0xC101, HINT_CLOUD)])),
        ClipKind::Empty
    );
    assert_eq!(
        classify(&f(&[
            (13, "CF_UNICODETEXT"),
            (16, "CF_LOCALE"),
            (1, "CF_TEXT")
        ])),
        ClipKind::Text { secret: false }
    );
    assert_eq!(
        classify(&f(&[(0xC0AA, HINT_EXCLUDE), (13, "CF_UNICODETEXT")])),
        ClipKind::Text { secret: true }
    );
    assert_eq!(
        classify(&f(&[(0xC0AA, HINT_VIEWER_IGNORE), (1, "CF_TEXT")])),
        ClipKind::Text { secret: true }
    );
    // Explorer's copy also offers names as text: files win.
    assert_eq!(
        classify(&f(&[
            (15, "CF_HDROP"),
            (0xC00F, "FileNameW"),
            (13, "CF_UNICODETEXT")
        ])),
        ClipKind::Files
    );
    assert_eq!(
        classify(&f(&[(8, "CF_DIB"), (0xC101, HINT_CLOUD), (17, "CF_DIBV5")])),
        ClipKind::Other(vec!["CF_DIB".into(), "CF_DIBV5".into()])
    );
    // OLE's own formats alone: emptied through OLE.
    assert_eq!(
        classify(&f(&[(0xC009, "DataObject"), (0xC013, "Ole Private Data")])),
        ClipKind::Empty
    );
    assert_eq!(
        content_names(&f(&[(0xC009, "DataObject"), (15, "CF_HDROP")])),
        vec!["CF_HDROP".to_string()]
    );
    assert_eq!(standard_format(17), Some("CF_DIBV5"));
    assert_eq!(standard_format(0xC000), None);
}

#[test]
fn saving_keeps_memory_formats_and_names_the_rest() {
    let word = [13, 1, 7, 16, 0xC0F0, 0xC0F1, 14, 3, 0xC0F2];
    assert_eq!(keep_format(13, "CF_UNICODETEXT", &word), Keep::Copy);
    assert_eq!(keep_format(1, "CF_TEXT", &word), Keep::Derived);
    assert_eq!(keep_format(7, "CF_OEMTEXT", &word), Keep::Derived);
    assert_eq!(keep_format(16, "CF_LOCALE", &word), Keep::Copy);
    assert_eq!(keep_format(0xC0F0, "HTML Format", &word), Keep::Copy);
    assert_eq!(keep_format(0xC0F1, "Rich Text Format", &word), Keep::Copy);
    assert_eq!(keep_format(14, "CF_ENHMETAFILE", &word), Keep::Lost);
    assert_eq!(keep_format(3, "CF_METAFILEPICT", &word), Keep::Derived);
    assert_eq!(keep_format(0xC0F2, "DataObject", &word), Keep::Derived);
    // CF_TEXT alone is the data itself.
    assert_eq!(keep_format(1, "CF_TEXT", &[1]), Keep::Copy);
    // An image: the DIB is kept, the bitmap made from it again.
    let image = [8, 2, 17];
    assert_eq!(keep_format(8, "CF_DIB", &image), Keep::Copy);
    assert_eq!(keep_format(17, "CF_DIBV5", &image), Keep::Copy);
    assert_eq!(keep_format(2, "CF_BITMAP", &image), Keep::Derived);
    assert_eq!(keep_format(2, "CF_BITMAP", &[2]), Keep::Lost);
    assert_eq!(keep_format(15, "CF_HDROP", &[15]), Keep::Copy);
    assert_eq!(keep_format(0x80, "CF_OWNERDISPLAY", &[0x80]), Keep::Lost);
    assert_eq!(keep_format(0x250, "format 592", &[0x250]), Keep::Lost);
}

#[test]
fn clipboard_text_round_trips_with_crlf() {
    let units = clipboard_units("a\nb\r\nç😀");
    assert_eq!(units.last(), Some(&0));
    assert_eq!(String::from_utf16_lossy(until_nul(&units)), "a\r\nb\r\nç😀");
    assert_eq!(clipboard_text(&units, 100), ("a\nb\nç😀".into(), false));
    assert_eq!(clipboard_text(&units, 3), ("a\nb".into(), true));
    // Data past the NUL (GlobalSize rounds up) is not text.
    assert_eq!(
        clipboard_text(&[104, 105, 0, 120, 120], 10),
        ("hi".into(), false)
    );
    assert_eq!(clipboard_text(&[], 10), (String::new(), false));
}

#[test]
fn roles_match_uiautomation_names() {
    assert_eq!(role_name(50000), Some("button"));
    assert!(hit_is_part("text", "7"));
    assert!(hit_is_part("button", " "));
    assert!(!hit_is_part("button", "Yedi"));
    assert!(hit_owner("button") && hit_owner("hyperlink"));
    assert!(!hit_owner("pane") && !hit_owner("window"));
    assert_eq!(role_name(50004), Some("edit"));
    assert_eq!(role_name(50011), Some("menuitem"));
    assert_eq!(role_name(50030), Some("document"));
    assert_eq!(role_name(50032), Some("window"));
    assert_eq!(role_name(50033), Some("pane"));
    assert_eq!(role_name(50040), Some("appbar"));
    assert_eq!(role_name(50041), None);
    assert_eq!(role_name(0), None);
}

#[test]
fn exe_stem_matches_pathlib() {
    assert_eq!(exe_stem(r"C:\Windows\System32\Notepad.EXE"), "notepad");
    assert_eq!(
        exe_stem(r"C:\Program Files\Mozilla Firefox\firefox.exe"),
        "firefox"
    );
    assert_eq!(exe_stem(r"C:\x\archive.tar.exe"), "archive.tar");
    assert_eq!(exe_stem(r"C:\x\noext"), "noext");
    assert_eq!(exe_stem(""), "");
}

#[test]
fn previews_are_single_line() {
    assert_eq!(preview("a\r\nb\nc\rd", 80), "a\nb\nc\nd");
    assert_eq!(preview("a\r\nb", 2), "a\n");
    assert_eq!(preview("çğüşöı", 3), "çğü");
    assert_eq!(unix_newlines("a\r\nb\rc\n"), "a\nb\nc\n");
}

fn edit() -> Props {
    Props {
        control_type: 50004,
        offscreen: false,
        focusable: true,
        text: true,
        ..Default::default()
    }
}

#[test]
fn states_follow_python_order() {
    let mut p = edit();
    p.focused = true;
    assert_eq!(p.states(0), vec!["focused", "editable"]);
    p.enabled = false;
    assert_eq!(p.states(0), vec!["focused", "disabled"]);

    let mut w = Props {
        control_type: 50032,
        hwnd: 42,
        ..Default::default()
    };
    assert_eq!(w.states(42), vec!["active"]);
    assert!(w.states(7).is_empty());
    w.hwnd = 0;
    assert!(w.states(0).is_empty());

    let mut c = Props {
        control_type: 50002,
        toggle: true,
        toggle_state: TOGGLE_ON,
        select: true,
        selected: true,
        expand: true,
        expand_state: PARTIALLY_EXPANDED,
        value: true,
        read_only: false,
        ..Default::default()
    };
    assert_eq!(
        c.states(0),
        vec!["checked", "selected", "expanded", "editable"]
    );
    c.toggle = false;
    c.read_only = true;
    assert_eq!(c.states(0), vec!["selected", "expanded"]);
}

#[test]
fn password_edits_are_password_text() {
    let mut p = edit();
    p.password = true;
    assert_eq!(p.role(), "password text");
    assert_eq!(p.states(0), vec!["editable"]);
    let doc = Props {
        control_type: 50030,
        password: true,
        ..Default::default()
    };
    assert_eq!(doc.role(), "document");
}

#[test]
fn value_pattern_wins_over_text_pattern() {
    let mut p = edit();
    assert!(p.wants_document_text());
    assert_eq!(p.value_preview(80), None);
    p.value = true;
    p.value_text = "x\ny".into();
    assert!(!p.wants_document_text());
    assert_eq!(p.value_preview(80).as_deref(), Some("x\ny"));
    let label = Props {
        control_type: 50020,
        text: true,
        ..Default::default()
    };
    assert!(!label.wants_document_text());
}

#[test]
fn actions_follow_python_table() {
    let p = Props {
        invoke: true,
        toggle: true,
        expand: true,
        select: true,
        legacy: true,
        default_action: "Press".into(),
        ..Default::default()
    };
    assert_eq!(
        p.actions(),
        vec!["invoke", "toggle", "expand", "collapse", "select"]
    );
    let p = Props {
        legacy: true,
        default_action: "Press".into(),
        ..Default::default()
    };
    assert_eq!(p.actions(), vec!["default"]);
    let p = Props {
        legacy: true,
        ..Default::default()
    };
    assert!(p.actions().is_empty());
    // A menu entry opening a submenu expands by default; a leaf node
    // has nothing to expand.
    let entry = Props {
        control_type: 50011,
        invoke: true,
        expand: true,
        ..Default::default()
    };
    assert_eq!(entry.actions(), vec!["expand", "collapse", "invoke"]);
    let leaf = Props {
        expand_state: LEAF_NODE,
        ..entry.clone()
    };
    assert_eq!(leaf.actions(), vec!["invoke"]);
    let button = Props {
        control_type: 50000,
        ..entry
    };
    assert_eq!(button.actions(), vec!["invoke", "expand", "collapse"]);
}

#[test]
fn center_floors_like_python() {
    assert_eq!(center(0, 0, 5, 3), Some((2, 1)));
    assert_eq!(center(-10, -10, -5, -7), Some((-8, -9)));
    assert_eq!(center(0, 0, 0, 3), None);
}

#[test]
fn bgra_to_rgb_drops_alpha() {
    assert_eq!(
        bgra_to_rgb(&[1, 2, 3, 255, 4, 5, 6, 0]),
        vec![3, 2, 1, 6, 5, 4]
    );
}

#[test]
fn shell_and_hidden_windows_are_not_listed() {
    assert!(listed_window(true, false, false, "Notepad", "a - Notepad"));
    assert!(!listed_window(
        true,
        false,
        false,
        "Progman",
        "Program Manager"
    ));
    assert!(!listed_window(true, false, false, "Shell_TrayWnd", "x"));
    assert!(!listed_window(
        true,
        true,
        false,
        "ApplicationFrameWindow",
        "Calc"
    ));
    assert!(!listed_window(false, false, false, "Notepad", "a"));
    assert!(!listed_window(true, false, true, "Notepad", "a"));
    assert!(!listed_window(true, false, false, "Notepad", "  "));
}

#[test]
fn windows_match_title_app_or_hosted_app() {
    assert!(window_matches("", "x", "notepad", ""));
    assert!(window_matches(
        "hesap",
        "Hesap Makinesi",
        "applicationframehost",
        ""
    ));
    assert!(window_matches(
        "calc",
        "Hesap",
        "applicationframehost",
        "calculatorapp"
    ));
    assert!(!window_matches("calc", "Hesap", "applicationframehost", ""));
    let allowed = vec!["calculatorapp".to_string()];
    assert!(window_allowed(
        &allowed,
        "applicationframehost",
        "calculatorapp"
    ));
    assert!(!window_allowed(&allowed, "applicationframehost", ""));
    assert!(!window_allowed(&[String::new()], "notepad", ""));
    // The frame's name reaches only frames that host no app.
    let frame = vec!["applicationframehost".to_string()];
    assert!(!window_allowed(
        &frame,
        "applicationframehost",
        "calculatorapp"
    ));
    assert!(window_allowed(&frame, "applicationframehost", ""));
}

#[test]
fn the_active_match_is_picked_else_the_topmost() {
    assert_eq!(pick_window(&[false, true]), Some(1));
    assert_eq!(pick_window(&[false, false]), Some(0));
    assert_eq!(pick_window(&[]), None);
}

#[test]
fn invisible_borders_are_added_to_the_frame_asked_for() {
    let r = |left, top, right, bottom| Rect {
        left,
        top,
        right,
        bottom,
    };
    let window = r(93, 80, 907, 587);
    let frame = r(100, 80, 900, 580);
    let b = borders(window, frame);
    assert_eq!(b, r(7, 0, 7, 7));
    let want = wanted_frame(frame, Some(200.0), None, None, Some(300.0));
    assert_eq!(want, (200, 80, 800, 300));
    assert_eq!(window_pos(want, b), (193, 80, 814, 307));
    assert_eq!(inset(window, b), frame);
    assert_eq!(wanted_frame(frame, None, None, Some(0.0), None).2, 1);
}

#[test]
fn workspace_rects_move_by_the_work_area_offset() {
    let r = |left, top, right, bottom| Rect {
        left,
        top,
        right,
        bottom,
    };
    let mon = r(0, 0, 1920, 1080);
    let work = r(0, 40, 1920, 1080); // taskbar on top
    assert_eq!(
        workspace_to_screen(r(10, 10, 110, 60), work, mon),
        r(10, 50, 110, 100)
    );
}

#[test]
fn monitors_are_named_and_scaled() {
    assert_eq!(display_name("\\\\.\\DISPLAY1"), "DISPLAY1");
    assert_eq!(display_name("DISPLAY2"), "DISPLAY2");
    assert_eq!(dpi_scale(96), 1.0);
    assert_eq!(dpi_scale(144), 1.5);
    assert_eq!(dpi_scale(120), 1.25);
    assert_eq!(dpi_scale(0), 1.0);
}

#[test]
fn launch_finds_app_paths_then_path_then_the_windows_folders() {
    use std::path::{Path, PathBuf};
    assert_eq!(exe_file("notepad"), "notepad.exe");
    assert_eq!(exe_file("Foo.EXE"), "Foo.EXE");
    let env = |k: &str| match k {
        "ProgramFiles" => Some(r"C:\Program Files".to_string()),
        _ => None,
    };
    assert_eq!(
        app_path_value(r#" "%ProgramFiles%\Edge\msedge.exe" "#, env).as_deref(),
        Some(r"C:\Program Files\Edge\msedge.exe")
    );
    assert_eq!(app_path_value("\"\"", env), None);
    assert_eq!(expand_env("%NOPE%\\a%%b%", env), "%NOPE%\\a%%b%");
    assert_eq!(expand_env("x%ProgramFiles%y", env), r"xC:\Program Filesy");
    let path = [
        PathBuf::from(r"C:\WINDOWS\system32"),
        PathBuf::from(r"C:\Users\a\AppData\Local\Microsoft\WindowsApps"),
        PathBuf::from(""),
    ];
    let dirs = program_dirs(&path, Some(r"C:\WINDOWS"));
    // System32 is on PATH already (other case): listed once.
    assert_eq!(
        dirs,
        [
            PathBuf::from(r"C:\WINDOWS\system32"),
            PathBuf::from(r"C:\Users\a\AppData\Local\Microsoft\WindowsApps"),
            PathBuf::from(r"C:\WINDOWS"),
        ]
    );
    let have = |p: &Path| {
        let s = p.to_string_lossy();
        s.ends_with("WindowsApps/mspaint.exe")
            || s.ends_with("WindowsApps\\mspaint.exe")
            || s.contains("Edge")
    };
    let edge = Some(r"C:\Program Files\Edge\msedge.exe".to_string());
    assert_eq!(
        find_program("msedge.exe", edge, &dirs, have),
        Some(PathBuf::from(r"C:\Program Files\Edge\msedge.exe"))
    );
    // An App Paths entry naming a missing file or a script is skipped.
    let script = Some(r"C:\Program Files\Edge\run.cmd".to_string());
    assert_eq!(find_program("x.exe", script, &dirs, have), None);
    let paint = find_program("mspaint.exe", None, &dirs, have).unwrap();
    assert!(paint.starts_with(&dirs[1]), "{paint:?}");
    assert_eq!(find_program("nosuch.exe", None, &dirs, have), None);
}

#[test]
fn store_apps_come_from_their_manifest() {
    let xml = r#"<?xml version="1.0"?><Package><Identity Name="Microsoft.WindowsCalculator"
            Publisher="CN=Microsoft" Version="11.2607.0.0" ProcessorArchitecture="x64"/>
            <Applications>
              <Application Id="App" Executable="CalculatorApp.exe" EntryPoint="Calculator.App"
                desktop4:SupportsMultipleInstances="true">
              </Application>
              <Application Id='Second' Executable='Tools\Other.exe'/>
            </Applications></Package>"#;
    let (name, apps) = manifest_apps(xml);
    assert_eq!(name, "Microsoft.WindowsCalculator");
    assert_eq!(
        apps,
        [
            ("App".to_string(), "CalculatorApp.exe".to_string()),
            ("Second".to_string(), r"Tools\Other.exe".to_string())
        ]
    );
    assert_eq!(manifest_apps("<Package/>"), (String::new(), vec![]));
}

#[test]
fn hosted_apps_are_the_uwp_ones() {
    let xml = r#"<Applications>
            <Application Id="App" Executable="CalculatorApp.exe" EntryPoint="Calculator.App">
              <uap:VisualElements DisplayName="Calc" AppListEntry="default"/>
            </Application>
            <Application Id="N" Executable="Notepad\Notepad.exe"
                EntryPoint="Windows.FullTrustApplication"></Application>
            <Application Id="P" Executable="P.exe" uap10:RuntimeBehavior="packagedClassicApp">
            </Application>
            <Application Id="Again" Executable="calculatorapp.exe" EntryPoint="X"/>
            <Application Id="NoExe" EntryPoint="Y"></Application>
            <Application Id="Hidden" Executable="Broker.exe" EntryPoint="Z">
              <uap:VisualElements AppListEntry="none" DisplayName="B"/>
            </Application>
            <Application Id="T" Executable="$targetnametoken$.exe" EntryPoint="Z"/>
        </Applications>"#;
    assert_eq!(manifest_hosted(xml), vec!["calculatorapp"]);
    assert_eq!(
        package_family("Microsoft.WindowsCalculator_11.2607.0.0_x64__8wekyb3d8bbwe").as_deref(),
        Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe")
    );
    assert_eq!(package_family("NoUnderscore"), None);
    let calc = "Microsoft.WindowsCalculator";
    assert_eq!(
        store_rank("calculatorapp", calc, "CalculatorApp.exe"),
        Some(0)
    );
    assert_eq!(
        store_rank("mspaint", "Microsoft.Paint", r"PaintApp\mspaint.exe"),
        Some(0)
    );
    assert_eq!(store_rank("paint", "Microsoft.Paint", "x.exe"), Some(1));
    assert_eq!(store_rank("calculator", calc, ""), Some(2));
    assert_eq!(store_rank("calc", calc, "CalculatorApp.exe"), Some(2));
    assert_eq!(store_rank("app", calc, "CalculatorApp.exe"), None);
    assert_eq!(store_rank("paint", calc, "CalculatorApp.exe"), None);
}

#[test]
fn a_store_app_matched_by_package_name_must_be_the_only_one() {
    let m = |rank, package: &str, executable: &str, aumid: &str| StoreMatch {
        rank,
        package: package.into(),
        executable: executable.into(),
        aumid: aumid.into(),
    };
    assert_eq!(pick_store("x", &[]), Ok(None));
    let calc = [m(
        2,
        "Microsoft.WindowsCalculator",
        "CalculatorApp.exe",
        "C!App",
    )];
    assert_eq!(pick_store("calculator", &calc), Ok(Some("C!App".into())));
    let xbox = [
        m(2, "Microsoft.Xbox.TCUI", "TCUI-App.exe", "T!App"),
        m(2, "Microsoft.XboxGamingOverlay", "GameBar.exe", "G!App"),
    ];
    let e = pick_store("xbox", &xbox).unwrap_err();
    assert!(e.contains("several Store apps"), "{e}");
    assert!(e.contains("gamebar (Microsoft.XboxGamingOverlay)"), "{e}");
    // A better rank decides; an exact executable always does.
    let mixed = [
        m(2, "Microsoft.Xbox.TCUI", "TCUI-App.exe", "T!App"),
        m(1, "Microsoft.Xbox", "", "X!App"),
    ];
    assert_eq!(pick_store("xbox", &mixed), Ok(Some("X!App".into())));
    let exact = [
        m(0, "A", "gamebar.exe", "A!1"),
        m(0, "B", "gamebar.exe", "B!1"),
    ];
    assert_eq!(pick_store("gamebar", &exact), Ok(Some("A!1".into())));
}

#[test]
fn launch_args_are_quoted_for_the_command_line() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(
        command_args(&s(&[r"C:\mcp\a.txt", "-x"])),
        r"C:\mcp\a.txt -x"
    );
    assert_eq!(
        command_args(&s(&[r"C:\My Files\", "", r#"say "hi""#, r"a\\"])),
        r#""C:\My Files\\" "" "say \"hi\"" a\\"#
    );
    assert_eq!(command_args(&s(&[r#"a\"b"#])), r#""a\\\"b""#);
}

#[test]
fn quick_exits_with_0_or_1_are_hand_offs() {
    assert!(handoff_exit(Some(0)));
    // explorer.exe <folder> exits with 1 after the shell opened it.
    assert!(handoff_exit(Some(1)));
    assert!(!handoff_exit(Some(2)));
    assert!(!handoff_exit(Some(-1073741819)));
    assert!(!handoff_exit(None));
    assert_eq!(exit_code(2), "2");
    assert_eq!(exit_code(0xC000_0005), "0xC0000005");
}

#[test]
fn web_toolkit_by_framework_or_window_class() {
    assert_eq!(web_toolkit("Chrome", "Chrome_WidgetWin_1"), "chromium");
    // The top-level window says Win32; its class says Chromium.
    assert_eq!(web_toolkit("Win32", "Chrome_WidgetWin_1"), "chromium");
    assert_eq!(web_toolkit("Gecko", ""), "gecko");
    assert_eq!(web_toolkit("Win32", "MozillaWindowClass"), "gecko");
    assert_eq!(web_toolkit("XAML", "ApplicationFrameWindow"), "");
    assert_eq!(web_toolkit("Win32", "Notepad"), "");
}
