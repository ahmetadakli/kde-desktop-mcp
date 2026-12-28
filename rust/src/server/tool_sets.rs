//! Which tools take which checks and notes, by name.

/// Tools that change nothing an app shows (without `window`, which may
/// activate one): they keep and reuse reads. A batch's steps count one by
/// one. Every other tool drops the kept reads.
pub(crate) const READ_ONLY_TOOLS: [&str; 12] = [
    "apps",
    "tree",
    "find",
    "get_text",
    "wait_for",
    "wait_idle",
    "pause",
    "windows",
    "doctor",
    "cursor_position",
    "screenshot",
    "batch",
];

/// Tools that send keyboard or pointer input, run an app's actions (`act`
/// presses buttons and opens menus; `set_text` may retype through the
/// keyboard), or use the clipboard that type_text pastes through; they run
/// one at a time.
pub(crate) const INPUT_TOOLS: [&str; 15] = [
    "act",
    "menu",
    "set_text",
    "focus",
    "click",
    "drag",
    "scroll",
    "key",
    "type_text",
    "mouse",
    "activate_window",
    "clipboard_get",
    "clipboard_set",
    "file_dialog",
    "hold",
];

/// Tools that act on the seat or what the user sees: they pause while the
/// user uses the keyboard or mouse, and stop after the stop shortcut. The
/// clipboard tools send no input and are not held up.
pub(crate) const GATED_TOOLS: [&str; 16] = [
    "act",
    "menu",
    "close_window",
    "hold",
    "set_text",
    "focus",
    "click",
    "drag",
    "scroll",
    "key",
    "type_text",
    "mouse",
    "activate_window",
    "file_dialog",
    "move_window",
    "launch",
];

/// Tools whose replies and errors say whether input was sent (`delivery`):
/// the gated ones and clipboard_set. A batch says it per step and when it
/// stops.
pub(crate) const DELIVERY_TOOLS: [&str; 17] = [
    "act",
    "menu",
    "close_window",
    "hold",
    "set_text",
    "focus",
    "click",
    "drag",
    "scroll",
    "key",
    "type_text",
    "mouse",
    "activate_window",
    "file_dialog",
    "move_window",
    "launch",
    "clipboard_set",
];

/// Tools whose failure reply ends with what is on screen (`where_note`).
pub(crate) const CONTEXT_TOOLS: [&str; 14] = [
    "act",
    "click",
    "focus",
    "get_text",
    "set_text",
    "scroll",
    "drag",
    "wait_for",
    "wait_idle",
    "menu",
    "key",
    "type_text",
    "mouse",
    "find",
];

/// Input tools that, without `observe`, note when another window came to
/// the front. activate_window says so itself; act, menu and close_window
/// report the effect line by default.
pub(crate) const WINDOW_NOTE_TOOLS: [&str; 9] = [
    "click",
    "focus",
    "key",
    "type_text",
    "mouse",
    "set_text",
    "scroll",
    "drag",
    "file_dialog",
];

/// Input tools that, without `observe`, list the menus, popups and dialogs
/// the input opened (`Server::opened_note`); act, menu and close_window do
/// it with their effect line.
pub(crate) const SURFACE_TOOLS: [&str; 4] = ["click", "mouse", "key", "type_text"];

/// Tools that never call `Server::permit` (they reach no app, or only read
/// with a tier every allowed app has); `call_inner` handles their
/// confirmation.
pub(crate) const NO_PERMIT_TOOLS: [&str; 11] = [
    "apps",
    "windows",
    "doctor",
    "tree",
    "find",
    "wait_for",
    "wait_idle",
    "cursor_position",
    "pause",
    "activate_window",
    "batch",
];
