//! The tools, one file each, named as the client calls them. Each is a method
//! of `Server`; their schemas and descriptions are in `crate::schemas`.

pub(super) mod act;
pub(super) mod activate_window;
pub(super) mod apps;
pub(super) mod batch;
pub(super) mod click;
pub(super) mod clipboard;
pub(super) mod close_window;
pub(super) mod cursor_position;
pub(super) mod doctor;
pub(super) mod drag;
pub(super) mod file_dialog;
pub(super) mod find;
pub(super) mod focus;
pub(super) mod get_text;
pub(super) mod hold;
pub(super) mod key;
pub(super) mod launch;
pub(super) mod menu;
pub(super) mod mouse;
pub(super) mod move_window;
pub(super) mod pause;
pub(super) mod screenshot;
pub(super) mod scroll;
pub(super) mod select;
pub(super) mod set_text;
pub(super) mod tree;
pub(super) mod type_text;
pub(super) mod wait_for;
pub(super) mod wait_idle;
pub(super) mod windows;
