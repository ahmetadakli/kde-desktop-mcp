//! Which windows are listed, matched and allowed.

/// Window classes of the shell itself (desktop, taskbars): explorer's, but
/// not windows to list, move or close.
const SHELL_CLASSES: [&str; 4] = [
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
];

/// The frame of a Store app's window; the app runs in its CoreWindow child.
pub const STORE_FRAME_CLASS: &str = "ApplicationFrameWindow";

pub const STORE_CORE_CLASS: &str = "Windows.UI.Core.CoreWindow";

/// The process behind every Store app's frame window.
pub const STORE_FRAME_APP: &str = "applicationframehost";

/// Whether a top-level window is one `windows` lists: shown, not cloaked
/// (a suspended Store app's frame, another virtual desktop), no tool
/// window, titled, and not part of the shell.
pub fn listed_window(
    visible: bool,
    cloaked: bool,
    tool_window: bool,
    class: &str,
    title: &str,
) -> bool {
    visible
        && !cloaked
        && !tool_window
        && !title.trim().is_empty()
        && !SHELL_CLASSES.contains(&class)
}

/// Whether a window of `app` (and, for a Store app's frame, the app it
/// hosts) matches the lower-case query `q`: by title or app; "" matches all.
pub fn window_matches(q: &str, title: &str, app: &str, hosted: &str) -> bool {
    q.is_empty()
        || title.to_lowercase().contains(q)
        || app.contains(q)
        || (!hosted.is_empty() && hosted.contains(q))
}

/// Whether the allowlist lets a window through: its app, or for a Store
/// app's frame only the app it hosts (the frame's own name would get past
/// that app's lower tier).
pub fn window_allowed(allowed: &[String], app: &str, hosted: &str) -> bool {
    let name = if hosted.is_empty() { app } else { hosted };
    allowed.iter().any(|a| a == name)
}

/// The window `move_window` changes among matches in z-order: the active
/// one, else the topmost.
pub fn pick_window(active: &[bool]) -> Option<usize> {
    active
        .iter()
        .position(|a| *a)
        .or((!active.is_empty()).then_some(0))
}
