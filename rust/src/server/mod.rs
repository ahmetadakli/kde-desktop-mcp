//! The tool layer: the platform-independent MCP server over a `Backend`.
//!
//! A request comes in through `protocol`, `call` runs it (order of checks:
//! allowlist and tiers in `permission`, the agent's own terminal in
//! `self_guard`, the user taking over in `gate`), and the tool itself is in
//! `tools/<name>.rs`. What the tools share sits next to this file; the tests
//! in `tests/` run against a fake backend.

mod args;
mod call;
mod client;
mod content;
mod gate;
mod held;
mod locate;
mod notes;
mod observe;
mod paths;
mod permission;
pub mod protocol;
mod reads;
mod refs;
mod self_guard;
mod surfaces;
mod tool_sets;
mod tools;
mod waits;
mod window_geo;

#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Instant;

use tokio::sync::Mutex;

use crate::backend::Backend;
use crate::server::client::ClientLink;
use crate::server::content::ContentNote;
use crate::server::held::Held;
use crate::server::reads::Reads;
use crate::server::refs::Refs;
use crate::server::tools::screenshot::ShotMap;
use crate::{delivery, selfguard, takeover};

pub(crate) struct Server<B: Backend> {
    /// The backend; what writes to the desktop is noted (`delivery`).
    pub(crate) b: delivery::Sends<B>,
    pub(crate) refs: Mutex<Refs<B::Id>>,
    pub(crate) allow_file: PathBuf,
    /// Title of the active window as last reported, to mention changes.
    pub(crate) last_active: Mutex<Option<String>>,
    /// The window in front after the last input, for `window_change_note`.
    pub(crate) seen_active: Mutex<Option<String>>,
    /// The surfaces (menus, dialogs; `id_hash`) last listed without change
    /// events (`Server::surfaces_note` scans then), so one still open is
    /// not listed again.
    pub(crate) seen_surfaces: Mutex<Vec<u64>>,
    /// The change mark taken when the last input's reply listed what it
    /// opened, and the surfaces it listed (`id_hash`): what showed after
    /// it (a dialog that opened after that reply) is listed by the next
    /// input's reply (`Server::opened_before`).
    pub(crate) shown_pending: Mutex<Option<(u64, Vec<u64>)>>,
    /// Maps pixels of the last screenshot to screen coordinates.
    pub(crate) last_shot: Mutex<Option<ShotMap>>,
    /// The handle and caption of the window the last screenshot captured
    /// in the background: its pixels are only clicked once it is in front.
    pub(crate) shot_behind: Mutex<Option<(String, String)>>,
    /// The handle and caption of the window the last screenshot captured:
    /// a `region` of it is zoomed into that window, not another.
    pub(crate) shot_window: Mutex<Option<(String, String)>>,
    /// Held by tools that send keyboard or pointer input, so two concurrent
    /// calls never interleave their events.
    pub(crate) input: Mutex<()>,
    /// `app_key`s of apps whose accessibility text writes report success
    /// and change nothing (Firefox); set_text types there right away.
    pub(crate) inert_writes: Mutex<HashSet<String>>,
    /// The user's input and the stop shortcut, when the backend watches them.
    pub(crate) takeover: Option<std::sync::Arc<takeover::Takeover>>,
    /// When the current holder of `input` took it, then when its first
    /// gated input went ahead: user input after this interrupts the rest of
    /// its run (a batch's later steps, a drag).
    pub(crate) run_start: std::sync::Mutex<Option<Instant>>,
    /// A gated input of the current run went ahead (`Server::gate_wait`):
    /// until then, the user's input only pauses the run.
    pub(crate) run_acted: std::sync::atomic::AtomicBool,
    /// Set by an input that likely changes a web page in place (a press,
    /// a click, Enter), for `call_inner`'s content wait
    /// (`Server::content_wait`).
    pub(crate) content: std::sync::Mutex<Option<ContentNote<B::Id>>>,
    /// Change mark taken when the current input call started (with its
    /// window in front): an app that changed between it and the input was
    /// already changing (`Server::pre_content`). None after an activation,
    /// whose own events would count.
    pub(crate) content_base: std::sync::Mutex<Option<u64>>,
    /// Keys and buttons down now, in the order they were pressed: held by
    /// `hold` across calls, or by an input tool for the length of its
    /// action (a click's modifiers, a drag's button). A cancelled call
    /// leaves its own there, so `release_all` finds them. Never locked
    /// across an await.
    pub(crate) held: std::sync::Mutex<Vec<Held>>,
    /// The way back to the client, for requests the server sends it
    /// (elicitation); see `Server::request`.
    pub(crate) link: std::cell::RefCell<ClientLink>,
    /// Reads of apps' trees kept for the next calls (`Server::read_app`).
    /// Never locked across an await.
    pub(crate) reads: std::sync::Mutex<Reads<B::Id>>,
    /// Per app, the window `Server::page_of` last looked in and the web
    /// page document it found there (None: none), read again while that
    /// window is the one and the document shows (None: for up to
    /// NO_PAGE_RECHECK after that look). Never locked across an await.
    #[allow(clippy::type_complexity)]
    pub(crate) page_docs: std::sync::Mutex<HashMap<String, (B::Id, Option<B::Id>, Instant)>>,
    /// The client running this server (`selfguard`), read on first use.
    pub(crate) self_client: tokio::sync::OnceCell<selfguard::SelfClient>,
}

impl<B: Backend> Server<B> {
    pub(crate) fn new(b: B) -> Self {
        let allow_file = b.allow_file();
        let b_takeover = b.takeover();
        Server {
            b: delivery::Sends(b),
            refs: Mutex::new(Refs {
                map: HashMap::new(),
                index: HashMap::new(),
                next: 1,
            }),
            allow_file,
            last_active: Mutex::new(None),
            seen_active: Mutex::new(None),
            seen_surfaces: Mutex::new(Vec::new()),
            shown_pending: Mutex::new(None),
            last_shot: Mutex::new(None),
            shot_behind: Mutex::new(None),
            shot_window: Mutex::new(None),
            input: Mutex::new(()),
            inert_writes: Mutex::new(HashSet::new()),
            held: std::sync::Mutex::new(Vec::new()),
            takeover: b_takeover,
            run_start: std::sync::Mutex::new(None),
            run_acted: std::sync::atomic::AtomicBool::new(false),
            content: std::sync::Mutex::new(None),
            content_base: std::sync::Mutex::new(None),
            link: Default::default(),
            reads: std::sync::Mutex::new(Reads::new()),
            page_docs: std::sync::Mutex::new(HashMap::new()),
            self_client: tokio::sync::OnceCell::new(),
        }
    }
}
