//! screenshot: marks, regions, which window is captured.

use std::time::{Duration, Instant};

use serde_json::json;

use crate::server::paths::home_dir;
use crate::server::tests::fake::{FAKE_WINDOWS, fake_node};
use crate::server::tests::support::{
    call_tool, fake_reads, local, prefetches, reply_text, session, set_active,
};
use crate::server::tools::screenshot::{ShotMap, region_frac};
use crate::{shot, takeover};

#[test]
fn screenshot_pixels_map_to_scaled_screen_points() {
    // 125 % scaling: a 1920x1080 image of a window at (0,0), 1536x864.
    let map = ShotMap::new((1920, 1080), (0.0, 0.0, 1536.0, 864.0)).unwrap();
    assert_eq!(map.to_screen(867, 655), (694, 524));
    assert_eq!(map.to_screen(0, 0), (0, 0));
    // Unscaled window away from the origin.
    let map = ShotMap::new((800, 600), (100.0, 50.0, 800.0, 600.0)).unwrap();
    assert_eq!(map.to_screen(10, 20), (110, 70));
    assert_eq!(ShotMap::new((0, 600), (0.0, 0.0, 800.0, 600.0)), None);
}

#[test]
fn screenshot_save_to_writes_a_new_png_and_refuses_bad_paths() {
    local(async {
        let mut s = session("saveto");
        // Refused before anything is captured.
        for (path, want) in [
            ("shot.png", "not absolute"),
            ("/etc/shot.png", "inside the home folder"),
            ("~/shot.jpg", ".png"),
        ] {
            let r = call_tool(&mut s, 2, "screenshot", json!({"save_to": path})).await;
            assert!(reply_text(&r).contains(want), "{path}: {r}");
        }
        let Some(home) = home_dir() else { return };
        let dir = home
            .join(".cache")
            .join(format!("desktop-mcp-test-saveto-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
        let file = dir.join("a.png");
        let a = json!({"save_to": file.display().to_string(), "max_size": 100});
        let r = call_tool(&mut s, 3, "screenshot", a.clone()).await;
        // No image: the reply names the file, which holds the PNG.
        assert_eq!(r["result"]["content"].as_array().unwrap().len(), 1, "{r}");
        let text = reply_text(&r);
        let saved = std::fs::canonicalize(&file).unwrap();
        assert!(
            text.starts_with(&format!("{}\n100x50 px", saved.display())),
            "{text}"
        );
        assert_eq!(
            shot::read_png(&saved.display().to_string()).unwrap().width,
            100
        );
        // The capture's own file is gone.
        let own = std::env::temp_dir().join(format!(
            "desktop-mcp-test-{}-saveto.png",
            std::process::id()
        ));
        assert!(!own.exists());
        // Never over an existing file.
        let r = call_tool(&mut s, 4, "screenshot", a).await;
        assert!(reply_text(&r).contains("already exists"), "{r}");
        std::fs::remove_dir_all(&dir).unwrap();
    });
}

#[test]
fn screenshot_comes_back_inline_shrunk_and_clickable() {
    local(async {
        let mut s = session("shot");
        let r = call_tool(&mut s, 2, "screenshot", json!({"max_size": 100})).await;
        let content = &r["result"]["content"];
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.contains("100x50 px of screen area at (10,20), 400x200"),
            "{text}"
        );
        assert_eq!(content[1]["type"], "image", "{r}");
        assert_eq!(content[1]["mimeType"], "image/png");
        assert!(
            content[1]["data"]
                .as_str()
                .unwrap()
                .starts_with("iVBORw0KGgo")
        );
        // Inline, the reply names no file and leaves none behind.
        assert!(text.starts_with("100x50 px"), "{text}");
        // Pixel (50, 25) of a 4x-scaled image of an area at (10, 20).
        let r = call_tool(&mut s, 3, "mouse", json!({"image_x": 50, "image_y": 25})).await;
        let text = r["result"]["content"][0]["text"].as_str().unwrap();
        assert_eq!(text, "pointer at (212,122) in fake");
        let r = call_tool(&mut s, 4, "screenshot", json!({"inline": false})).await;
        assert_eq!(r["result"]["content"].as_array().unwrap().len(), 1, "{r}");
        // Not inline: the file on disk is the shrunk image the
        // coordinates refer to.
        let path = r["result"]["content"][0]["text"]
            .as_str()
            .unwrap()
            .lines()
            .next()
            .unwrap();
        let img = shot::read_png(path).unwrap();
        let size = format!("\n{}x{} px", img.width, img.height);
        assert!(reply_text(&r).contains(&size), "{r}");
        std::fs::remove_file(path).unwrap();
    });
}

#[test]
fn a_marked_screenshot_numbers_the_elements_to_act_on_by_id() {
    local(async {
        let mut s = session("marks");
        fake_reads(&s);
        {
            let mut n = s.nodes.borrow_mut();
            let mut label = fake_node("label", "Notes", &[]);
            label.actions.clear();
            n.insert(32, label);
            n.get_mut(&31).unwrap().name =
                "Open a file from the disk, any of the recent ones".into();
        }
        s.focus.borrow_mut().children.push(32);
        {
            // 2 screen px per image pixel: Save's box is image pixels
            // (20, 20)-(60, 30); Open's (120, 40)-(160, 50).
            let mut b = s.sem.boxes.borrow_mut();
            b.insert(30, (50.0, 60.0, 80.0, 20.0));
            b.insert(31, (250.0, 100.0, 80.0, 20.0));
            b.insert(32, (50.0, 150.0, 80.0, 20.0));
        }
        let r = call_tool(
            &mut s,
            2,
            "screenshot",
            json!({"marks": true, "inline": false}),
        )
        .await;
        let text = reply_text(&r);
        let last = text.lines().last().unwrap();
        assert_eq!(
            last,
            "marks: [1] push button 'Save', [2] push button 'Open a file from the disk, \
             any of the re…'",
            "{text}"
        );
        // The frames are on the image the reply names.
        let path = text.lines().next().unwrap();
        let img = shot::read_png(path).unwrap();
        let at = |x: usize, y: usize| img.data[(y * 200 + x) * 3..(y * 200 + x) * 3 + 3].to_vec();
        assert_eq!(at(20, 25), vec![200, 20, 60]);
        assert_eq!(at(120, 45), vec![0, 100, 190]);
        assert_eq!(at(40, 25), vec![128; 3]);
        std::fs::remove_file(path).unwrap();
        // The ids work as find's do.
        let r = call_tool(&mut s, 3, "tree", json!({"root_id": 2})).await;
        assert!(
            reply_text(&r).starts_with("[2] push button \"Open a file"),
            "{r}"
        );
        // A zoom marks only what it shows.
        let r = call_tool(
            &mut s,
            4,
            "screenshot",
            json!({"marks": true, "region": [100, 0, 100, 100]}),
        )
        .await;
        let text = reply_text(&r);
        assert!(
            text.ends_with("\nmarks: [2] push button 'Open a file from the disk, any of the re…'"),
            "{text}"
        );
        // Nothing with a box: said so, the image still sent.
        s.sem.boxes.borrow_mut().clear();
        let r = call_tool(&mut s, 5, "screenshot", json!({"marks": true})).await;
        assert!(
            reply_text(&r).ends_with("\nno marks: no interactive element with a known box in view"),
            "{r}"
        );
        assert_eq!(r["result"]["content"][1]["type"], "image", "{r}");
        // Without marks: no tree read, no line.
        let before = prefetches(&s);
        let r = call_tool(&mut s, 6, "screenshot", json!({})).await;
        assert!(!reply_text(&r).contains("marks"), "{r}");
        assert_eq!(prefetches(&s), before);
    });
}

#[test]
fn a_screenshot_of_an_element_is_a_crop_around_its_box() {
    local(async {
        let mut s = session("shot-id");
        fake_reads(&s);
        s.sem
            .boxes
            .borrow_mut()
            .insert(30, (50.0, 60.0, 80.0, 20.0));
        // [1] Save, by the marks.
        let r = call_tool(&mut s, 2, "screenshot", json!({"marks": true})).await;
        assert!(
            reply_text(&r).ends_with("marks: [1] push button 'Save'"),
            "{r}"
        );
        // Its box and 12 px around: screen (38, 48), 104x44; the 2x
        // capture's pixels (14, 14)-(66, 36), at full resolution.
        let r = call_tool(&mut s, 3, "screenshot", json!({"id": 1})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(
            reply_text(&r),
            "52x22 px of screen area at (38,48), 104x44 (element 1 and 12 px around \
             it; image_x/image_y refer to this image)"
        );
        assert_eq!(r["result"]["content"][1]["type"], "image", "{r}");
        // Its pixels map to the crop.
        let r = call_tool(
            &mut s,
            4,
            "mouse",
            json!({"image_x": 6, "image_y": 6, "clicks": 0}),
        )
        .await;
        assert!(reply_text(&r).contains("(51,61)"), "{r}");
        // Not with region; not an unknown id.
        let r = call_tool(
            &mut s,
            5,
            "screenshot",
            json!({"id": 1, "region": [0, 0, 5, 5]}),
        )
        .await;
        assert!(
            reply_text(&r).contains("pass `region` or `id`, not both"),
            "{r}"
        );
        let r = call_tool(&mut s, 6, "screenshot", json!({"id": 99})).await;
        assert!(reply_text(&r).contains("unknown id 99"), "{r}");
        // Out of the window's view, or without a box: said, no image.
        s.sem
            .boxes
            .borrow_mut()
            .insert(30, (900.0, 900.0, 10.0, 10.0));
        let r = call_tool(&mut s, 7, "screenshot", json!({"id": 1})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains("id 1 is outside the window's visible area"),
            "{r}"
        );
        s.sem.boxes.borrow_mut().clear();
        let r = call_tool(&mut s, 8, "screenshot", json!({"id": 1})).await;
        assert!(
            reply_text(&r).contains("id 1: its screen box is unknown here"),
            "{r}"
        );
        // In another window: that one is captured where it is (KDE),
        // else the call says which window to bring forward.
        s.sem
            .boxes
            .borrow_mut()
            .insert(30, (50.0, 60.0, 80.0, 20.0));
        s.nodes
            .borrow_mut()
            .insert(90, fake_node("frame", "todo.txt — Fake", &[30]));
        s.shown.parents.borrow_mut().insert(30, 90);
        s.more_windows.borrow_mut().push(90);
        let r = call_tool(&mut s, 9, "screenshot", json!({"id": 1})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains(
                "id 1 is in window 'todo.txt — Fake', not in 'notes.txt — Fake'; pass \
                 window=… to bring it to the front"
            ),
            "{r}"
        );
        s.shown.background_shots.set(true);
        let r = call_tool(&mut s, 10, "screenshot", json!({"id": 1})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(text.starts_with("52x22 px"), "{r}");
        assert!(
            text.contains("captured in background: 'todo.txt — Fake'"),
            "{r}"
        );
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // Another window of the same title: which one shows it is not
        // known, so no other window's pixels are passed off as it.
        s.nodes
            .borrow_mut()
            .insert(91, fake_node("frame", "todo.txt — Fake", &[]));
        s.more_windows.borrow_mut().push(91);
        let r = call_tool(&mut s, 11, "screenshot", json!({"id": 1})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).contains("id 1 is in window"), "{r}");
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
    });
}

#[test]
fn a_zoomed_screenshot_is_a_full_resolution_crop_and_clickable() {
    local(async {
        let mut s = session("zoom");
        let r = call_tool(&mut s, 2, "screenshot", json!({"region": [0, 0, 5, 5]})).await;
        assert!(
            reply_text(&r).contains("needs a screenshot taken first"),
            "{r}"
        );
        // 100x50 of the 400x200 area at (10, 20): 4 screen px per pixel.
        call_tool(&mut s, 3, "screenshot", json!({"max_size": 100})).await;
        // Pixels (25, 10)-(35, 15) are screen (110, 60), 40x20: the
        // 2x capture's pixels (50, 20)-(70, 30), sent as they are.
        let r = call_tool(
            &mut s,
            4,
            "screenshot",
            json!({"region": [25, 10, 10, 5], "inline": false}),
        )
        .await;
        let content = &r["result"]["content"];
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.contains("20x10 px of screen area at (110,60), 40x20 (zoom of region"),
            "{text}"
        );
        let path = text.lines().next().unwrap();
        let img = shot::read_png(path).unwrap();
        assert_eq!((img.width, img.height), (20, 10));
        // image_x/image_y now map through the zoom: 2 screen px each.
        let r = call_tool(&mut s, 5, "mouse", json!({"image_x": 5, "image_y": 5})).await;
        assert!(
            reply_text(&r).starts_with("pointer at (121,71) in fake"),
            "{r}"
        );
        // A region is read in the zoomed image's pixels; it may reach
        // past that image, into the rest of the window.
        let r = call_tool(&mut s, 6, "screenshot", json!({"region": [10, 5, 50, 50]})).await;
        assert!(
            reply_text(&r).contains("50x50 px of screen area at (130,70), 100x100"),
            "{r}"
        );
        // Off the window: refused, and the last map is gone with it.
        let r = call_tool(&mut s, 7, "screenshot", json!({"region": [500, 0, 5, 5]})).await;
        assert!(reply_text(&r).contains("outside the active window"), "{r}");
        for bad in [json!([1, 2, 3]), json!([0, 0, 0, 5]), json!("x")] {
            let r = call_tool(&mut s, 8, "screenshot", json!({ "region": bad })).await;
            assert!(reply_text(&r).contains("region must be"), "{r}");
        }
        let _ = std::fs::remove_file(path);
    });
}

#[test]
fn region_maps_back_to_the_capture_it_lies_in() {
    let map = ShotMap::new((100, 50), (10.0, 20.0, 400.0, 200.0)).unwrap();
    let want = map.area_of((25.0, 10.0, 10.0, 5.0));
    assert_eq!(want, (110.0, 60.0, 40.0, 20.0));
    let f = region_frac((10.0, 20.0, 400.0, 200.0), want).unwrap();
    assert_eq!(
        (f.x, f.y, f.w, f.h),
        (0.25, 0.2, 0.1, 0.1),
        "fractions of the capture"
    );
    // Clipped to the capture; outside it: None.
    let f = region_frac((0.0, 0.0, 100.0, 100.0), (90.0, -10.0, 20.0, 20.0)).unwrap();
    assert_eq!((f.x, f.y, f.w, f.h), (0.9, 0.0, 0.1, 0.1));
    assert_eq!(
        region_frac((0.0, 0.0, 100.0, 100.0), (100.0, 0.0, 5.0, 5.0)),
        None
    );
}

#[test]
fn a_screenshot_of_the_window_in_front_is_never_paused() {
    local(async {
        let mut s = session("shot-ungated");
        // The user is typing: input would wait, a look does not.
        s.takeover
            .user_input(Instant::now(), takeover::Device::Keyboard);
        let started = Instant::now();
        let r = call_tool(&mut s, 2, "screenshot", json!({"window": "notes"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(reply_text(&r).starts_with("200x100 px"), "{r}");
        assert!(started.elapsed() < Duration::from_millis(500));
        // A batch's last look after its input went through, while the
        // user started using the mouse; one whose window must come to
        // the front first is input: it stops there.
        for (n, window, ok) in [(3, "notes", true), (4, "todo", false)] {
            let mut s = session(&format!("shot-ungated-{n}"));
            let t = s.takeover.clone();
            tokio::task::spawn_local(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                t.user_input(Instant::now(), takeover::Device::Pointer);
            });
            let steps = json!({"steps": [
                {"tool": "key", "args": {"combo": "a", "window": "notes"}},
                {"tool": "pause", "args": {"ms": 300}},
                {"tool": "screenshot", "args": {"window": window}},
            ]});
            let r = call_tool(&mut s, n, "batch", steps).await;
            let text = reply_text(&r);
            match ok {
                true => {
                    assert_ne!(r["result"]["isError"], true, "{r}");
                    assert!(text.contains("[3] screenshot: 200x100 px"), "{r}");
                }
                false => {
                    assert_eq!(r["result"]["isError"], true, "{r}");
                    assert!(text.contains("[3] screenshot failed: interrupted"), "{r}");
                }
            }
            assert_eq!(s.active.borrow().1, FAKE_WINDOWS[1].1);
        }
    });
}

#[test]
fn a_screenshot_checks_the_window_it_captures() {
    local(async {
        let mut s = session("shot-fence");
        set_active(&s, 0);
        let r = call_tool(&mut s, 2, "screenshot", json!({})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains(
                "active window '~ : bash — Konsole' (class 'konsole') of app 'konsole' \
                 is not in"
            ),
            "{r}"
        );
        // An app without an accessibility name: its caption and class
        // tell the user what to allowlist, for input tools as well.
        *s.active.borrow_mut() = (String::new(), "Mystery".into());
        for (id, tool, args) in [
            (3, "screenshot", json!({})),
            (4, "key", json!({"combo": "a"})),
        ] {
            let r = call_tool(&mut s, id, tool, args).await;
            assert!(
                reply_text(&r).contains(
                    "active window 'Mystery' (class 'org.example.mystery') of an unknown \
                     app is not in"
                ),
                "{tool}: {r}"
            );
        }
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // Known by its class only: an allowlist entry the class
        // contains allows it ("fake" in org.example.Fake).
        *s.active.borrow_mut() = ("classy".into(), "Notes".into());
        let r = call_tool(&mut s, 5, "screenshot", json!({})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
    });
}

#[test]
fn a_background_window_is_captured_without_activating_it() {
    local(async {
        let mut s = session("shot-background");
        s.shown.background_shots.set(true);
        // The user is typing: activating would wait, a capture where
        // the window is does not.
        s.takeover
            .user_input(Instant::now(), takeover::Device::Keyboard);
        let started = Instant::now();
        let r = call_tool(&mut s, 2, "screenshot", json!({"window": "todo"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(text.starts_with("200x100 px"), "{r}");
        assert!(
            text.contains("; captured in background: 'todo.txt — Fake' is not in front"),
            "{r}"
        );
        assert!(started.elapsed() < Duration::from_millis(500));
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        assert_eq!(s.active.borrow().1, FAKE_WINDOWS[1].1);
        // Its pixels are not clicked while another window covers it.
        let mut s = session("shot-background-click");
        s.shown.background_shots.set(true);
        call_tool(&mut s, 2, "screenshot", json!({"window": "todo"})).await;
        let r = call_tool(&mut s, 3, "mouse", json!({"image_x": 50, "image_y": 25})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains(
                "the last screenshot was of 'todo.txt — Fake' in the background; pass \
                 window=… to bring it to the front first"
            ) && reply_text(&r).contains("nothing sent"),
            "{r}"
        );
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        // Once it is in front, they are.
        let r = call_tool(
            &mut s,
            4,
            "mouse",
            json!({"image_x": 50, "image_y": 25, "clicks": 0, "window": "todo"}),
        )
        .await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert_eq!(s.keys.borrow()[0], "activate todo.txt — Fake");
        // The window in front: captured as before, said as before.
        let r = call_tool(&mut s, 5, "screenshot", json!({"window": "todo"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(!reply_text(&r).contains("background"), "{r}");
    });
}

#[test]
fn a_region_is_zoomed_into_the_window_the_last_screenshot_showed() {
    local(async {
        let mut s = session("zoom-background");
        s.shown.background_shots.set(true);
        call_tool(&mut s, 2, "screenshot", json!({"window": "todo"})).await;
        // Not the window in front: the one captured, again where it is.
        let r = call_tool(&mut s, 3, "screenshot", json!({"region": [10, 10, 20, 20]})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        let text = reply_text(&r);
        assert!(
            text.contains("captured in background: 'todo.txt — Fake'")
                && text.contains("(zoom of region [10, 10, 20, 20]"),
            "{r}"
        );
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        let r = call_tool(&mut s, 4, "mouse", json!({"image_x": 5, "image_y": 5})).await;
        assert!(reply_text(&r).contains("in the background"), "{r}");
        // Where it cannot be: refused, never the front window's pixels.
        s.shown.background_shots.set(false);
        let r = call_tool(&mut s, 5, "screenshot", json!({"region": [1, 1, 5, 5]})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains(
                "region is of the screenshot of 'todo.txt — Fake', not of 'notes.txt — Fake'"
            ),
            "{r}"
        );
    });
}

#[test]
fn a_refused_background_capture_brings_the_window_forward_in_the_same_call() {
    local(async {
        let mut s = session("shot-refused");
        s.shown.background_shots.set(true);
        s.shown.refuse_behind.set(true);
        let r = call_tool(&mut s, 2, "screenshot", json!({"window": "todo"})).await;
        assert_ne!(r["result"]["isError"], true, "{r}");
        assert!(!reply_text(&r).contains("background"), "{r}");
        assert_eq!(s.keys.borrow()[0], "activate todo.txt — Fake");
    });
}

#[test]
fn a_background_capture_checks_the_window_it_captures() {
    local(async {
        let mut s = session("shot-background-fence");
        s.shown.background_shots.set(true);
        let r = call_tool(&mut s, 2, "screenshot", json!({"window": "bash"})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r).contains(
                "window '~ : bash — Konsole' (class 'konsole') of app 'konsole' is not in"
            ),
            "{r}"
        );
        assert!(s.keys.borrow().is_empty(), "{:?}", s.keys.borrow());
        assert_eq!(s.active.borrow().1, FAKE_WINDOWS[1].1);
    });
}

#[test]
fn a_failed_screenshot_says_why() {
    local(async {
        let mut s = session("shot-cause");
        *s.shown.shot_error.borrow_mut() =
            Some("grim is not installed; screenshots on Hyprland need it".into());
        let r = call_tool(&mut s, 2, "screenshot", json!({})).await;
        assert_eq!(r["result"]["isError"], true, "{r}");
        assert!(
            reply_text(&r)
                .contains("screenshot failed: grim is not installed; screenshots on Hyprland"),
            "{r}"
        );
    });
}
