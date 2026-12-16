//! Linux backend: AT-SPI for reading and acting, uinput for keyboard and
//! buttons, and the compositor (KWin or Hyprland) for windows and the cursor.

mod atspi;
mod clipboard;
mod hyprland;
mod image;
pub mod indicator;
mod indicator_draw;
mod input;
mod konsole;
mod kwin;
mod launch;
mod roles;
mod takeover;
mod terminals;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value as Json;
use tokio::io::AsyncWriteExt;
use zbus::zvariant::OwnedObjectPath;

use crate::backend::{
    Activated, AppEntry, Backend, Cache, Check, Clip, Fetch, FileDialog, Focused, Info, Launched,
    Layout, NO_AREA, NOT_ACTIVE, R, Screen, Shot, ShotTarget, Toggles, WindowChange, WindowEntry,
    WindowGeo,
};
use atspi::{A11y, Obj};
use hyprland::Hypr;
use input::Input;
use kwin::KWin;

const DEFAULT_ALLOW: &str = "\
# One AT-SPI application name per line (case-insensitive). See `apps` tool output.
# Keyboard/mouse input is only sent when the active window belongs to one of these.
firefox
chromium
google-chrome
dolphin
kate
okular
gwenview
soffice
";
const APPS_NOTE: &str = "Apps started before accessibility was enabled may need a restart \
(Chromium/Electron: --force-renderer-accessibility).";
const APPS_NOTE_HYPRLAND: &str = "Apps started before accessibility was enabled may need a \
restart (Chromium/Electron: --force-renderer-accessibility). On Hyprland, Qt apps may need \
QT_LINUX_ACCESSIBILITY_ALWAYS_ON=1 and the at-spi bus must be running in the session.";
const BORING: &[&str] = &[
    "filler",
    "panel",
    "section",
    "unknown",
    "redundant object",
    "grouping",
];
const ACTIVATE_WAIT: Duration = Duration::from_millis(500);
/// Toolkits (AT-SPI ToolkitName, lower case) whose apps send every
/// registered change event: reads of them may be kept before any was
/// heard. Others (GTK 4, Java...) only once they sent one.
const EVENT_TOOLKITS: [&str; 3] = ["qt", "gecko", "chromium"];

/// Levels `scroll_into_view` tries ScrollTo on: the element and its
/// nearest ancestors.
const SCROLL_TO_LEVELS: usize = 3;
/// Levels `scroll_container` walks up looking for a scrollable ancestor.
const SCROLL_CONTAINER_LEVELS: usize = 40;
/// Roles of what scrolls under the wheel.
const SCROLL_ROLES: [&str; 8] = [
    "scroll pane",
    "viewport",
    "list",
    "list box",
    "tree",
    "tree table",
    "table",
    "document web",
];
/// Item views: in Qt they scroll themselves, and the rows scrolled out of
/// them read neither SHOWING nor VISIBLE. In a web page they are plain
/// <ul> and <table> elements that do not scroll.
const ITEM_VIEW_ROLES: [&str; 5] = ["list", "list box", "tree", "tree table", "table"];

/// Of the ancestors `chain` (role, showing), nearest first, which one the
/// wheel scrolls the element in: the nearest showing one of SCROLL_ROLES,
/// except that an item view inside a web page gives way to the page (or
/// a scroll pane between them).
fn pick_scroll_container(chain: &[(String, bool)]) -> Option<usize> {
    let first = chain
        .iter()
        .position(|(role, showing)| *showing && SCROLL_ROLES.contains(&role.as_str()))?;
    if !ITEM_VIEW_ROLES.contains(&chain[first].0.as_str()) {
        return Some(first);
    }
    let web = chain.iter().position(|(role, _)| role == "document web");
    match web {
        Some(web) if web > first => chain[first + 1..=web]
            .iter()
            .position(|(role, showing)| {
                *showing && matches!(role.as_str(), "scroll pane" | "viewport" | "document web")
            })
            .map(|i| first + 1 + i),
        _ => Some(first),
    }
}

/// Whether an element that is not SHOWING is scrolled out of view rather
/// than hidden: still VISIBLE, or (Qt marks rows scrolled out of an item
/// view invisible) a row of an item view that is showing (`parent`: its
/// parent's role and SHOWING). A closed combo box's list is not showing.
fn scrolled_away(visible: bool, parent: Option<(&str, bool)>) -> bool {
    visible || parent.is_some_and(|(role, showing)| showing && ITEM_VIEW_ROLES.contains(&role))
}

/// The centre of the part of `pane` that lies inside `window` (both in
/// the same coordinates), moved from `pane`'s own centre: what to add to
/// that centre on screen. None when no part of it is inside.
fn clip_offset(pane: (i32, i32, i32, i32), window: (i32, i32, i32, i32)) -> Option<(i32, i32)> {
    let (px, py, pw, ph) = pane;
    let (wx, wy, ww, wh) = window;
    let (x0, y0) = (px.max(wx), py.max(wy));
    let (x1, y1) = ((px + pw).min(wx + ww), (py + ph).min(wy + wh));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mid = |a: i32, b: i32| (a as i64 + b as i64) / 2;
    Some((
        (mid(x0, x1) - mid(px, px + pw)) as i32,
        (mid(y0, y1) - mid(py, py + ph)) as i32,
    ))
}

/// Whether extents (x, y, w, h) have no on-screen area: zero width or
/// height.
fn zero_size(ext: &R<(i32, i32, i32, i32)>) -> bool {
    matches!(ext, Ok((_, _, w, h)) if *w <= 0 || *h <= 0)
}

/// Whether a box (x, y, w, h) with area holds the point (`px`, `py`).
fn box_holds((x, y, w, h): (i32, i32, i32, i32), px: i32, py: i32) -> bool {
    w > 0 && h > 0 && (x..x + w).contains(&px) && (y..y + h).contains(&py)
}

/// Whether a showing top-level of the app in front that is not its
/// active window may cover a point of it: anything but another frame or
/// dialog (behind the active one) and a tool tip (a popup menu or a
/// combo box's list is its own window, placed where AT-SPI does not say).
fn may_cover(role: &str) -> bool {
    // Plain top-levels (a Qt widget window is a "filler") are windows,
    // which KWin's stacking order answers for; only popups need this.
    !matches!(role, "frame" | "dialog" | "tool tip" | "filler")
}

/// Screen centre of an element from its extents in window coordinates
/// and the active window's origin, once its window is known to be active.
/// An element without an area says so whether its window is active or not.
fn screen_center(
    frame_active: bool,
    ext: R<(i32, i32, i32, i32)>,
    origin: &R<(f64, f64)>,
) -> R<(i32, i32)> {
    if zero_size(&ext) {
        return Err(NO_AREA.into());
    }
    if !frame_active {
        return Err(NOT_ACTIVE.into());
    }
    let (x, y, w, h) = ext?;
    let (gx, gy) = origin.clone()?;
    Ok((
        (gx + x as f64 + w as f64 / 2.0) as i32,
        (gy + y as f64 + h as f64 / 2.0) as i32,
    ))
}
/// How old the active-app check before `type_text` may be for the
/// accessibility insert to trust it.
const INSERT_ACTIVE_AGE: Duration = Duration::from_secs(1);
/// How long the app in front may take to read a paste after ctrl+v before
/// the clipboard is left holding the pasted text instead of being put back.
/// Apps read it while handling the key, within a few ms when idle; one that
/// reads later would get the restored clipboard and paste the user's text.
const PASTE_READ_WAIT: Duration = Duration::from_secs(1);
/// How long a focus request may take to show in the element's state.
/// Qt reports focus about 3 ms after a GrabFocus that works.
const FOCUS_POLL: Duration = Duration::from_millis(20);
/// The same for Gecko, which applies focus in the page's own process: a
/// grab that works may show only after tens of ms there.
const FOCUS_POLL_GECKO: Duration = Duration::from_millis(150);
/// Longest `element_at` takes before giving up (it runs before a pointer
/// input): about 40 levels of a web page's tree read one by one.
const HIT_LIMIT: Duration = Duration::from_millis(40);
/// Levels `element_at` descends from the window.
const HIT_DEPTH: usize = 40;
/// How recent `active_app`'s look at the app in front must be for
/// `element_at` to take its answer (the input tool's check just ran it).
const HIT_ACTIVE_AGE: Duration = Duration::from_millis(1000);
const APP_ROOT: &str = "/org/a11y/atspi/accessible/root";
const NOT_A_FILE_DIALOG: &str = "the active window is not a KDE file dialog";
/// Roles holding rows of data (files, places) or tool buttons, never the
/// dialog's form fields: not walked when looking for them.
const DIALOG_SKIP: [&str; 6] = ["list", "tree", "table", "tree table", "tool bar", "menu"];
/// Nodes looked at when searching a dialog for its fields (KFileWidget's
/// form has about 60 outside the skipped lists).
const DIALOG_MAX_NODES: usize = 400;

/// KFileWidget's file name field: the line edit of its location combo box
/// (the "Name:" row at the bottom), not the one of the URL navigator at the
/// top. Qt builds accessible ids from object and class names, so this does
/// not depend on the language.
fn is_file_name_field(id: &str) -> bool {
    // Qt 5 exposes the combo box's line edit; Qt 6 only the editable combo
    // box itself (no text interface: it is typed into).
    id.contains("KFileWidget")
        && (id.ends_with("KUrlComboBox.KLineEdit") || id.ends_with("KUrlComboBox"))
        && !id.contains("KUrlNavigator")
}

/// One of KFileWidget's dialog buttons (Open/Save, Cancel).
fn is_file_dialog_button(id: &str) -> bool {
    id.contains("KFileWidget") && id.ends_with(".QPushButton")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum FocusMethod {
    GrabFocus,
    SetFocusAction,
}

/// Failures in a row of a focus method, on elements of one role in one app,
/// after which `try_focus` skips it there (Qt widgets mostly ignore both
/// methods, and each try costs a poll).
const FOCUS_FAILS_TO_SKIP: u32 = 2;
/// Skips after which a skipped method is tried once more, so an app or
/// role where it works again gets it back.
const FOCUS_RETRY_AFTER: u32 = 8;

/// What each `try_focus` method did so far, per (app bus, role). Keyed by
/// role, so one element that cannot take focus (a label, a disabled row)
/// does not turn a method off for the whole app.
#[derive(Default)]
struct FocusRecord {
    map: HashMap<(String, String, FocusMethod), Tried>,
}

#[derive(Clone, Copy, Debug, Default)]
struct Tried {
    /// Failures since the last success.
    fails: u32,
    /// Tries skipped since the last one made.
    skipped: u32,
}

impl FocusRecord {
    /// Whether to try `m` on an element of `role` in the app on `bus`;
    /// counts a skip when not.
    fn should_try(&mut self, bus: &str, role: &str, m: FocusMethod) -> bool {
        let Some(t) = self.map.get_mut(&(bus.to_string(), role.to_string(), m)) else {
            return true;
        };
        if t.fails < FOCUS_FAILS_TO_SKIP || t.skipped >= FOCUS_RETRY_AFTER {
            t.skipped = 0;
            return true;
        }
        t.skipped += 1;
        false
    }

    fn note(&mut self, bus: &str, role: &str, m: FocusMethod, worked: bool) {
        let t = self
            .map
            .entry((bus.to_string(), role.to_string(), m))
            .or_default();
        t.fails = if worked { 0 } else { t.fails.saturating_add(1) };
    }
}

enum Compositor {
    Kde(KWin),
    Hyprland(Hypr),
}

pub struct LinuxBackend {
    session: zbus::Connection,
    a11y: Arc<A11y>,
    comp: Compositor,
    input: Arc<Input>,
    /// Process id per AT-SPI bus name (stable for a connection's lifetime).
    pids: Mutex<HashMap<String, Option<u32>>>,
    /// Toolkit name per AT-SPI bus name.
    toolkits: Mutex<HashMap<String, String>>,
    /// What each `try_focus` method did so far, per AT-SPI bus and role.
    focus_record: Mutex<FocusRecord>,
    /// KWin refused ScreenShot2; use spectacle from now on.
    shot_unauthorized: AtomicBool,
    indicator: tokio::sync::Mutex<IndicatorProc>,
    /// The user's input and the stop shortcut (watched from `warm_up`).
    takeover: Arc<crate::takeover::Takeover>,
}

/// The `--indicator` child process, started on the first action.
#[derive(Default)]
struct IndicatorProc {
    child: Option<(
        tokio::process::Child,
        tokio::process::ChildStdin,
        tokio::io::Lines<tokio::io::BufReader<tokio::process::ChildStdout>>,
    )>,
    /// Turned off by DESKTOP_MCP_INDICATOR=0, or after the child failed.
    off: bool,
}

/// How long a screenshot waits for the indicator to clear the screen.
const INDICATOR_HIDE_WAIT: Duration = Duration::from_millis(300);

impl IndicatorProc {
    fn spawn(&mut self) -> bool {
        if self.off {
            return false;
        }
        if self.child.is_some() {
            return true;
        }
        let env_off = std::env::var("DESKTOP_MCP_INDICATOR").is_ok_and(|v| v == "0");
        let child = std::env::current_exe()
            .ok()
            .filter(|_| !env_off)
            .and_then(|exe| {
                tokio::process::Command::new(exe)
                    .arg("--indicator")
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::null())
                    .kill_on_drop(true)
                    .spawn()
                    .ok()
            });
        let Some(mut child) = child else {
            self.off = true;
            return false;
        };
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            self.off = true;
            return false;
        };
        use tokio::io::AsyncBufReadExt;
        let lines = tokio::io::BufReader::new(stdout).lines();
        self.child = Some((child, stdin, lines));
        true
    }

    async fn write(&mut self, line: &str) -> bool {
        let Some((_, stdin, _)) = self.child.as_mut() else {
            return false;
        };
        stdin
            .write_all(format!("{line}\n").as_bytes())
            .await
            .is_ok()
            && stdin.flush().await.is_ok()
    }

    /// Drop a child that stopped answering. It may come back only when it
    /// ended cleanly, i.e. on its idle exit; whether it did.
    fn drop_child(&mut self) -> bool {
        let idle_exit = match self.child.as_mut() {
            Some((child, _, _)) => matches!(child.try_wait(), Ok(Some(s)) if s.success()),
            None => false,
        };
        self.child = None;
        self.off |= !idle_exit;
        idle_exit
    }

    /// Send one command line. A child that cannot take it is dropped; after
    /// its idle exit, with `restart`, a fresh one gets the line. The
    /// indicator stays off after a child failed, or when a fresh one cannot
    /// take the line either.
    async fn send(&mut self, line: &str, restart: bool) -> bool {
        if self.write(line).await {
            return true;
        }
        if !self.drop_child() || !restart {
            return false;
        }
        if self.spawn() && self.write(line).await {
            return true;
        }
        self.child = None;
        self.off = true;
        false
    }
}

impl LinuxBackend {
    /// Clear the indicator off the screen before a capture, waiting for it
    /// to confirm (briefly; a stuck indicator is dropped).
    async fn hide_indicator(&self) {
        let mut ind = self.indicator.lock().await;
        // A child that exited shows nothing: no need for a new one.
        if ind.child.is_none() || !ind.send("hide", false).await {
            return;
        }
        let answered = match ind.child.as_mut() {
            Some((_, _, lines)) => {
                tokio::time::timeout(INDICATOR_HIDE_WAIT, lines.next_line()).await
            }
            None => return,
        };
        match answered {
            Ok(Ok(Some(l))) if l == "hidden" => {}
            // Closed: it may just have reached its idle exit.
            Ok(Ok(None)) => {
                ind.drop_child();
            }
            _ => {
                ind.child = None;
                ind.off = true;
            }
        }
    }
}

/// `tree` and every process below it now, read from /proc (off the event
/// loop). Processes seen once stay in it, so apps that fork and let the
/// parent exit are still matched by pid.
async fn descendants_of(tree: &std::collections::HashSet<u32>) -> std::collections::HashSet<u32> {
    let roots = tree.clone();
    tokio::task::spawn_blocking(move || {
        let stats = terminals::read_stats();
        launch::descendants(&roots, stats.iter().map(|(p, s)| (*p, s.ppid)))
    })
    .await
    .unwrap_or_else(|_| tree.clone())
}

/// Fill in the terminals of each window from /proc (off the event loop);
/// no scan without windows.
async fn with_terminals(list: &mut [WindowGeo]) {
    if list.is_empty() {
        return;
    }
    let pids: Vec<u32> = list.iter().map(|w| w.pid).collect();
    let found = tokio::task::spawn_blocking(move || {
        let stats = terminals::read_stats();
        pids.into_iter()
            .map(|pid| terminals::terminals_of(pid, &stats, terminals::describe))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (w, t) in list.iter_mut().zip(found) {
        w.terminals = t;
    }
}

/// Which of the windows read after raising one (title, ACTIVE) is the
/// raised one in front: an ACTIVE one titled like KWin's `caption`, or the
/// app's only window once ACTIVE. With several windows a title is needed:
/// the one that was in front may still report ACTIVE for a moment.
fn active_index(caption: &str, seen: &[(String, bool)]) -> Option<usize> {
    let want = hyprland::norm(caption);
    seen.iter()
        .position(|(name, active)| *active && hyprland::norm(name) == want)
        .or_else(|| (seen.len() == 1 && seen[0].1).then_some(0))
}

/// The doctor's line about the outputs.
fn screens_line(screens: &[Screen]) -> String {
    screens
        .iter()
        .map(|s| {
            format!(
                "{} at ({},{}) {}x{} scale {}",
                s.name, s.x, s.y, s.width, s.height, s.scale
            )
        })
        .collect::<Vec<_>>()
        .join("; ")
}

fn which(cmd: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|d| d.join(cmd).is_file()))
}

async fn poll<F, Fut>(limit: Duration, mut check: F) -> bool
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = std::time::Instant::now();
    loop {
        if check().await {
            return true;
        }
        if start.elapsed() >= limit {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// Make `text` the clipboard again after a paste; a note when that failed.
async fn put_back(text: Vec<u8>, secret: bool) -> String {
    match clipboard::own(&text, secret).await {
        Ok(()) => String::new(),
        Err(e) => format!("; the clipboard could not be put back ({e})"),
    }
}

/// Puts back the text the clipboard held before a paste when the paste is
/// dropped before it did (its call cancelled between the offer and the
/// read): else the clipboard keeps the typed text. `restore` makes text the
/// clipboard without awaiting (`clipboard::own_now`).
struct PutBack {
    saved: Option<(Vec<u8>, bool)>,
    restore: fn(&[u8], bool) -> bool,
}

impl PutBack {
    /// What is left to put back; the guard then does nothing.
    fn take(&mut self) -> Option<(Vec<u8>, bool)> {
        self.saved.take()
    }
}

impl Drop for PutBack {
    fn drop(&mut self) {
        if let Some((bytes, secret)) = self.saved.take() {
            (self.restore)(&bytes, secret);
        }
    }
}

/// Paste instead of typing key by key: works with any layout and Unicode.
/// In-process when the compositor offers data-control, else through wl-copy.
async fn set_clipboard(text: &str) -> R<()> {
    if clipboard::own(text.as_bytes(), false).await.is_ok() {
        return Ok(());
    }
    wl_copy(text).await
}

async fn wl_copy(text: &str) -> R<()> {
    let mut child = tokio::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("wl-copy: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("wl-copy: no stdin")?;
    stdin
        .write_all(text.as_bytes())
        .await
        .map_err(|e| format!("wl-copy: {e}"))?;
    drop(stdin);
    // wl-copy's parent exits only once the compositor has the selection.
    let status = child.wait().await.map_err(|e| format!("wl-copy: {e}"))?;
    if !status.success() {
        return Err(format!("wl-copy failed: {status}"));
    }
    Ok(())
}

/// A new, empty file only this user can read, for a screenshot, in the
/// private screenshot directory (`spill`). Creating it exclusively means a
/// planted file or symlink makes this fail instead of being written
/// through.
fn temp_png() -> R<(PathBuf, std::fs::File)> {
    let dir = crate::spill::dir(&crate::spill::SHOTS)
        .ok_or("screenshot: no directory for the image (HOME is not set)")?;
    crate::spill::create(&dir, &crate::spill::SHOTS)
        .map_err(|e| format!("screenshot: cannot create a file in {}: {e}", dir.display()))
}

/// Whether an external capture tool (`tool`) wrote the image: Err with
/// the real cause (not installed, its exit status and stderr, an empty
/// file). The file goes on failure.
fn tool_wrote(tool: &str, out: std::io::Result<std::process::Output>, path: &Path) -> R<()> {
    let failed = match out {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Some(format!("{tool} is not installed"))
        }
        Err(e) => Some(format!("{tool} could not run: {e}")),
        Ok(o) if !o.status.success() => {
            let err = String::from_utf8_lossy(&o.stderr);
            let err = err.trim();
            Some(match err.is_empty() {
                true => format!("{tool} failed ({})", o.status),
                false => format!("{tool} failed ({}): {err}", o.status),
            })
        }
        Ok(_) if !std::fs::metadata(path).is_ok_and(|m| m.len() > 0) => {
            Some(format!("{tool} wrote no image"))
        }
        Ok(_) => None,
    };
    match failed {
        Some(e) => {
            let _ = std::fs::remove_file(path);
            Err(e)
        }
        None => Ok(()),
    }
}

/// The app of a window as the allowlist names it: the AT-SPI name of its
/// process, so one allowlist works everywhere; else its class, for apps
/// without accessibility.
fn app_by_pid_or_class(names: &HashMap<i64, String>, pid: Option<i64>, class: &str) -> String {
    pid.and_then(|p| names.get(&p))
        .filter(|n| !n.is_empty())
        .map(String::as_str)
        .unwrap_or(class)
        .to_lowercase()
}

/// Whether `app_by_pid_or_class` fell back to the class.
fn named_by_class(names: &HashMap<i64, String>, pid: Option<i64>) -> bool {
    !pid.and_then(|p| names.get(&p))
        .is_some_and(|n| !n.is_empty())
}

/// Whether the compositor's caption of a window and its AT-SPI title name
/// the same window (KWin may add " — App" after the title).
fn same_caption(caption: &str, title: &str) -> bool {
    let (c, t) = (caption.trim(), title.trim());
    !t.is_empty() && (c == t || c.starts_with(&format!("{t} ")))
}

/// A screenshot's target from KWin's active frame.
fn kde_target(names: &HashMap<i64, String>, f: kwin::Frame) -> R<ShotTarget> {
    let handle = f.handle.ok_or_else(|| {
        format!(
            "KWin gave no capture handle for the active window '{}'",
            f.caption
        )
    })?;
    let pid = f.pid.map(i64::from);
    Ok(ShotTarget {
        app: app_by_pid_or_class(names, pid, &f.class),
        by_class: named_by_class(names, pid),
        caption: f.caption,
        class: f.class,
        area: Some(f.area),
        client: f.client,
        handle,
    })
}

/// A screenshot's target from Hyprland's active client.
fn hypr_target(names: &HashMap<i64, String>, c: &Json) -> ShotTarget {
    let class = c["class"].as_str().unwrap_or_default().to_string();
    ShotTarget {
        app: app_by_pid_or_class(names, c["pid"].as_i64(), &class),
        by_class: named_by_class(names, c["pid"].as_i64()),
        caption: c["title"].as_str().unwrap_or_default().to_string(),
        class,
        area: hypr_area(c),
        client: None,
        handle: c["address"].as_str().unwrap_or_default().to_string(),
    }
}

/// A Hyprland client's (x, y, width, height).
fn hypr_area(c: &Json) -> Option<(f64, f64, f64, f64)> {
    Some((
        c["at"][0].as_f64()?,
        c["at"][1].as_f64()?,
        c["size"][0].as_f64()?,
        c["size"][1].as_f64()?,
    ))
}

/// Err unless the window in front now (`now`, its handle) is the one the
/// screenshot was checked for: a capture of whatever is in front would
/// otherwise show a window nobody checked.
fn still_target(target: &ShotTarget, now: Option<&str>) -> R<()> {
    match now {
        Some(h) if h == target.handle => Ok(()),
        _ => Err(format!(
            "the active window changed from {} during the screenshot; nothing captured, \
             take a new one",
            target.describe()
        )),
    }
}

/// How recent `active_app`'s look at the app in front must be for
/// `active_pid` to take its answer (it runs right after one).
const ACTIVE_PID_AGE: Duration = Duration::from_millis(1000);

impl LinuxBackend {
    /// Hyprland when HYPRLAND_INSTANCE_SIGNATURE is set, otherwise KDE;
    /// DESKTOP_MCP_BACKEND=kde|hyprland overrides.
    pub async fn new() -> R<Self> {
        let session = zbus::Connection::session()
            .await
            .map_err(|e| format!("session bus: {e}"))?;
        let a11y = Arc::new(A11y::connect(&session).await?);
        let forced = std::env::var("DESKTOP_MCP_BACKEND")
            .unwrap_or_default()
            .to_lowercase();
        let hypr = match forced.as_str() {
            "hyprland" => Some(Hypr::from_env().ok_or("HYPRLAND_INSTANCE_SIGNATURE is not set")?),
            "kde" => None,
            "" => Hypr::from_env(),
            other => {
                return Err(format!(
                    "unknown DESKTOP_MCP_BACKEND '{other}' (kde, hyprland)"
                ));
            }
        };
        let comp = match hypr {
            Some(h) => Compositor::Hyprland(h),
            None => Compositor::Kde(KWin::new(session.clone()).await?),
        };
        let absolute = matches!(comp, Compositor::Kde(_));
        // Focus events keep the hint `focused` reports current (on KDE,
        // without it `type_text` also falls back to pasting more often).
        // The others let `act` return as soon as a menu or dialog opened,
        // and `wait_for` wait for the app to change rather than poll it.
        // With all but focus (state changes cover it) listened to, a read
        // of an app's tree is reused while the app sends none.
        let (_, actions, changes, reads) = tokio::join!(
            a11y.track_focus(),
            a11y.track_actions(),
            a11y.track_changes(),
            a11y.track_reads()
        );
        if actions.is_ok() && changes.is_ok() && reads.is_ok() {
            a11y.set_reads_live();
        }
        Ok(LinuxBackend {
            session,
            a11y,
            comp,
            input: Arc::new(Input::new(absolute)),
            pids: Mutex::new(HashMap::new()),
            toolkits: Mutex::new(HashMap::new()),
            focus_record: Mutex::new(FocusRecord::default()),
            shot_unauthorized: AtomicBool::new(false),
            indicator: tokio::sync::Mutex::new(IndicatorProc::default()),
            takeover: Arc::new(crate::takeover::Takeover::from_env()),
        })
    }

    fn app_of(o: &Obj) -> Obj {
        Obj::new(&o.bus, OwnedObjectPath::try_from(APP_ROOT).unwrap())
    }

    /// The compositor's caption of the active window.
    /// `Backend::shot_target` by the pid of the window in front alone.
    async fn shot_target_by_pid(&self) -> R<ShotTarget> {
        match &self.comp {
            Compositor::Kde(kwin) => {
                let frame = kwin.active_frame().await?.ok_or("no active window")?;
                let Some(pid) = frame.pid else {
                    return kde_target(&HashMap::new(), frame);
                };
                // The AT-SPI app in front, when it is this window's
                // process, spares a scan of every app.
                let name = self.a11y.active_app().await;
                let names = match !name.is_empty() && self.active_pid().await == Some(pid) {
                    true => HashMap::from([(i64::from(pid), name)]),
                    false => self.app_names_by_pid().await,
                };
                kde_target(&names, frame)
            }
            Compositor::Hyprland(h) => {
                let c = h.active_window().await?.ok_or("no active window")?;
                Ok(hypr_target(&self.app_names_by_pid().await, &c))
            }
        }
    }

    /// (app name, window title) of the first AT-SPI window with the
    /// ACTIVE state.
    async fn a11y_active_window(&self) -> Option<(String, String)> {
        for (_, name, windows) in self.a11y.apps_with_windows().await {
            for w in windows {
                if self.a11y.has_state(&w, atspi::ACTIVE).await {
                    return Some((name, self.a11y.identity(&w).await.1));
                }
            }
        }
        None
    }

    async fn active_caption(&self) -> Option<String> {
        let w = match &self.comp {
            Compositor::Kde(kwin) => kwin.active_parent().await.ok().flatten()?,
            Compositor::Hyprland(h) => h.active_window().await.ok().flatten()?,
        };
        w.get("caption")
            .or(w.get("title"))
            .and_then(Json::as_str)
            .map(str::to_string)
    }

    async fn pid(&self, bus: &str) -> Option<u32> {
        if let Some(p) = self.pids.lock().unwrap().get(bus) {
            return *p;
        }
        let p = self.a11y.pid(bus).await;
        self.pids.lock().unwrap().insert(bus.to_string(), p);
        p
    }

    /// AT-SPI apps with their process id (None when unknown), name and
    /// top-level windows, from one registry scan.
    async fn apps_with_pids(&self) -> Vec<(Option<u32>, Obj, String, Vec<Obj>)> {
        let apps = self.a11y.apps_with_windows().await;
        let pids =
            futures_util::future::join_all(apps.iter().map(|(app, _, _)| self.pid(&app.bus))).await;
        pids.into_iter()
            .zip(apps)
            .map(|(pid, (app, name, windows))| (pid, app, name, windows))
            .collect()
    }

    /// The allowlist plus pids of AT-SPI apps sorted against it, for the
    /// KWin window scripts.
    fn allow_of(allowed: &[String], apps: &[(Option<u32>, Obj, String, Vec<Obj>)]) -> kwin::Allow {
        let named: Vec<(u32, String)> = apps
            .iter()
            .filter_map(|(pid, _, name, _)| Some(((*pid)?, name.clone())))
            .collect();
        kwin::Allow::new(allowed, &named)
    }

    async fn kwin_allow(&self, allowed: &[String]) -> kwin::Allow {
        Self::allow_of(allowed, &self.apps_with_pids().await)
    }

    // ------------------------------------------------------------ Hyprland

    /// AT-SPI app name per process id, from one registry scan; the first
    /// app wins when a process registered several.
    async fn app_names_by_pid(&self) -> HashMap<i64, String> {
        Self::names_by_pid(&self.apps_with_pids().await)
    }

    fn names_by_pid(apps: &[(Option<u32>, Obj, String, Vec<Obj>)]) -> HashMap<i64, String> {
        let mut out = HashMap::new();
        for (pid, _, name, _) in apps {
            if let Some(pid) = pid {
                out.entry(i64::from(*pid)).or_insert_with(|| name.clone());
            }
        }
        out
    }

    /// What `activate_window` reports for the Hyprland client it focused:
    /// the AT-SPI app of its process and the title of its AT-SPI window, as
    /// `list_apps` matches them (the only window, else by title), so the
    /// title compares equal to `list_apps`' later; the client's own class
    /// and title when no AT-SPI app or window matches.
    async fn hypr_activated(
        &self,
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
        names: &HashMap<i64, String>,
        client: &Json,
    ) -> Activated {
        let pid = client["pid"].as_i64();
        let title = client["title"].as_str().unwrap_or("");
        let want = hyprland::norm(title);
        for (p, _, name, windows) in apps {
            if p.map(i64::from) != pid || windows.is_empty() {
                continue;
            }
            let titles =
                futures_util::future::join_all(windows.iter().map(|w| self.a11y.name(w))).await;
            let found = if titles.len() == 1 {
                titles.into_iter().next()
            } else {
                titles.into_iter().find(|t| hyprland::norm(t) == want)
            };
            if let Some(t) = found {
                return Activated {
                    app: name.clone(),
                    title: t.trim().to_string(),
                };
            }
        }
        Activated {
            app: Self::client_app_name(names, client),
            title: title.trim().to_string(),
        }
    }

    /// Screen centre of `id` when its window is `active` (Hyprland's
    /// `activewindow`). Wayland clients report extents relative to their
    /// window, which Hyprland places at `at`: the client area, without
    /// borders. Toolkits that draw their own shadow and count it in the
    /// window extents (GTK3) come out off by the shadow's width.
    /// An element without an area says so whether its window is active
    /// or not.
    async fn hypr_center(&self, active: Option<&Json>, id: &Obj) -> R<(i32, i32)> {
        let a11y = &self.a11y;
        let xwayland = active.is_some_and(|aw| aw["xwayland"].as_bool().unwrap_or(false));
        // X11 clients report real screen coordinates.
        let coords = if xwayland {
            atspi::COORD_SCREEN
        } else {
            atspi::COORD_WINDOW
        };
        let (frame, ext) = tokio::join!(a11y.frame_of(id), a11y.extents(id, coords));
        if zero_size(&ext) {
            return Err(NO_AREA.into());
        }
        let Some(aw) = active else {
            return Err(NOT_ACTIVE.into());
        };
        let Some(frame) = frame else {
            return Err(NOT_ACTIVE.into());
        };
        if !self.same_window(&frame, aw).await {
            return Err(NOT_ACTIVE.into());
        }
        let (x, y, w, h) = ext?;
        let (ox, oy) = if xwayland {
            (0.0, 0.0)
        } else {
            (
                aw["at"][0].as_f64().unwrap_or(0.0),
                aw["at"][1].as_f64().unwrap_or(0.0),
            )
        };
        Ok((
            (ox + x as f64 + w as f64 / 2.0) as i32,
            (oy + y as f64 + h as f64 / 2.0) as i32,
        ))
    }

    /// Prefer the AT-SPI name so one allowlist works for every Linux
    /// backend; fall back to the window class for apps without accessibility.
    fn client_app_name(names: &HashMap<i64, String>, client: &Json) -> String {
        app_by_pid_or_class(
            names,
            client["pid"].as_i64(),
            client["class"].as_str().unwrap_or(""),
        )
    }

    async fn same_window(&self, frame: &Obj, client: &Json) -> bool {
        let app = Self::app_of(frame);
        if self.pid(&app.bus).await.map(i64::from) != client["pid"].as_i64() {
            return false;
        }
        if self.a11y.children(&app).await.len() <= 1 {
            return true;
        }
        hyprland::norm(&self.a11y.name(frame).await)
            == hyprland::norm(client["title"].as_str().unwrap_or(""))
    }

    /// Hyprland's monitors, and the clients of allowed apps whose title or
    /// class contains `query`, from one batched request. Like KWin's
    /// windows: a client's pid sorted by its AT-SPI app name decides, else
    /// its class.
    async fn hypr_clients(
        &self,
        h: &Hypr,
        query: &str,
        allowed: &[String],
    ) -> R<(hyprland::Snapshot, Vec<hyprland::Client>)> {
        let (snap, allow) = tokio::join!(h.snapshot(), self.kwin_allow(allowed));
        let snap = snap?;
        let q = query.to_lowercase();
        let list = hyprland::clients_of(&snap)
            .into_iter()
            .filter(|c| allow.permits(c.geo.pid, &[&c.geo.app, &c.initial_class]) && c.matches(&q))
            .collect();
        Ok((snap, list))
    }

    /// Every window of an allowed app, without terminals (launch's poll).
    async fn all_windows(&self, allowed: &[String]) -> R<Vec<WindowGeo>> {
        self.windows_quick("", allowed).await
    }

    // ------------------------------------------------------------ focus

    fn focus_should_try(&self, id: &Obj, role: &str, m: FocusMethod) -> bool {
        self.focus_record
            .lock()
            .unwrap()
            .should_try(&id.bus, role, m)
    }

    fn focus_note(&self, id: &Obj, role: &str, m: FocusMethod, worked: bool) {
        self.focus_record
            .lock()
            .unwrap()
            .note(&id.bus, role, m, worked);
    }

    // ------------------------------------------------------------ KDE

    async fn toolkit(&self, bus: &str) -> String {
        if let Some(t) = self.toolkits.lock().unwrap().get(bus) {
            return t.clone();
        }
        let t = self.a11y.toolkit(bus).await;
        self.toolkits
            .lock()
            .unwrap()
            .insert(bus.to_string(), t.clone());
        t
    }

    /// Paste `text` with ctrl+v through the clipboard, then put back the
    /// text the clipboard held, once the app in front has read the paste
    /// (restoring earlier would let it paste the old text), or at once
    /// when the call is cancelled half-way (`PutBack`). Images, files
    /// and other non-text contents are not put back; the note says so.
    async fn paste(&self, text: &str) -> R<String> {
        // The text to put back moves into the guard, which puts it back if
        // the call is cancelled half-way.
        let mut back = PutBack {
            saved: None,
            restore: clipboard::own_now,
        };
        let saved = match clipboard::save().await {
            clipboard::Saved::Text { bytes, secret } => {
                back.saved = Some((bytes, secret));
                None
            }
            other => Some(other),
        };
        let Ok(mut source) = clipboard::PasteSource::start(text).await else {
            // No data-control: wl-copy, and no way to see the paste read
            // or put the clipboard back.
            back.take();
            set_clipboard(text).await?;
            self.input.press_combo("ctrl+v").await?;
            return Ok("; the clipboard now holds the typed text".into());
        };
        let since = std::time::Instant::now();
        if let Err(e) = self.input.press_combo("ctrl+v").await {
            // Nothing was pasted: safe to put the clipboard back now.
            if let Some((bytes, secret)) = back.take() {
                put_back(bytes, secret).await;
            }
            return Err(e);
        }
        let read = source.wait_read(since, PASTE_READ_WAIT).await;
        Ok(match (saved, back.take()) {
            (Some(clipboard::Saved::Nothing(why)), _) => {
                format!("; the clipboard now holds the typed text (not put back: {why})")
            }
            (_, Some(_)) if !read => "; the paste was not read within 1 s, so the clipboard \
                 was not put back"
                .into(),
            (_, Some((bytes, secret))) => put_back(bytes, secret).await,
            // Empty before.
            (_, None) => String::new(),
        })
    }

    /// Type by inserting at the caret of the focused element through
    /// AT-SPI, like a paste but without the clipboard or key events: a
    /// selection is replaced, newlines and any Unicode go in as they are,
    /// and calls arrive in order because each insert is synchronous. As with
    /// a paste, no auto-indent, auto-brackets or completion run; unlike a
    /// paste, replacing a selection takes two undo steps, only the primary
    /// cursor of a multi-cursor edit gets the text, overwrite mode and
    /// Kate's vi normal mode are bypassed.
    ///
    /// Only for Qt multi-line editors (Kate's view, QTextEdit,
    /// QPlainTextEdit), whose InsertText edits through a text cursor; Qt
    /// line edits implement it with setText, which drops their undo history
    /// and skips textEdited, so they get the paste. The focused element is
    /// known from focus events and from reads that found it focused.
    /// Ok(false) when it does not apply and nothing was changed.
    async fn insert_at_caret(&self, text: &str) -> R<bool> {
        let a11y = &self.a11y;
        let Some(target) = a11y.focus_hint() else {
            return Ok(false);
        };
        // `type_text` runs right after the caller checked the active app.
        if a11y.recent_active_bus(INSERT_ACTIVE_AGE).as_deref() != Some(&*target.bus) {
            return Ok(false);
        }
        // Qt's offsets and lengths count UTF-16 units.
        let len = text.encode_utf16().count();
        let Ok(len) = i32::try_from(len) else {
            return Ok(false);
        };
        let (toolkit, states, ifaces, count, selection, caret) = tokio::join!(
            self.toolkit(&target.bus),
            a11y.states(&target),
            a11y.interfaces(&target),
            a11y.char_count(&target),
            a11y.selection(&target),
            a11y.caret(&target)
        );
        let st = states.unwrap_or(0);
        let bit = |b: u32| st & (1u64 << b) != 0;
        if toolkit != "Qt"
            || !bit(atspi::FOCUSED)
            || !bit(atspi::EDITABLE)
            || !bit(atspi::MULTI_LINE)
            || !ifaces.iter().any(|i| i == "org.a11y.atspi.EditableText")
        {
            return Ok(false);
        }
        let (Ok(count), Ok(selection), Ok(caret)) = (count, selection, caret) else {
            return Ok(false);
        };
        // Typing replaces the selection.
        let (at, removed) = match selection {
            Some((start, end)) => {
                if !a11y.delete_text(&target, start, end).await.unwrap_or(false) {
                    return Ok(false);
                }
                (start, end - start)
            }
            None => (caret, 0),
        };
        let inserted = a11y
            .insert_text(&target, at, text, len)
            .await
            .unwrap_or(false);
        // Normally `len`; an editor may normalise text (line endings).
        let grown = a11y.char_count(&target).await? - (count - removed);
        if grown <= 0 {
            if grown == 0 && !inserted {
                // Nothing went in (read-only document?): let the paste try.
                return Ok(false);
            }
            return Err("inserting text through accessibility gave an unexpected result".into());
        }
        // Later calls continue at the caret, so it must follow the text.
        if a11y.caret(&target).await.ok() != Some(at + grown) {
            a11y.set_caret(&target, at + grown).await?;
        }
        Ok(true)
    }

    /// The file name field and default button of a KDE file dialog window,
    /// read level by level below `window` (showing nodes only).
    async fn file_dialog_parts(&self, window: &Obj) -> (Option<Obj>, Option<Obj>) {
        let a11y = &self.a11y;
        let (mut field, mut accept) = (None, None);
        let mut level = vec![window.clone()];
        let mut seen = 0;
        while !level.is_empty() && seen < DIALOG_MAX_NODES && (field.is_none() || accept.is_none())
        {
            seen += level.len();
            let nodes = futures_util::future::join_all(level.iter().map(|o| async move {
                let (role, states, id, kids) = tokio::join!(
                    a11y.role(o),
                    a11y.states(o),
                    a11y.accessible_id(o),
                    a11y.children(o)
                );
                (o.clone(), role, states.unwrap_or(0), id, kids)
            }))
            .await;
            level = Vec::new();
            for (o, role, st, id, kids) in nodes {
                if !atspi::has(st, atspi::SHOWING) {
                    continue;
                }
                if field.is_none() && atspi::has(st, atspi::EDITABLE) && is_file_name_field(&id) {
                    field = Some(o.clone());
                }
                if accept.is_none()
                    && atspi::has(st, atspi::IS_DEFAULT)
                    && is_file_dialog_button(&id)
                {
                    accept = Some(o.clone());
                }
                if !DIALOG_SKIP.contains(&role.as_str()) {
                    level.extend(kids);
                }
            }
        }
        (field, accept)
    }

    /// Whether a top-level window of `app` (an app root) is ACTIVE.
    async fn app_active(&self, app: &Obj) -> bool {
        let a11y = &self.a11y;
        let windows = a11y.children(app).await;
        futures_util::future::join_all(windows.iter().map(|w| a11y.states(w)))
            .await
            .into_iter()
            .any(|st| atspi::has(st.unwrap_or(0), atspi::ACTIVE))
    }

    /// `element_at` on KDE: AT-SPI reports boxes in window coordinates, so
    /// the point goes into the active window (KWin's client origin), and
    /// GetAccessibleAtPoint descends from that window's frame. Unsure (no
    /// name): the AT-SPI app in front has no ACTIVE window, a popup of it
    /// shows, another window (of any app: a notification, one kept above)
    /// covers the point, the point is outside the frame, or the element's
    /// box does not hold it.
    /// The deepest element under window point (x, y), from `frame` down.
    async fn descend_at(&self, frame: &Obj, x: i32, y: i32) -> Obj {
        let mut cur = frame.clone();
        for _ in 0..HIT_DEPTH {
            match self
                .a11y
                .accessible_at_point(&cur, x, y, atspi::COORD_WINDOW)
                .await
            {
                Some(c) if c != cur => cur = c,
                _ => break,
            }
        }
        cur
    }

    async fn kde_element_at(&self, kwin: &KWin, x: i64, y: i64) -> Option<Focused<Obj>> {
        let a11y = &self.a11y;
        let bus = match a11y.recent_active_bus(HIT_ACTIVE_AGE) {
            Some(bus) => bus,
            None => {
                a11y.active_app().await;
                a11y.recent_active_bus(HIT_ACTIVE_AGE)?
            }
        };
        let app = Obj::new(&bus, OwnedObjectPath::try_from(APP_ROOT).ok()?);
        // The server's own pointer indicator sits over the point it shows.
        let skip: Vec<u32> = self
            .indicator
            .lock()
            .await
            .child
            .as_ref()
            .and_then(|(c, _, _)| c.id())
            .into_iter()
            .collect();
        let (origin, windows) =
            tokio::join!(kwin.active_origin_at(x, y, &skip), a11y.children(&app));
        let ((gx, gy), covered, scale) = origin.ok()?;
        if covered {
            return None;
        }
        let states = futures_util::future::join_all(windows.iter().map(|w| a11y.states(w))).await;
        let mut frame = None;
        let mut others = Vec::new();
        for (w, st) in windows.iter().zip(states) {
            let st = st.unwrap_or(0);
            if atspi::has(st, atspi::ACTIVE) && frame.is_none() {
                frame = Some(w.clone());
            } else if atspi::has(st, atspi::SHOWING) {
                others.push(w);
            }
        }
        let frame = frame?;
        let roles = futures_util::future::join_all(others.iter().map(|w| a11y.role(w))).await;
        if roles.iter().any(|r| may_cover(r)) {
            return None;
        }
        let (wx, wy) = (
            (x as f64 - gx).floor() as i32,
            (y as f64 - gy).floor() as i32,
        );
        if !box_holds(
            a11y.extents(&frame, atspi::COORD_WINDOW).await.ok()?,
            wx,
            wy,
        ) {
            return None;
        }
        // Gecko takes GetAccessibleAtPoint's point in device pixels on a
        // scaled screen while it reports extents in logical ones: when the
        // logical point lands on an element that does not hold it, ask
        // again with the point scaled. The box check below decides.
        let mut cur = self.descend_at(&frame, wx, wy).await;
        if cur != frame
            && (scale - 1.0).abs() > 0.01
            && !matches!(a11y.extents(&cur, atspi::COORD_WINDOW).await, Ok(b) if box_holds(b, wx, wy))
        {
            let (sx, sy) = (
                (wx as f64 * scale).round() as i32,
                (wy as f64 * scale).round() as i32,
            );
            cur = self.descend_at(&frame, sx, sy).await;
        }
        if cur == frame {
            return None;
        }
        let root = Self::app_of(&cur);
        let (ext, (role, name), states, app_name) = tokio::join!(
            a11y.extents(&cur, atspi::COORD_WINDOW),
            a11y.identity(&cur),
            a11y.states(&cur),
            a11y.name(&root)
        );
        let st = states?;
        if !box_holds(ext.ok()?, wx, wy) || !atspi::has(st, atspi::SHOWING) || role.is_empty() {
            return None;
        }
        let info = Info {
            role,
            name,
            states: atspi::state_labels(Some(st)),
            showing: true,
            actions: Vec::new(),
            text: None,
            children: Vec::new(),
            operable: false,
        };
        Some(Focused {
            id: cur,
            info,
            app: app_name,
        })
    }

    /// Whether the window holding `id` (its nearest frame, window or
    /// dialog ancestor) is ACTIVE.
    async fn frame_active(&self, id: &Obj) -> bool {
        match self.a11y.frame_of(id).await {
            Some(f) => self.a11y.has_state(&f, atspi::ACTIVE).await,
            None => false,
        }
    }

    /// After KWin raised the window `raised`: wait until the toolkit
    /// reports it ACTIVE, reading only the windows of the AT-SPI apps of its
    /// process (`apps` is the scan the allowlist was built from). None when
    /// no AT-SPI app has that pid (no accessibility, or a sandbox proxy owns
    /// its bus) or the wait ran out.
    async fn kde_wait_active(
        &self,
        raised: &kwin::Raised,
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
    ) -> Option<Activated> {
        let mine: Vec<(&Obj, &str, &Obj)> = apps
            .iter()
            .filter(|(pid, ..)| *pid == Some(raised.pid))
            .flat_map(|(_, app, name, ws)| ws.iter().map(move |w| (app, name.as_str(), w)))
            .collect();
        if mine.is_empty() {
            return None;
        }
        let a11y = &self.a11y;
        let start = std::time::Instant::now();
        loop {
            let seen = futures_util::future::join_all(mine.iter().map(|(_, _, w)| async move {
                let (name, st) = tokio::join!(a11y.name(w), a11y.states(w));
                (name, atspi::has(st.unwrap_or(0), atspi::ACTIVE))
            }))
            .await;
            if let Some(i) = active_index(&raised.caption, &seen) {
                let (app, name, _) = mine[i];
                a11y.note_active_bus(app.bus.clone());
                return Some(Activated {
                    app: name.to_string(),
                    title: seen[i].0.trim().to_string(),
                });
            }
            if start.elapsed() >= ACTIVATE_WAIT {
                crate::trace::note("activation: no window of its app reported ACTIVE in time");
                return None;
            }
            // A round reads only this app's windows: cheap enough to look often.
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    async fn kde_frame_active(&self, caption: &str) -> bool {
        let want = hyprland::norm(caption);
        let a11y = &self.a11y;
        for (_, _, windows) in a11y.apps_with_windows().await {
            for w in windows {
                let (name, active) = tokio::join!(a11y.name(&w), a11y.has_state(&w, atspi::ACTIVE));
                if active && hyprland::norm(&name) == want {
                    return true;
                }
            }
        }
        false
    }
}

impl Backend for LinuxBackend {
    type Id = Obj;

    fn allow_file(&self) -> PathBuf {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_default();
        home.join(".config/desktop-mcp/allow.txt")
    }

    fn default_allow(&self) -> &'static str {
        DEFAULT_ALLOW
    }

    fn session(&self) -> &'static str {
        match self.comp {
            Compositor::Kde(_) => "kde-plasma",
            Compositor::Hyprland(_) => "hyprland",
        }
    }

    fn apps_note(&self) -> &'static str {
        match self.comp {
            Compositor::Kde(_) => APPS_NOTE,
            Compositor::Hyprland(_) => APPS_NOTE_HYPRLAND,
        }
    }

    fn boring_roles(&self) -> &'static [&'static str] {
        BORING
    }

    async fn enable(&self) {
        atspi::enable(&self.session).await;
    }

    fn warm_up(&self) {
        // In parallel: each device waits DEVICE_SETTLE after creation.
        let input = self.input.clone();
        std::thread::spawn(move || input.warm_up_keyboard());
        let input = self.input.clone();
        std::thread::spawn(move || input.warm_up_pointer());
        takeover::start(
            self.takeover.clone(),
            matches!(self.comp, Compositor::Kde(_)),
            self.session.clone(),
        );
    }

    fn takeover(&self) -> Option<Arc<crate::takeover::Takeover>> {
        Some(self.takeover.clone())
    }

    async fn list_apps(&self) -> Vec<AppEntry> {
        let apps = self.a11y.apps_with_windows().await;
        let active_client = match &self.comp {
            Compositor::Hyprland(h) => h.active_window().await.ok().flatten(),
            Compositor::Kde(_) => None,
        };
        let a11y = &self.a11y;
        let details = futures_util::future::join_all(apps.iter().map(|(_, _, ws)| {
            futures_util::future::join_all(ws.iter().map(|w| async {
                let (kind, title, active) = tokio::join!(a11y.role(w), a11y.name(w), async {
                    match (&self.comp, &active_client) {
                        (Compositor::Kde(_), _) => a11y.has_state(w, atspi::ACTIVE).await,
                        (Compositor::Hyprland(_), Some(c)) => self.same_window(w, c).await,
                        (Compositor::Hyprland(_), None) => false,
                    }
                });
                WindowEntry {
                    kind,
                    title: title.trim().to_string(),
                    active,
                }
            }))
        }))
        .await;
        apps.into_iter()
            .zip(details)
            .map(|((_, name, _), windows)| AppEntry { name, windows })
            .collect()
    }

    async fn app_windows(&self, app: &str) -> Option<Vec<Obj>> {
        let mut found = false;
        let mut windows = Vec::new();
        for (_, n, ws) in self.a11y.apps_with_windows().await {
            if n.to_lowercase() == app {
                found = true;
                windows.extend(ws);
            }
        }
        found.then_some(windows)
    }

    fn change_mark(&self) -> u64 {
        self.a11y.change_mark()
    }

    async fn wait_change(&self, near: &[Obj], mark: u64, timeout: Duration) -> bool {
        let mut buses: Vec<&str> = near.iter().map(|o| o.bus.as_ref()).collect();
        buses.sort_unstable();
        buses.dedup();
        self.a11y.wait_change(&buses, mark, timeout).await
    }

    fn changes_live(&self) -> bool {
        self.a11y.changes_live()
    }

    fn changed_since(&self, near: &[Obj], mark: u64) -> Option<bool> {
        let buses: Vec<&str> = near.iter().map(|o| o.bus.as_ref()).collect();
        self.a11y.changed_since(&buses, mark)
    }

    fn shown_since(&self, mark: u64) -> Option<Vec<Obj>> {
        self.a11y.shown_since(mark)
    }

    async fn wait_shown(&self, near: &[Obj], mark: u64, timeout: Duration) -> bool {
        let mut buses: Vec<&str> = near.iter().map(|o| o.bus.as_ref()).collect();
        buses.sort_unstable();
        buses.dedup();
        self.a11y.wait_shown(&buses, mark, timeout).await
    }

    fn names_surfaces(&self) -> bool {
        true
    }

    async fn fills_file_dialog(&self, window: &Obj) -> bool {
        // As `active_file_dialog` finds it: a KDE dialog with KFileWidget's
        // file name field (KWin and Hyprland alike).
        self.a11y.role(window).await == "dialog" && self.file_dialog_parts(window).await.0.is_some()
    }

    async fn app_name(&self, id: &Obj) -> Option<String> {
        let name = self.a11y.name(&Self::app_of(id)).await;
        (!name.is_empty()).then_some(name)
    }

    async fn parent(&self, id: &Obj) -> Option<Obj> {
        self.a11y.parent(id).await
    }

    async fn window_of(&self, id: &Obj) -> Option<(Obj, String)> {
        let frame = self.a11y.frame_of(id).await?;
        let title = self.a11y.identity(&frame).await.1;
        Some((frame, title))
    }

    fn read_mark(&self) -> Option<u64> {
        self.a11y.read_mark()
    }

    fn unchanged_since(&self, near: &[Obj], mark: u64) -> bool {
        let mut buses: Vec<&str> = near.iter().map(|o| o.bus.as_ref()).collect();
        buses.sort_unstable();
        buses.dedup();
        self.a11y.reads_unchanged(&buses, mark)
    }

    fn heard_changes(&self, near: &[Obj]) -> bool {
        !near.is_empty() && near.iter().all(|o| self.a11y.reads_heard(&o.bus))
    }

    /// Apps known to send change events: they did since we listen, or
    /// their toolkit always does for registered events. No document of
    /// theirs may be loading (a page waiting for the network sends none).
    async fn may_keep(&self, near: &[Obj]) -> bool {
        let mut buses: Vec<&str> = near.iter().map(|o| o.bus.as_ref()).collect();
        buses.sort_unstable();
        buses.dedup();
        let (loading, sends) = tokio::join!(
            self.loading(near),
            futures_util::future::join_all(buses.iter().map(|bus| async move {
                self.a11y.reads_heard(bus) || {
                    let toolkit = self.toolkit(bus).await.to_lowercase();
                    EVENT_TOOLKITS.contains(&toolkit.as_str())
                }
            }))
        );
        !buses.is_empty() && !loading && sends.into_iter().all(|s| s)
    }

    async fn still_there(&self, id: &Obj) -> bool {
        self.a11y.still_there(id).await
    }

    async fn active_app(&self) -> String {
        match &self.comp {
            Compositor::Kde(_) => self.a11y.active_app().await,
            Compositor::Hyprland(h) => match h.active_window().await.ok().flatten() {
                Some(c) => Self::client_app_name(&self.app_names_by_pid().await, &c),
                None => String::new(),
            },
        }
    }

    async fn self_client(&self) -> crate::selfguard::SelfClient {
        let mut me = crate::selfguard::SelfClient::walk(
            std::os::unix::process::parent_id(),
            terminals::proc_entry,
        );
        // The Konsole tab the client was started in, also when the client
        // outlived the process that started it (a daemon reparented).
        if let Some((konsole, shell)) = konsole::own_session(&self.session).await {
            me.add(konsole, "konsole", terminals::tty_of(shell));
        }
        // Under Claude Code's daemon the client the user sees is no
        // ancestor: remember what the daemon runs to tell its clients.
        let env_bg = std::env::var("CLAUDE_CODE_SESSION_KIND").is_ok_and(|v| v == "bg")
            || std::env::var("CLAUDE_BG_BACKEND").is_ok_and(|v| v == "daemon");
        me.mark_daemon(env_bg, terminals::exe_and_argv);
        me
    }

    async fn client_tabs(
        &self,
        me: &crate::selfguard::SelfClient,
    ) -> Vec<crate::selfguard::ClientTab> {
        if !me.daemon {
            return Vec::new();
        }
        let me = me.clone();
        tokio::task::spawn_blocking(move || {
            let stats = terminals::read_stats();
            terminals::client_holders(&stats, |pid| is_client(&me, pid))
                .into_iter()
                // The daemon's own sessions, on the ptys its hosts hold.
                .filter(|(_, holder)| {
                    !terminals::exe_and_argv(*holder)
                        .is_some_and(|(_, argv)| crate::selfguard::background_cmd(&argv))
                })
                .map(|(tty, pid)| crate::selfguard::ClientTab {
                    tty,
                    terminal: crate::selfguard::Proc {
                        pid,
                        name: terminals::proc_entry(pid)
                            .map(|e| crate::selfguard::norm(&e.1))
                            .unwrap_or_default(),
                    },
                })
                .collect()
        })
        .await
        .unwrap_or_default()
    }

    async fn active_pid(&self) -> Option<u32> {
        match &self.comp {
            Compositor::Kde(_) => {
                let bus = match self.a11y.recent_active_bus(ACTIVE_PID_AGE) {
                    Some(bus) => bus,
                    None => {
                        self.a11y.active_app().await;
                        self.a11y.recent_active_bus(ACTIVE_PID_AGE)?
                    }
                };
                self.pid(&bus).await
            }
            Compositor::Hyprland(h) => {
                let c = h.active_window().await.ok().flatten()?;
                c["pid"].as_u64().and_then(|p| u32::try_from(p).ok())
            }
        }
    }

    async fn term_view(
        &self,
        pid: u32,
        title: Option<&str>,
        me: &crate::selfguard::SelfClient,
    ) -> crate::selfguard::TermView {
        let me = me.clone();
        let (ptys, clients) = tokio::task::spawn_blocking(move || {
            let stats = terminals::read_stats();
            let ptys = terminals::ptys_of(pid, &stats);
            let clients = if me.daemon && !ptys.is_empty() {
                terminals::client_ptys(pid, &stats, |p| is_client(&me, p))
            } else {
                Vec::new()
            };
            (ptys, clients)
        })
        .await
        .unwrap_or_default();
        let mut view = crate::selfguard::TermView {
            ptys,
            clients,
            ..Default::default()
        };
        if view.ptys.is_empty() {
            return view;
        }
        view.name = terminals::proc_entry(pid).map(|e| e.1).unwrap_or_default();
        let caption = async || match title {
            Some(t) => Some(t.to_string()),
            None => self.active_caption().await,
        };
        if let Some(tabs) = konsole::tabs(&self.session, pid, caption).await {
            view.shown = terminals::tty_of(tabs.shown);
            view.tabs = Some(tabs.all.into_iter().filter_map(terminals::tty_of).collect());
        }
        view
    }

    async fn term_tab(&self, pid: u32, tty: &str) -> Option<crate::backend::TermTab> {
        let t = konsole::tab(&self.session, pid, tty, terminals::tty_of).await?;
        Some(crate::backend::TermTab {
            front: t.front,
            shown: t.shown,
            handle: format!("{}\n{}\n{}", t.service, t.window, t.session),
        })
    }

    async fn show_tab(&self, tab: &crate::backend::TermTab) -> R<()> {
        let mut parts = tab.handle.split('\n');
        let (Some(service), Some(window), Some(session)) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err("not a Konsole tab".into());
        };
        let tab = konsole::Tab {
            service: service.into(),
            window: window.into(),
            session: session.parse().map_err(|_| "not a Konsole tab")?,
            front: tab.front.clone(),
            shown: tab.shown,
        };
        konsole::show(&self.session, &tab).await
    }

    async fn element_pid(&self, id: &Obj) -> Option<u32> {
        self.pid(&id.bus).await
    }

    async fn info(&self, id: &Obj, text_limit: usize) -> Info<Obj> {
        self.a11y.info(id, text_limit).await
    }

    async fn identity(&self, id: &Obj) -> (String, String) {
        self.a11y.identity(id).await
    }

    async fn identity_checked(&self, id: &Obj) -> (String, Option<String>) {
        self.a11y.identity_checked(id).await
    }

    async fn prefetch(
        &self,
        cache: &mut Cache<Obj>,
        roots: Vec<Obj>,
        only_showing: bool,
        text_limit: usize,
        limit: usize,
    ) {
        self.a11y
            .prefetch(cache, roots, only_showing, text_limit, limit)
            .await
    }

    async fn prefetch_with(&self, cache: &mut Cache<Obj>, roots: Vec<Obj>, f: &Fetch) {
        self.a11y.prefetch_with(cache, roots, f).await
    }

    async fn fill_actions(&self, cache: &mut Cache<Obj>, ids: &[Obj]) {
        self.a11y.fill_actions(cache, ids).await
    }

    async fn embedded_document(&self, window: &Obj) -> Option<Obj> {
        self.a11y.relation(window, atspi::RELATION_EMBEDS).await
    }

    async fn page(&self, doc: &Obj) -> Option<crate::backend::Page> {
        let (role, states, title, url) = tokio::join!(
            self.a11y.role(doc),
            self.a11y.states(doc),
            self.a11y.name(doc),
            self.a11y.document_url(doc)
        );
        let states = states?;
        let shown = atspi::has(states, atspi::SHOWING) && !atspi::has(states, atspi::DEFUNCT);
        (shown && crate::render::DOCUMENT_ROLES.contains(&role.as_str())).then(|| {
            crate::backend::Page {
                title: title.trim().to_string(),
                url,
                busy: atspi::has(states, atspi::BUSY),
            }
        })
    }

    async fn loading(&self, windows: &[Obj]) -> bool {
        let busy = futures_util::future::join_all(windows.iter().map(|w| async move {
            match self.embedded_document(w).await {
                Some(doc) => self.a11y.has_state(&doc, atspi::BUSY).await,
                None => false,
            }
        }))
        .await;
        busy.into_iter().any(|b| b)
    }

    /// Not in Firefox: opening a menu of its (hidden) menu bar through
    /// DoAction hung or crashed a freshly started Firefox in tests (an
    /// abort on invalid UTF-8 in a D-Bus message), most times.
    async fn may_open_menu(&self, id: &Obj) -> bool {
        !self.toolkit(&id.bus).await.eq_ignore_ascii_case("gecko")
    }

    async fn object_id(&self, id: &Obj) -> String {
        self.a11y.accessible_id(id).await
    }

    async fn label_target(&self, id: &Obj) -> Option<Obj> {
        self.a11y.relation(id, atspi::RELATION_LABEL_FOR).await
    }

    async fn labels(&self, id: &Obj) -> Vec<String> {
        self.a11y.labels(id).await
    }

    async fn actions(&self, id: &Obj) -> Vec<String> {
        self.a11y.actions(id).await
    }

    async fn do_action(&self, id: &Obj, index: usize) -> R<bool> {
        self.a11y.do_action(id, index as i32).await
    }

    async fn toggles(&self, id: &Obj) -> Toggles {
        let st = self.a11y.states(id).await.unwrap_or(0);
        let has = |bit| atspi::has(st, bit);
        let showing = has(atspi::SHOWING);
        let offscreen = !showing && {
            let parent = match has(atspi::VISIBLE) {
                true => None,
                false => match self.a11y.parent(id).await {
                    Some(p) => {
                        let (role, pst) = tokio::join!(self.a11y.role(&p), self.a11y.states(&p));
                        Some((role, pst.is_some_and(|s| atspi::has(s, atspi::SHOWING))))
                    }
                    None => None,
                },
            };
            scrolled_away(
                has(atspi::VISIBLE),
                parent.as_ref().map(|(r, s)| (r.as_str(), *s)),
            )
        };
        Toggles {
            checkable: has(atspi::CHECKABLE),
            checked: has(atspi::CHECKED) || has(atspi::PRESSED),
            expandable: has(atspi::EXPANDABLE),
            expanded: has(atspi::EXPANDED),
            selected: has(atspi::SELECTED),
            popup: has(atspi::HAS_POPUP),
            showing,
            offscreen,
            disabled: !has(atspi::ENABLED),
        }
    }

    /// SelectChild adds to a multi-selection list's selection: cleared
    /// first there, so the entry ends up the only one selected.
    async fn select_item(&self, item: &Obj) -> R<bool> {
        let parent = self.a11y.parent(item).await.ok_or_else(|| {
            crate::delivery::nothing_sent("the entry has no parent to select it in")
        })?;
        let (ifaces, index, st) = tokio::join!(
            self.a11y.interfaces(&parent),
            self.a11y.index_in_parent(item),
            self.a11y.states(&parent)
        );
        if !ifaces.iter().any(|i| i == "org.a11y.atspi.Selection") {
            return Err(crate::delivery::nothing_sent(
                "its list offers no accessibility selection",
            ));
        }
        let index = index.map_err(crate::delivery::nothing_sent)?;
        if st.is_some_and(|s| atspi::has(s, atspi::MULTISELECTABLE)) {
            self.a11y.clear_selection(&parent).await?;
        }
        self.a11y.select_child(&parent, index).await
    }

    /// ScrollTo on the element, else on its nearest ancestors (an element
    /// without a Component, a text leaf, lives in one that has it).
    async fn scroll_into_view(&self, id: &Obj) -> R<bool> {
        let mut cur = Some(id.clone());
        let mut first_err = None;
        for _ in 0..SCROLL_TO_LEVELS {
            let Some(o) = cur else { break };
            match self.a11y.scroll_to(&o).await {
                Ok(true) => return Ok(true),
                Ok(false) => {}
                Err(e) => {
                    first_err.get_or_insert(e);
                }
            }
            cur = self.a11y.parent(&o).await;
        }
        match first_err {
            Some(e) => Err(format!("ScrollTo: {e}")),
            None => Ok(false),
        }
    }

    async fn scroll_container(&self, id: &Obj) -> Option<Obj> {
        // Ancestors up to the window (or the first that is not an item
        // view, which `pick_scroll_container` takes without looking on).
        let mut chain: Vec<(String, bool)> = Vec::new();
        let mut objs: Vec<Obj> = Vec::new();
        let mut cur = self.a11y.parent(id).await;
        for _ in 0..SCROLL_CONTAINER_LEVELS {
            let Some(o) = cur else { break };
            let (role, st) = tokio::join!(self.a11y.role(&o), self.a11y.states(&o));
            let showing = st.is_some_and(|st| atspi::has(st, atspi::SHOWING));
            let done = matches!(
                role.as_str(),
                "frame" | "window" | "dialog" | "document web"
            ) || (showing
                && SCROLL_ROLES.contains(&role.as_str())
                && !ITEM_VIEW_ROLES.contains(&role.as_str()));
            chain.push((role, showing));
            cur = self.a11y.parent(&o).await;
            objs.push(o);
            if done {
                break;
            }
        }
        pick_scroll_container(&chain).map(|i| objs[i].clone())
    }

    async fn wheel_point(&self, pane: &Obj) -> R<(i32, i32)> {
        let (center, frame, ext) = tokio::join!(
            self.element_center(pane),
            self.a11y.frame_of(pane),
            self.a11y.extents(pane, atspi::COORD_WINDOW)
        );
        let (x, y) = center?;
        let (Some(frame), Ok(ext)) = (frame, ext) else {
            return Ok((x, y));
        };
        let Ok(win) = self.a11y.extents(&frame, atspi::COORD_WINDOW).await else {
            return Ok((x, y));
        };
        let (dx, dy) = clip_offset(ext, win)
            .ok_or("its scrollable container lies outside its window; no wheel turned")?;
        Ok((x + dx, y + dy))
    }

    async fn toolkit_of(&self, id: &Obj) -> String {
        self.toolkit(&id.bus).await.to_lowercase()
    }

    async fn edit_states(&self, id: &Obj) -> Option<(bool, bool)> {
        let st = self.a11y.states(id).await?;
        let bit = |b: u32| st & (1u64 << b) != 0;
        Some((bit(atspi::EDITABLE), bit(atspi::MULTI_LINE)))
    }

    async fn full_text(&self, id: &Obj, limit: usize) -> R<String> {
        if self
            .a11y
            .interfaces(id)
            .await
            .iter()
            .any(|i| i == "org.a11y.atspi.Text")
        {
            self.a11y
                .text(id, limit.min(i32::MAX as usize) as i32)
                .await
        } else {
            Ok(self.a11y.name(id).await)
        }
    }

    async fn set_text(&self, id: &Obj, text: &str) -> R<bool> {
        if !self
            .a11y
            .interfaces(id)
            .await
            .iter()
            .any(|i| i == "org.a11y.atspi.EditableText")
        {
            return Err("element is not editable text; use focus + type".into());
        }
        self.a11y.set_text(id, text).await
    }

    fn app_key(&self, id: &Obj) -> Option<String> {
        // A unique connection name, never reused for another process.
        Some(id.bus.to_string())
    }

    async fn focused(&self) -> Option<Focused<Obj>> {
        // Focus events keep the hint current; check it still holds focus,
        // and that its own app has the active window. The app's name comes
        // from the hint's own bus (a unique connection name, never reused),
        // so the caller checks the right app against the allowlist even
        // when the input moved focus to another app. All of it in one go:
        // two round trips, instead of a registry scan and then a fetch of
        // children and text the note never shows.
        let a11y = &self.a11y;
        let hint = a11y.focus_hint()?;
        let app = Self::app_of(&hint);
        let in_front = async {
            match &self.comp {
                Compositor::Kde(_) => self.app_active(&app).await,
                // Hyprland's active window is not an AT-SPI state: the
                // hint's process (cached per bus) must own the client in front.
                Compositor::Hyprland(h) => {
                    let (pid, aw) = tokio::join!(self.pid(&hint.bus), h.active_window());
                    match (pid, aw) {
                        (Some(pid), Ok(Some(aw))) => aw["pid"].as_i64() == Some(i64::from(pid)),
                        _ => false,
                    }
                }
            }
        };
        let (name, active, (role, label, states, actions)) =
            tokio::join!(a11y.name(&app), in_front, async {
                tokio::join!(
                    a11y.role(&hint),
                    a11y.name(&hint),
                    a11y.states(&hint),
                    // No Action interface: an error, so no actions.
                    a11y.actions(&hint)
                )
            });
        let st = states?;
        if !active || !atspi::has(st, atspi::FOCUSED) || role.is_empty() || name.is_empty() {
            return None;
        }
        let info = Info {
            role,
            name: label,
            states: atspi::state_labels(Some(st)),
            showing: atspi::has(st, atspi::SHOWING),
            actions,
            text: None,
            children: Vec::new(),
            operable: false,
        };
        Some(Focused {
            id: hint,
            info,
            app: name,
        })
    }

    async fn element_at(&self, x: i64, y: i64) -> Option<Focused<Obj>> {
        // Hyprland: no name rather than one off by a toolkit's shadow
        // (see `hypr_center`).
        let Compositor::Kde(kwin) = &self.comp else {
            return None;
        };
        let hit = tokio::time::timeout(HIT_LIMIT, self.kde_element_at(kwin, x, y)).await;
        hit.ok().flatten()
    }

    async fn is_focused(&self, id: &Obj) -> bool {
        self.a11y.has_state(id, atspi::FOCUSED).await
    }

    async fn try_focus(&self, id: &Obj) -> R<Option<String>> {
        // Qt only honours GrabFocus when the element exposes a "Set Focus"
        // action, so try both before the caller falls back to a click.
        let (ifaces, actions, role, toolkit) = tokio::join!(
            self.a11y.interfaces(id),
            self.a11y.actions(id),
            self.a11y.role(id),
            self.toolkit(&id.bus)
        );
        if !ifaces.iter().any(|i| i == "org.a11y.atspi.Component") {
            return Err("element cannot take focus".into());
        }
        // Gecko moves focus in the page's process: it shows later.
        let wait = if toolkit.eq_ignore_ascii_case("gecko") {
            FOCUS_POLL_GECKO
        } else {
            FOCUS_POLL
        };
        if self.focus_should_try(id, &role, FocusMethod::GrabFocus) {
            let ok = self.a11y.grab_focus(id).await && poll(wait, || self.is_focused(id)).await;
            self.focus_note(id, &role, FocusMethod::GrabFocus, ok);
            if ok {
                return Ok(Some("grab_focus".into()));
            }
        }
        let names: Vec<String> = actions
            .iter()
            .map(|n| n.to_lowercase().replace(' ', ""))
            .collect();
        if let Some(i) = names.iter().position(|n| n == "setfocus")
            && self.focus_should_try(id, &role, FocusMethod::SetFocusAction)
        {
            let _ = self.a11y.do_action(id, i as i32).await;
            let ok = poll(wait, || self.is_focused(id)).await;
            self.focus_note(id, &role, FocusMethod::SetFocusAction, ok);
            if ok {
                return Ok(Some("set focus action".into()));
            }
        }
        Ok(None)
    }

    async fn element_center(&self, id: &Obj) -> R<(i32, i32)> {
        self.element_centers(std::slice::from_ref(id))
            .await
            .pop()
            .unwrap_or_else(|| Err(NO_AREA.into()))
    }

    async fn element_center_in(&self, id: &Obj, frame: &Obj) -> R<(i32, i32)> {
        self.element_centers_in(&[(id.clone(), frame.clone())])
            .await
            .pop()
            .unwrap_or_else(|| Err(NO_AREA.into()))
    }

    async fn element_centers_in(&self, items: &[(Obj, Obj)]) -> Vec<R<(i32, i32)>> {
        let Compositor::Kde(kwin) = &self.comp else {
            let ids: Vec<Obj> = items.iter().map(|(id, _)| id.clone()).collect();
            return self.element_centers(&ids).await;
        };
        // As `element_centers`, with the frames known: no walk up to them.
        let a11y = &self.a11y;
        let (origin, parts) = tokio::join!(
            kwin.active_window_origin(),
            futures_util::future::join_all(items.iter().map(|(id, frame)| async move {
                tokio::join!(
                    a11y.has_state(frame, atspi::ACTIVE),
                    a11y.extents(id, atspi::COORD_WINDOW)
                )
            }))
        );
        parts
            .into_iter()
            .map(|(frame_active, ext)| screen_center(frame_active, ext, &origin))
            .collect()
    }

    async fn has_area(&self, ids: &[Obj]) -> Vec<Option<bool>> {
        // The size alone: one read each, no walk up to the window and no
        // look at which one is active. Window coordinates suit X11
        // clients too, as only the size counts.
        futures_util::future::join_all(ids.iter().map(|id| async move {
            let ext = self.a11y.extents(id, atspi::COORD_WINDOW).await;
            ext.is_ok().then(|| !zero_size(&ext))
        }))
        .await
    }

    async fn element_boxes(
        &self,
        target: &ShotTarget,
        ids: &[Obj],
    ) -> Vec<Option<(f64, f64, f64, f64)>> {
        // Window coordinates from the client origin KWin gave with the
        // window (Hyprland: none, as for `element_at`).
        let Some((gx, gy)) = target.client else {
            return vec![None; ids.len()];
        };
        futures_util::future::join_all(ids.iter().map(|id| async move {
            let (x, y, w, h) = self.a11y.extents(id, atspi::COORD_WINDOW).await.ok()?;
            (w > 0 && h > 0).then(|| {
                (
                    gx + f64::from(x),
                    gy + f64::from(y),
                    f64::from(w),
                    f64::from(h),
                )
            })
        }))
        .await
    }

    async fn element_centers(&self, ids: &[Obj]) -> Vec<R<(i32, i32)>> {
        let kwin = match &self.comp {
            Compositor::Kde(kwin) => kwin,
            Compositor::Hyprland(h) => {
                // One look at the window in front for all the elements.
                let aw = match h.active_window().await {
                    Ok(aw) => aw,
                    Err(e) => return ids.iter().map(|_| Err(e.clone())).collect(),
                };
                return futures_util::future::join_all(
                    ids.iter().map(|id| self.hypr_center(aw.as_ref(), id)),
                )
                .await;
            }
        };
        let a11y = &self.a11y;
        // AT-SPI extents are relative to the toplevel surface on Wayland,
        // so add the active window's client origin: one KWin script for
        // all the elements.
        let (origin, parts) = tokio::join!(
            kwin.active_window_origin(),
            futures_util::future::join_all(ids.iter().map(|id| async move {
                tokio::join!(self.frame_active(id), a11y.extents(id, atspi::COORD_WINDOW))
            }))
        );
        parts
            .into_iter()
            .map(|(frame_active, ext)| screen_center(frame_active, ext, &origin))
            .collect()
    }

    fn check_combo(&self, combo: &str) -> R<()> {
        input::parse_combo(combo).map(|_| ())
    }

    async fn press_combo(&self, combo: &str) -> R<()> {
        self.input.press_combo(combo).await
    }

    async fn type_text(&self, text: &str) -> R<String> {
        if text.is_empty() {
            return Ok(String::new());
        }
        if matches!(self.comp, Compositor::Hyprland(_)) && which("wtype") {
            // wtype uses the virtual-keyboard protocol: Unicode-safe and
            // leaves the clipboard alone.
            for args in hyprland::wtype_commands(text) {
                let status = tokio::process::Command::new("wtype")
                    .args(&args)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status()
                    .await
                    .map_err(|e| format!("wtype: {e}"))?;
                if !status.success() {
                    return Err(format!("wtype failed: {status}"));
                }
            }
            return Ok(String::new());
        }
        if matches!(self.comp, Compositor::Kde(_)) && self.insert_at_caret(text).await? {
            return Ok(String::new());
        }
        self.paste(text).await
    }

    async fn clipboard_get(&self, limit: usize) -> R<Clip> {
        let mimes = clipboard::mime_types().await?;
        Ok(match clipboard::classify(&mimes) {
            clipboard::Kind::Empty => Clip::Empty,
            clipboard::Kind::Text { secret: true } => Clip::Secret,
            clipboard::Kind::Text { secret: false } => {
                // A character is at most 4 bytes in UTF-8.
                let (bytes, more) = clipboard::read_text(limit.saturating_mul(4)).await?;
                let (text, cut) = clipboard::cap_chars(&bytes, limit);
                Clip::Text {
                    text,
                    truncated: cut || more,
                }
            }
            clipboard::Kind::Files | clipboard::Kind::Other(_) => Clip::Other(mimes),
        })
    }

    async fn clipboard_set(&self, text: &str) -> R<()> {
        set_clipboard(text).await
    }

    async fn pointer(&self, x: i64, y: i64, button: &str, clicks: i64, scroll: i64) -> R<()> {
        input::button_code(button).map_err(crate::delivery::nothing_sent)?;
        crate::trace::time("move_pointer", self.move_pointer(x, y)).await?;
        crate::trace::time("buttons", self.input.buttons(button, clicks, scroll)).await
    }

    async fn indicate(&self, label: &str) {
        // Busy (a screenshot waits for it to hide): skip rather than delay
        // the action.
        let Ok(mut ind) = self.indicator.try_lock() else {
            return;
        };
        if ind.spawn() {
            ind.send(&format!("show {}", label.replace('\n', " ")), true)
                .await;
        }
    }

    async fn move_pointer(&self, x: i64, y: i64) -> R<()> {
        if let Ok(mut ind) = self.indicator.try_lock()
            && ind.child.is_some()
        {
            crate::trace::time("indicator point", ind.send(&format!("point {x} {y}"), true)).await;
        }
        match &self.comp {
            Compositor::Kde(kwin) => {
                let (x0, y0, x1, y1) = crate::trace::time("screen_box", kwin.screen_box()).await;
                let ax = ((x - x0 as i64) * input::ABS_MAX as i64 / (x1 - x0).max(1) as i64) as i32;
                let ay = ((y - y0 as i64) * input::ABS_MAX as i64 / (y1 - y0).max(1) as i64) as i32;
                crate::trace::time("move_abs", self.input.move_abs(ax, ay)).await?;
            }
            Compositor::Hyprland(h) => {
                // Hyprland places the cursor exactly; uinput only supplies
                // buttons. Its main loop handles the request in full (moves
                // the cursor, sends the motion to the surface under it)
                // before it replies, and the same loop reads the uinput
                // buttons through libinput: a button emitted after the reply
                // is handled after the move. The position read back confirms
                // the move took (it is clamped outside every monitor); only
                // an unconfirmed move gets the old fixed wait.
                h.dispatch(&format!("movecursor {x} {y}")).await?;
                if !h
                    .cursor_pos()
                    .await
                    .is_ok_and(|(cx, cy)| (cx - x).abs() <= 1 && (cy - y).abs() <= 1)
                {
                    self.input.settle().await;
                }
            }
        }
        Ok(())
    }

    async fn button(&self, button: &str, down: bool) -> R<()> {
        self.input.button(button, down).await
    }

    async fn key(&self, key: &str, down: bool) -> R<()> {
        self.input.key(key, down).await
    }

    async fn cursor_position(&self) -> R<(i64, i64)> {
        match &self.comp {
            Compositor::Kde(kwin) => kwin.cursor_pos().await,
            Compositor::Hyprland(h) => h.cursor_pos().await,
        }
    }

    async fn activate_window(&self, query: &str, allowed: &[String]) -> R<Option<Activated>> {
        match &self.comp {
            Compositor::Kde(kwin) => {
                let apps = crate::trace::time("apps_with_pids", self.apps_with_pids()).await;
                let allow = Self::allow_of(allowed, &apps);
                let raised = crate::trace::time("kwin activate", kwin.activate(query, &allow));
                let Some(raised) = raised.await? else {
                    return Err(crate::delivery::nothing_sent(format!(
                        "no window of an allowed app matches '{query}'"
                    )));
                };
                // KWin switches at once; the toolkit reports ACTIVE a moment later.
                if apps.iter().any(|(pid, ..)| *pid == Some(raised.pid)) {
                    let waited = self.kde_wait_active(&raised, &apps);
                    return Ok(crate::trace::time("wait active", waited).await);
                }
                // Its process has no AT-SPI app under that pid: by title.
                let polled = poll(ACTIVATE_WAIT, || self.kde_frame_active(&raised.caption));
                crate::trace::time("wait active (by title)", polled).await;
            }
            Compositor::Hyprland(h) => {
                let q = query.to_lowercase();
                let (clients, apps) = tokio::join!(h.json("clients"), self.apps_with_pids());
                let clients = clients?;
                let names = Self::names_by_pid(&apps);
                // Allowed as `windows` allows them: by pid, else by class.
                let allow = Self::allow_of(allowed, &apps);
                let found = clients
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        if !c["mapped"].as_bool().unwrap_or(true)
                            || c["hidden"].as_bool().unwrap_or(false)
                        {
                            return None;
                        }
                        let pid = c["pid"]
                            .as_i64()
                            .and_then(|p| u32::try_from(p).ok())
                            .unwrap_or(0);
                        let classes = [
                            c["class"].as_str().unwrap_or(""),
                            c["initialClass"].as_str().unwrap_or(""),
                        ];
                        if !allow.permits(pid, &classes) {
                            return None;
                        }
                        let app = Self::client_app_name(&names, c);
                        let title = c["title"].as_str().unwrap_or("");
                        let class = c["class"].as_str().unwrap_or("");
                        crate::backend::window_rank(&q, title, &[&app, class]).map(|r| (r, c))
                    })
                    // The best match; the first of a rank.
                    .min_by_key(|(r, _)| *r)
                    .map(|(_, c)| c);
                let Some(c) = found else {
                    return Err(crate::delivery::nothing_sent(format!(
                        "no window of an allowed app matches '{query}'"
                    )));
                };
                let addr = c["address"].as_str().unwrap_or("");
                h.dispatch(&format!("focuswindow address:{addr}")).await?;
                // Hyprland switches focus while it handles the request, so
                // the first look finds the client in front (measured: every
                // time, 0.05 ms for both requests); the poll only covers a
                // compositor that switches later. The toolkit's own ACTIVE
                // state may lag, but input goes where Hyprland says.
                let in_front = poll(ACTIVATE_WAIT, || async {
                    h.active_window()
                        .await
                        .ok()
                        .flatten()
                        .is_some_and(|aw| aw["address"].as_str() == Some(addr))
                })
                .await;
                if in_front {
                    return Ok(Some(self.hypr_activated(&apps, &names, c).await));
                }
            }
        }
        Ok(None)
    }

    async fn window_app(&self, w: &WindowGeo) -> String {
        self.app_names_by_pid()
            .await
            .remove(&i64::from(w.pid))
            .unwrap_or_else(|| w.app.clone())
    }

    async fn windows(&self, query: &str, allowed: &[String]) -> R<Vec<WindowGeo>> {
        match &self.comp {
            Compositor::Kde(kwin) => {
                let mut list = kwin.windows(query, &self.kwin_allow(allowed).await).await?;
                with_terminals(&mut list).await;
                Ok(list)
            }
            Compositor::Hyprland(h) => {
                let (_, clients) = self.hypr_clients(h, query, allowed).await?;
                let mut list: Vec<WindowGeo> = clients.into_iter().map(|c| c.geo).collect();
                with_terminals(&mut list).await;
                Ok(list)
            }
        }
    }

    async fn windows_quick(&self, query: &str, allowed: &[String]) -> R<Vec<WindowGeo>> {
        match &self.comp {
            Compositor::Kde(kwin) => kwin.windows(query, &self.kwin_allow(allowed).await).await,
            Compositor::Hyprland(h) => Ok(self
                .hypr_clients(h, query, allowed)
                .await?
                .1
                .into_iter()
                .map(|c| c.geo)
                .collect()),
        }
    }

    async fn layout(&self, query: &str, allowed: &[String]) -> Layout {
        let failed = |e| Layout {
            screens: Vec::new(),
            desktops: Vec::new(),
            windows: Err(e),
        };
        match &self.comp {
            Compositor::Kde(kwin) => {
                let allow = self.kwin_allow(allowed).await;
                match kwin.layout(query, &allow).await {
                    Ok((screens, desktops, mut list)) => {
                        with_terminals(&mut list).await;
                        Layout {
                            screens,
                            desktops,
                            windows: Ok(list),
                        }
                    }
                    Err(e) => failed(e),
                }
            }
            Compositor::Hyprland(h) => match self.hypr_clients(h, query, allowed).await {
                Ok((snap, clients)) => {
                    let mut list: Vec<WindowGeo> = clients.into_iter().map(|c| c.geo).collect();
                    with_terminals(&mut list).await;
                    Layout {
                        screens: hyprland::screens_of(&snap.monitors),
                        desktops: hyprland::workspaces_of(&snap),
                        windows: Ok(list),
                    }
                }
                Err(e) => failed(e),
            },
        }
    }

    async fn set_window(
        &self,
        query: &str,
        allowed: &[String],
        change: &WindowChange,
    ) -> R<WindowGeo> {
        match &self.comp {
            Compositor::Kde(kwin) => kwin
                .set_window(query, &self.kwin_allow(allowed).await, change)
                .await?
                .ok_or_else(|| {
                    crate::delivery::nothing_sent(format!(
                        "no window of an allowed app matches '{query}'"
                    ))
                }),
            Compositor::Hyprland(h) => {
                let (snap, clients) = self.hypr_clients(h, query, allowed).await?;
                // The active window when it matches, else the first.
                let c = clients
                    .iter()
                    .find(|c| c.geo.active)
                    .or(clients.first())
                    .ok_or_else(|| {
                        crate::delivery::nothing_sent(format!(
                            "no window of an allowed app matches '{query}'"
                        ))
                    })?;
                let back = hyprland::monitor_workspace(&snap.monitors, c.monitor);
                let desk = match &change.desktop {
                    Some(d) => Some(hyprland::workspace_target(&snap, d)?),
                    None => None,
                };
                h.dispatch_all(&hyprland::change_commands(
                    c,
                    change,
                    back,
                    desk.as_deref(),
                )?)
                .await?;
                // Hyprland applies geometry at once; the caller waits for the
                // app (and the state) by re-reading `windows`.
                let snap = h.snapshot().await?;
                hyprland::clients_of(&snap)
                    .into_iter()
                    .find(|n| n.address == c.address)
                    .map(|n| n.geo)
                    .ok_or_else(|| format!("the window '{}' closed", c.geo.title))
            }
        }
    }

    async fn close_window(&self, query: &str, allowed: &[String]) -> R<WindowGeo> {
        match &self.comp {
            Compositor::Kde(kwin) => {
                kwin.close_window(query, &self.kwin_allow(allowed).await)
                    .await
            }
            Compositor::Hyprland(h) => {
                let (_, clients) = self.hypr_clients(h, query, allowed).await?;
                let [c] = clients.as_slice() else {
                    let list: Vec<WindowGeo> = clients.into_iter().map(|c| c.geo).collect();
                    return Err(crate::backend::not_one_window(query, &list));
                };
                h.dispatch(&hyprland::close_command(c)).await?;
                Ok(c.geo.clone())
            }
        }
    }

    async fn launch(
        &self,
        app: &str,
        args: &[String],
        allowed: &[String],
        wait: Duration,
    ) -> R<Launched> {
        let (name, argv) = (app.to_string(), args.to_vec());
        let r = tokio::task::spawn_blocking(move || launch::resolve(&name, &argv))
            .await
            .map_err(|e| e.to_string())?
            // Not found or not allowed to start: nothing started.
            .map_err(crate::delivery::nothing_sent)?;
        // Windows already open, to tell a new one of a running instance.
        let before = self.all_windows(allowed).await.unwrap_or_default();
        let (pid, exit) = launch::spawn(&r).map_err(crate::delivery::nothing_sent)?;
        let mut out = Launched {
            command: launch::describe(&r),
            pid,
            ..Launched::default()
        };
        if wait.is_zero() {
            out.note = "not waiting for its window (wait_ms=0)".into();
            return Ok(out);
        }
        let start = std::time::Instant::now();
        let hints = launch::arg_hints(args);
        let mut tree = std::collections::HashSet::from([pid]);
        // Rounds since the tree last grew.
        let mut stable = 0;
        let mut ended: Option<std::time::Instant> = None;
        loop {
            let scanned = launch::tree_scan_due(stable);
            if scanned {
                let grown = descendants_of(&tree).await;
                stable = if grown.len() > tree.len() {
                    0
                } else {
                    stable + 1
                };
                tree = grown;
            } else {
                stable += 1;
            }
            // The allowlist's pids are rebuilt each round: the new app
            // joins AT-SPI after it starts.
            let now = self.all_windows(allowed).await?;
            let status = *exit.lock().unwrap();
            if status.is_some() && ended.is_none() {
                ended = Some(std::time::Instant::now());
            }
            let exited = status.zip(ended).map(|(s, t)| (s.success(), t.elapsed()));
            let stage = launch::stage(start.elapsed(), exited);
            let mut picked = launch::pick_window(app, &before, &now, &tree, stage, &hints);
            if picked
                .as_ref()
                .is_some_and(|(_, how)| *how != launch::Found::Own)
                && !scanned
            {
                // A skipped scan must not call the started app's own window
                // the running instance's.
                tree = descendants_of(&tree).await;
                stable = 0;
                picked = launch::pick_window(app, &before, &now, &tree, stage, &hints);
            }
            if let Some((w, how)) = picked {
                let mut found = vec![w.clone()];
                with_terminals(&mut found).await;
                out.window = found.pop();
                out.note = match how {
                    launch::Found::Own => "",
                    launch::Found::New => "opened by the running instance",
                    launch::Found::Existing => "opened in the running instance's window",
                }
                .into();
                return Ok(out);
            }
            if let (Some(s), Some((false, since))) = (status, exited)
                && since >= launch::HANDOFF_GRACE
            {
                return Err(format!(
                    "{} (pid {pid}) exited with {s} without opening a window",
                    out.command
                ));
            }
            if start.elapsed() >= wait {
                return Ok(out);
            }
            tokio::time::sleep(launch::poll_interval(start.elapsed())).await;
        }
    }

    async fn screens(&self) -> Vec<Screen> {
        match &self.comp {
            Compositor::Kde(kwin) => kwin.screens().await.unwrap_or_default(),
            Compositor::Hyprland(h) => h
                .json("monitors")
                .await
                .map(|m| hyprland::screens_of(&m))
                .unwrap_or_default(),
        }
    }

    async fn active_file_dialog(&self) -> R<FileDialog<Obj>> {
        let a11y = &self.a11y;
        // The window in front, as the compositor has it: KWin also names
        // the window it belongs to (a portal dialog's app); Hyprland only
        // its process and title.
        let (active, apps) = match &self.comp {
            Compositor::Kde(kwin) => {
                let (active, apps) = tokio::join!(kwin.active_parent(), a11y.apps_with_windows());
                (active?.ok_or("no active window")?, apps)
            }
            Compositor::Hyprland(h) => {
                let (active, apps) = tokio::join!(h.active_window(), a11y.apps_with_windows());
                let aw = active?.ok_or("no active window")?;
                let caption = aw["title"].clone();
                (
                    serde_json::json!({"pid": aw["pid"], "caption": caption}),
                    apps,
                )
            }
        };
        // The accessible window in front: of the process the compositor
        // names, the ACTIVE one (KDE), else (Hyprland sets no ACTIVE state)
        // the one titled as the compositor's.
        let pid = active["pid"].as_i64();
        let caption = active["caption"].as_str().unwrap_or("").trim().to_string();
        let mut found = None;
        'apps: for (app, name, windows) in apps {
            if self.pid(&app.bus).await.map(i64::from) != pid {
                continue;
            }
            for w in &windows {
                if a11y.has_state(w, atspi::ACTIVE).await {
                    found = Some((name.clone(), w.clone()));
                    break 'apps;
                }
            }
            if !caption.is_empty() {
                for w in &windows {
                    if a11y.name(w).await.trim() == caption {
                        found = Some((name.clone(), w.clone()));
                        break 'apps;
                    }
                }
            }
        }
        let (app, window) = found.ok_or(NOT_A_FILE_DIALOG)?;
        if a11y.role(&window).await != "dialog" {
            return Err(NOT_A_FILE_DIALOG.into());
        }
        let (field, accept) = self.file_dialog_parts(&window).await;
        let field = field.ok_or(NOT_A_FILE_DIALOG)?;
        let parent = if active["parent"].is_object() {
            let names = self.app_names_by_pid().await;
            Some(Self::client_app_name(&names, &active["parent"]))
        } else {
            None
        };
        let titles = vec![
            active["caption"].as_str().unwrap_or("").trim().to_string(),
            a11y.name(&window).await.trim().to_string(),
        ];
        Ok(FileDialog {
            window,
            app: app.to_lowercase(),
            titles,
            parent,
            field,
            accept,
        })
    }

    async fn doctor(&self) -> Vec<Check> {
        let mut out = Vec::new();
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let wayland = env("WAYLAND_DISPLAY");
        out.push(Check {
            name: "session",
            ok: !wayland.is_empty(),
            detail: format!(
                "{} on {} (WAYLAND_DISPLAY={}, XDG_SESSION_TYPE={})",
                match &self.comp {
                    Compositor::Kde(_) => "KDE Plasma",
                    Compositor::Hyprland(_) => "Hyprland",
                },
                if wayland.is_empty() {
                    "no Wayland display"
                } else {
                    "Wayland"
                },
                if wayland.is_empty() {
                    "unset"
                } else {
                    &wayland
                },
                env("XDG_SESSION_TYPE"),
            ),
        });
        let apps = self.a11y.applications().await;
        out.push(Check {
            name: "accessibility (AT-SPI)",
            ok: !apps.is_empty(),
            detail: if apps.is_empty() {
                "no applications registered on the AT-SPI bus; is at-spi2-core running?".into()
            } else {
                format!("{} applications registered", apps.len())
            },
        });
        let input = self.input.clone();
        let (kbd, ptr) = tokio::task::spawn_blocking(move || input.check())
            .await
            .unwrap_or_else(|e| (Err(e.to_string()), Err(e.to_string())));
        for (name, r) in [
            ("virtual keyboard (uinput)", kbd),
            ("virtual pointer (uinput)", ptr),
        ] {
            out.push(Check {
                name,
                ok: r.is_ok(),
                detail: r.err().unwrap_or_else(|| "ready".into()),
            });
        }
        match &self.comp {
            Compositor::Kde(kwin) => {
                let script = kwin.query("1").await;
                out.push(Check {
                    name: "KWin scripting",
                    ok: matches!(&script, Ok(Some(v)) if v == "1"),
                    detail: match script {
                        Ok(Some(_)) => "window queries and activation work".into(),
                        Ok(None) => "script ran but did not answer".into(),
                        Err(e) => e,
                    },
                });
                let screens = kwin.screens().await.unwrap_or_default();
                out.push(Check {
                    name: "screens",
                    ok: !screens.is_empty(),
                    detail: screens_line(&screens),
                });
                let fallback = self.shot_unauthorized.load(Ordering::Relaxed);
                out.push(Check {
                    name: "screenshot",
                    ok: !fallback || which("spectacle"),
                    detail: match (fallback, which("spectacle")) {
                        (true, true) => "KWin refused ScreenShot2; using spectacle (slower)".into(),
                        (true, false) => "KWin refused ScreenShot2 and spectacle is not \
                                          installed: no screenshots"
                            .into(),
                        (false, _) => "KWin ScreenShot2 (spectacle if KWin refuses it)".into(),
                    },
                });
            }
            Compositor::Hyprland(h) => {
                let ok = h.json("version").await;
                out.push(Check {
                    name: "hyprctl",
                    ok: ok.is_ok(),
                    detail: ok.err().unwrap_or_else(|| "reachable".into()),
                });
                let screens = self.screens().await;
                out.push(Check {
                    name: "screens",
                    ok: !screens.is_empty(),
                    detail: screens_line(&screens),
                });
                let grim = which("grim");
                out.push(Check {
                    name: "screenshot",
                    ok: grim,
                    detail: match grim {
                        true => "grim".into(),
                        false => "grim is not installed: no screenshots (install grim)".into(),
                    },
                });
            }
        }
        out
    }

    async fn shot_target(&self) -> R<ShotTarget> {
        let mut t = self.shot_target_by_pid().await?;
        // A sandboxed app (Flatpak) reaches the accessibility bus through
        // a proxy, whose pid is not its window's: name it by the window
        // the toolkit reports ACTIVE, as key and click do, when its title
        // is the one in front.
        if t.by_class
            && let Some((app, title)) = self.a11y_active_window().await
            && same_caption(&t.caption, &title)
            && !app.trim().is_empty()
        {
            t.app = app.trim().to_lowercase();
            t.by_class = false;
        }
        Ok(t)
    }

    async fn background_target(
        &self,
        query: &str,
        allowed: &[String],
    ) -> R<Option<(ShotTarget, bool)>> {
        // spectacle, the fallback, captures only the active window.
        let Compositor::Kde(kwin) = &self.comp else {
            return Ok(None);
        };
        if self.shot_unauthorized.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let apps = self.apps_with_pids().await;
        let allow = Self::allow_of(allowed, &apps);
        let Some(p) = kwin.pick_frame(query, &allow).await? else {
            return Ok(None);
        };
        // Minimized or elsewhere: nothing current to capture.
        if p.minimized || !p.here || p.frame.handle.is_none() {
            return Ok(None);
        }
        let target = kde_target(&Self::names_by_pid(&apps), p.frame)?;
        Ok(Some((target, p.active)))
    }

    async fn screenshot(&self, target: &ShotTarget) -> R<Shot> {
        self.hide_indicator().await;
        match &self.comp {
            Compositor::Kde(kwin) => {
                if !self.shot_unauthorized.load(Ordering::Relaxed) {
                    // By its handle: the window checked, even if another
                    // came to the front meanwhile; never the active one
                    // instead.
                    match kwin.capture_window(&target.handle).await {
                        Ok(raw) => {
                            let (path, file) = temp_png()?;
                            drop(file);
                            return Ok(Shot {
                                path: path.display().to_string(),
                                pixels: Some(Box::new(move || image::to_pixels(&raw))),
                                area: target.area,
                            });
                        }
                        // Older KWin without the desktop-file grant: stop asking.
                        Err(e) if e.starts_with(kwin::SHOT_NOT_AUTHORIZED) => {
                            self.shot_unauthorized.store(true, Ordering::Relaxed);
                            // spectacle captures only the window in front: a
                            // window captured in the background is activated
                            // by the next screenshot (`background_target`).
                            let front = kwin.active_frame().await.ok().flatten();
                            if front.and_then(|f| f.handle).as_deref()
                                != Some(target.handle.as_str())
                            {
                                return Err(format!(
                                    "{} {} where it is; nothing captured: take the \
                                     screenshot again to bring it to the front first",
                                    crate::backend::SHOT_REFUSED_BEHIND,
                                    target.describe()
                                ));
                            }
                        }
                        Err(e) => {
                            return Err(format!(
                                "KWin could not capture {}: {e}",
                                target.describe()
                            ));
                        }
                    }
                }
                // spectacle (authorised by its own desktop file) captures
                // whatever is active: kept only when the window checked
                // was in front before and after it ran.
                let front = |f: R<Option<kwin::Frame>>| f.ok().flatten().and_then(|f| f.handle);
                still_target(target, front(kwin.active_frame().await).as_deref())?;
                let (path, file) = temp_png()?;
                drop(file);
                let out = tokio::process::Command::new("spectacle")
                    .args(["-b", "-n", "-a", "-o"])
                    .arg(&path)
                    .output()
                    .await;
                tool_wrote("spectacle (KWin refused ScreenShot2)", out, &path)?;
                if let Err(e) = still_target(target, front(kwin.active_frame().await).as_deref()) {
                    let _ = std::fs::remove_file(&path);
                    return Err(e);
                }
                Ok(Shot {
                    path: path.display().to_string(),
                    pixels: None,
                    area: target.area,
                })
            }
            Compositor::Hyprland(h) => {
                // grim captures a screen area: only once the client checked
                // is still the one in front, at its geometry now.
                let now = h.active_window().await?;
                let handle = now.as_ref().and_then(|c| c["address"].as_str());
                still_target(target, handle)?;
                let area = now.as_ref().and_then(hypr_area).ok_or_else(|| {
                    format!("Hyprland gave no geometry for {}", target.describe())
                })?;
                if !which("grim") {
                    return Err("grim is not installed; screenshots on Hyprland need it".into());
                }
                let (path, file) = temp_png()?;
                drop(file);
                let (x, y, w, h) = area;
                let out = tokio::process::Command::new("grim")
                    .args(["-g", &format!("{x},{y} {w}x{h}")])
                    .arg(&path)
                    .output()
                    .await;
                tool_wrote("grim", out, &path)?;
                Ok(Shot {
                    path: path.display().to_string(),
                    pixels: None,
                    area: Some(area),
                })
            }
        }
    }
}

/// Whether process `pid` is an interactive client of the daemon the server
/// runs under (`SelfClient::is_client`).
fn is_client(me: &crate::selfguard::SelfClient, pid: u32) -> bool {
    terminals::exe_and_argv(pid).is_some_and(|(exe, argv)| me.is_client(&exe, &argv))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
}
