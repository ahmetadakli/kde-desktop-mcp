//! Tree and search output over already-fetched nodes. Pure functions: when a
//! node they need is missing they return it, the caller fetches and retries.
//! The traversal matches the former Python server, so the "Python ..."
//! notes below name the function each one reproduces; the output is more
//! compact (one-space indent, runs of plain siblings on one line, Qt's
//! "Set Focus" action left out).
//!
//! Other modules name everything as `render::x`; the files are only where
//! things live.

mod chrome;
mod closest;
mod container_text;
mod describe;
mod find;
mod fingerprint;
mod format;
mod locate;
mod marks;
mod menu;
mod nodes;
mod query;
mod roles;
mod surfaces;
#[cfg(test)]
mod tests;
mod text;
mod walk;
mod windows;

pub use chrome::chrome_line;
pub use closest::closest;
pub use container_text::{container_text, has_embedded_objects};
pub use describe::{
    PREVIEW_CHARS, describe, describe_focused, is_protected_role, role_and_name, short_title,
    shown_actions,
};
pub use find::{FIND_MAX_SEEN, FIND_TEXT_LIMIT, find, find_offscreen};
pub use fingerprint::{fingerprint, steady_fingerprint};
pub use format::{Printed, TRUNCATED, format, format_capped};
pub use locate::{Matches, locate_all};
pub use marks::mark_candidates;
pub use menu::{
    MENU_BAR_STOP, holds, is_submenu, menu_bars, menu_items, menu_norm, menu_path,
    pick_by_object_name, pick_menu_item,
};
pub use nodes::Line;
pub use query::label_rank;
pub use roles::{
    DOCUMENT_ROLES, INTERACTIVE_ROLES, is_dialog, role_in, role_matches, role_synonyms,
    synonym_note, with_role_synonyms,
};
pub use surfaces::{
    DIALOG_STOP, SURFACE_ENTRIES, Surface, SurfaceEntries, file_dialog_line, surface_entries,
    surface_kind, surface_line,
};
pub use text::{fold, json_str, py_repr};
pub use walk::{WalkOpts, walk};
pub use windows::{first_with_role, pick_window, showing_documents, window_titled};
