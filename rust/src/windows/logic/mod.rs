//! Platform-independent half of the Windows backend: key tables, the
//! SendInput sequences, UIA role names and the state/action rules of the
//! Python backend. Pure functions only, so the unit tests also run on Linux.

mod clip_formats;
mod file_dialog;
mod geometry;
mod keys;
mod programs;
mod props;
mod store;
#[cfg(test)]
mod tests;
mod text;
mod window_list;

pub use clip_formats::*;
pub use file_dialog::*;
pub use geometry::*;
pub use keys::*;
pub use programs::*;
pub use props::*;
pub use store::*;
pub use text::*;
pub use window_list::*;
