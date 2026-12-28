//! Platform-neutral contract between the MCP tool layer and a desktop backend.
//!
//! The tool layer (`server`) owns ids, the allowlist, tree rendering and the
//! order of fallbacks. A backend only knows how to read and drive its
//! platform's accessibility tree and input devices.

use std::collections::HashMap;
use std::fmt::Debug;
use std::hash::Hash;
use std::path::PathBuf;

pub type R<T> = Result<T, String>;

/// Everything tree rendering and search read about one element.
#[derive(Clone, Debug, Default)]
pub struct Info<Id> {
    pub role: String,
    pub name: String,
    /// Subset of: focused, checked, selected, expanded, active, editable,
    /// disabled, in this order.
    pub states: Vec<&'static str>,
    pub showing: bool,
    pub actions: Vec<String>,
    /// The element's text, up to the limit asked for, with its line breaks
    /// ("\n"); None when the element has no text.
    pub text: Option<String>,
    pub children: Vec<Id>,
    /// The platform marks it selectable, checkable or expandable (a list
    /// entry without actions). Not printed; `tree(interactive=true)` lists it.
    pub operable: bool,
}

pub type Cache<Id> = HashMap<Id, Info<Id>>;

/// The element holding keyboard focus, as `focus_note` reports it.
#[derive(Clone, Debug)]
pub struct Focused<Id> {
    pub id: Id,
    /// Role, name, states and actions only: no children or text.
    pub info: Info<Id>,
    /// Name of the app the element belongs to, read from that app itself
    /// (not from the caller's earlier active-window check), so the caller
    /// can check it against the allowlist and tag the id with it.
    pub app: String,
}

/// What `Backend::prefetch_with` reads, and how far.
// The Windows backend reads everything and looks at the first fields only.
#[cfg_attr(windows, allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub struct Fetch {
    /// Skip the children of hidden nodes.
    pub only_showing: bool,
    pub text_limit: usize,
    /// Stop after roughly this many new nodes.
    pub limit: usize,
    /// Read action names. Searches match on role, name and text only and
    /// leave them out (on AT-SPI they cost a call or more per node); they
    /// call `fill_actions` for the nodes they return.
    pub actions: bool,
    /// Do not descend below nodes of these roles.
    pub stop_roles: &'static [&'static str],
    /// With `only_showing`, also fetch the visible elements scrolled out of
    /// view, and what they hold (still not showing); hidden ones are left
    /// out of the cache. Backends that cannot tell them apart ignore it.
    pub offscreen: bool,
}

/// The error `element_center` gives for an element without an on-screen
/// area (zero width or height): an input tool's query that names several
/// elements leaves such ones out.
pub const NO_AREA: &str = "element has no on-screen area";

/// Levels `Backend::window_title` walks up at most.
const WINDOW_WALK_MAX: usize = 64;

/// The walk up from an element to its window: the nearest frame, window
/// or dialog, but not a dialog inside a page (a web page's modal, role
/// dialog under "document web"), which is no window one can activate.
/// Feed it each level from the element up (`step`), then `end`.
pub struct WindowWalk<T> {
    dialog: Option<T>,
}

impl<T> Default for WindowWalk<T> {
    fn default() -> Self {
        WindowWalk { dialog: None }
    }
}

impl<T> WindowWalk<T> {
    /// The window, when the level `node` of role `role` settles it.
    pub fn step(&mut self, node: T, role: &str) -> Option<T> {
        if self.dialog.is_some() {
            if matches!(role, "document web" | "document frame") {
                // The dialog sat in a page: keep walking.
                self.dialog = None;
            } else if matches!(role, "frame" | "window") {
                return self.dialog.take();
            }
            return None;
        }
        match role {
            "frame" | "window" => Some(node),
            "dialog" => {
                self.dialog = Some(node);
                None
            }
            _ => None,
        }
    }

    /// At the top: the dialog met on the way, if any.
    pub fn end(self) -> Option<T> {
        self.dialog
    }
}

/// The error `element_center` gives for an element whose window is not in
/// front (a click there would land on the window covering it). The tool
/// layer names the window (`not_active`) when the backend does not.
/// How a screenshot of a window in the background that KWin refused to
/// capture where it is fails: taken again, it brings the window forward.
pub const SHOT_REFUSED_BEHIND: &str = "KWin refused to capture";

pub const NOT_ACTIVE: &str = "element's window is not active; call activate_window first";

/// NOT_ACTIVE naming the element's window `title` (quoted and cut as
/// `render::short_title` does): what to pass as `window`, or `act`, which
/// needs no window in front.
pub fn not_active(title: &str) -> String {
    if title.trim().is_empty() {
        return NOT_ACTIVE.into();
    }
    let t = crate::render::short_title(title);
    format!("element's window {t} is not active; pass window={t} or use act")
}

/// Window management the desktop does not offer (KDE and Hyprland do).
pub const NO_WINDOW_CONTROL: &str =
    "window geometry is only available on KDE Plasma, Hyprland and Windows";

/// Clipboard access the desktop does not offer.
pub const NO_CLIPBOARD: &str =
    "the clipboard tools are only available on Linux (Wayland) and Windows";

/// Starting apps the platform does not offer yet.
pub const NO_LAUNCH: &str = "launch is not supported on this platform yet";

/// What `clipboard_get` found on the clipboard.
#[derive(Clone, Debug, PartialEq)]
pub enum Clip {
    Empty,
    /// The text, cut to the limit asked for; `truncated` when it was.
    Text {
        text: String,
        truncated: bool,
    },
    /// Marked as a password by the app that copied it; not read.
    Secret,
    /// Not text: the types offered (an image, copied files...).
    Other(Vec<String>),
}

/// A top-level window and where it is, in logical screen px (Windows:
/// physical px, its visible frame).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowGeo {
    pub title: String,
    pub app: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub active: bool,
    pub minimized: bool,
    pub maximized: bool,
    pub output: String,
    pub pid: u32,
    /// The backend's handle of the window (Windows: its HWND), to tell
    /// windows of one process with the same title apart; 0 when unknown.
    pub id: u64,
    /// Pseudo-terminals the window's processes hold (terminal emulators).
    pub terminals: Vec<Terminal>,
    /// The virtual desktops (KDE: their numbers; Hyprland: the workspace
    /// name) the window is on, `["all"]` when on every one; empty when the
    /// desktop does not say.
    pub desktops: Vec<String>,
}

/// A virtual desktop (KDE) or workspace (Hyprland).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Desktop {
    /// KDE: position, from 1. Hyprland: the workspace id.
    pub number: i64,
    pub name: String,
    /// KDE: the current desktop. Hyprland: shown on a monitor.
    pub current: bool,
    /// Hyprland: the monitor showing or holding it; "" on KDE.
    pub output: String,
}

/// What `windows` reads in one go: screens, virtual desktops and the
/// matching windows.
pub struct Layout {
    pub screens: Vec<Screen>,
    pub desktops: Vec<Desktop>,
    pub windows: R<Vec<WindowGeo>>,
}

/// A terminal in a window: device, foreground command and its directory.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Terminal {
    pub tty: String,
    pub command: String,
    pub cwd: String,
}

/// A terminal tab that `show_tab` can bring to the front of its window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TermTab {
    /// Title of the tab its window shows now, to tell that window among
    /// the terminal's windows ("" when it has one).
    pub front: String,
    /// The tab is the one its window shows.
    pub shown: bool,
    /// The backend's handle of the tab.
    pub handle: String,
}

/// An app `launch` started: the command, its pid, and the window it opened
/// (None after the wait ran out, or when windows cannot be tracked).
#[derive(Clone, Debug, Default)]
pub struct Launched {
    pub command: String,
    pub pid: u32,
    pub window: Option<WindowGeo>,
    /// Why the window counts as the app's, or why none was waited for.
    pub note: String,
}

/// The window `activate_window` brought to the front: the app's name (""
/// when it has none) and the window's title.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Activated {
    pub app: String,
    pub title: String,
}

/// What `move_window` changes; None keeps the current value.
#[derive(Clone, Debug, Default)]
pub struct WindowChange {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: Option<f64>,
    pub height: Option<f64>,
    /// "maximize", "minimize" or "restore".
    pub state: Option<String>,
    /// Virtual desktop (KDE) or workspace (Hyprland) to move the window
    /// to: its number or name.
    pub desktop: Option<String>,
}

/// A display output: name, logical geometry and scale factor.
#[derive(Clone, Debug, PartialEq)]
pub struct Screen {
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub scale: f64,
}

/// One line of the `doctor` report.
pub struct Check {
    pub name: &'static str,
    pub ok: bool,
    pub detail: String,
}

/// A screenshot and the screen area it shows, in the coordinates `pointer`
/// takes: (x, y, width, height). None when unknown.
pub struct Shot {
    /// A private file that ends up holding the image sent back.
    pub path: String,
    /// The captured pixels, converted off the event loop; None when an
    /// external tool already wrote a PNG to `path`.
    pub pixels: Option<crate::shot::Convert>,
    pub area: Option<(f64, f64, f64, f64)>,
}

/// The window a screenshot captures, read once so that the allowlist check
/// and the capture are of the same window.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShotTarget {
    /// Its app as the allowlist names it (the accessibility name of its
    /// process, else its class); "" when not known.
    pub app: String,
    /// `app` is the window's class (its process has no accessibility
    /// name): an allowlist entry the class contains allows it, as for the
    /// window tools.
    pub by_class: bool,
    pub caption: String,
    /// The window's class (KWin resource class, Hyprland class, Win32
    /// class name), for the user to allowlist an unknown app by.
    pub class: String,
    /// Its frame, in the coordinates `pointer` takes.
    pub area: Option<(f64, f64, f64, f64)>,
    /// Origin of its client area in the same coordinates, where its
    /// elements' window coordinates start; None when not known.
    pub client: Option<(f64, f64)>,
    /// The backend's handle of the window (KWin's internal id, Hyprland's
    /// address, the HWND): the capture must be of this window.
    pub handle: String,
}

impl ShotTarget {
    /// How a refusal names the window: its caption and class.
    pub fn describe(&self) -> String {
        let mut out = format!("'{}'", self.caption);
        if !self.class.is_empty() {
            out.push_str(&format!(" (class '{}')", self.class));
        }
        out
    }
}

/// File dialogs the server can fill in (only KDE's so far).
/// How well a window matches a `window`/`query` argument, lower is better,
/// None when it does not: 0 its title is the query, 1 its app is (or ends
/// a reverse-DNS app id: `com.anthropic.Claude` for "claude"), 2 its app
/// contains it, 3 its title does. "Claude" then picks Claude Desktop, not
/// a terminal titled "~ : claude".
pub fn window_rank(query: &str, title: &str, apps: &[&str]) -> Option<u8> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Some(3);
    }
    let title = title.trim().to_lowercase();
    let apps: Vec<String> = apps.iter().map(|a| a.to_lowercase()).collect();
    if title == q {
        Some(0)
    } else if apps
        .iter()
        .any(|a| *a == q || a.ends_with(&format!(".{q}")))
    {
        Some(1)
    } else if apps.iter().any(|a| a.contains(&q)) {
        Some(2)
    } else if title.contains(&q) {
        Some(3)
    } else {
        None
    }
}

pub const NO_FILE_DIALOG: &str = "file dialogs are only supported on KDE Plasma and Windows";

/// The active window when it is a file Open/Save dialog.
#[derive(Clone, Debug)]
pub struct FileDialog<Id> {
    pub window: Id,
    /// App name owning the dialog: the app itself (an in-process dialog)
    /// or the desktop portal serving another app.
    pub app: String,
    /// Titles the dialog shows (compositor caption, accessible name).
    pub titles: Vec<String>,
    /// App the compositor says the dialog belongs to (its transient
    /// parent), None when it does not say.
    pub parent: Option<String>,
    /// The file name / location field.
    pub field: Id,
    /// The dialog's default button (Open/Save), when found.
    pub accept: Option<Id>,
}

/// The states `act`'s verified actions (check, expand, select, scroll_to)
/// read before and after acting, fresh, in one call where the platform
/// allows. `checkable`/`expandable` are false when the platform does not
/// say; the caller then goes by role and actions.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Toggles {
    pub checkable: bool,
    /// Checked, or pressed (a toggle button).
    pub checked: bool,
    pub expandable: bool,
    pub expanded: bool,
    pub selected: bool,
    /// Says it opens a popup (AT-SPI HAS_POPUP: a menu button).
    pub popup: bool,
    pub showing: bool,
    /// Not showing because it is scrolled out of view (visible), rather
    /// than hidden (a closed popup, a collapsed branch).
    pub offscreen: bool,
    pub disabled: bool,
}

impl Toggles {
    /// What `info` says (no checkable or expandable).
    pub fn from_info<Id>(info: &Info<Id>) -> Self {
        let has = |s: &str| info.states.contains(&s);
        Toggles {
            checkable: false,
            checked: has("checked"),
            expandable: false,
            expanded: has("expanded"),
            selected: has("selected"),
            popup: has("has popup"),
            showing: info.showing,
            // The platform does not say: assume scrolled out of view.
            offscreen: !info.showing,
            disabled: has("disabled"),
        }
    }
}

/// Picking a list entry through the platform's selection interface, which
/// the desktop does not offer.
pub const NO_SELECTION: &str = "selecting through the accessibility selection interface is not \
     supported on this platform";

/// Scrolling an element into view through accessibility, which the desktop
/// does not offer.
pub const NO_SCROLL_TO: &str = "scrolling an element into view through accessibility is not \
     supported on this platform";

pub struct WindowEntry {
    pub kind: String,
    pub title: String,
    pub active: bool,
}

/// The web page a browser window shows, as `Backend::page` reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    /// The document's name: the page title.
    pub title: String,
    /// Its address when the browser says (AT-SPI Document "DocURL"), else "".
    pub url: String,
    /// The document says it is still loading (BUSY).
    pub busy: bool,
}

impl Page {
    /// Whether `other` is another page (or the same one renamed): title or
    /// address differ. Loading alone is no change of page.
    pub fn differs(&self, other: &Page) -> bool {
        self.title != other.title || self.url != other.url
    }
}

pub struct AppEntry {
    pub name: String,
    pub windows: Vec<WindowEntry>,
}

#[allow(async_fn_in_trait)]
pub trait Backend {
    type Id: Clone + Eq + Hash + Debug;

    fn allow_file(&self) -> PathBuf;
    fn default_allow(&self) -> &'static str;
    fn apps_note(&self) -> &'static str;
    /// An allowlist confirm rule naming an app of this platform, for
    /// doctor's hint.
    fn confirm_example(&self) -> &'static str {
        "key:konsole"
    }
    /// (app, alias) pairs: `app` is allowed with the alias's tier when the
    /// allowlist names the alias but not the app. Windows: the Store apps
    /// ApplicationFrameHost hosts (open now or installed), so an allowlist
    /// written for their frames keeps working.
    fn app_aliases(&self) -> Vec<(String, &'static str)> {
        Vec::new()
    }
    /// Roles skipped (children lifted) when unnamed and actionless.
    fn boring_roles(&self) -> &'static [&'static str];

    /// Make sure the accessibility layer is on. Called before reads.
    async fn enable(&self);
    /// Create slow resources (virtual input devices) ahead of first use.
    fn warm_up(&self) {}
    /// The server exits: undo what calls still running would have undone
    /// (Windows: put back the clipboard a paste holds).
    fn shutdown(&self) {}

    async fn list_apps(&self) -> Vec<AppEntry>;
    /// Top-level windows of every process with this (lower-case) app name;
    /// None when no such app is running.
    async fn app_windows(&self, app: &str) -> Option<Vec<Self::Id>>;
    /// A mark for `wait_change`, taken before a check so that changes made
    /// during the check still end the wait after it.
    fn change_mark(&self) -> u64 {
        0
    }
    /// Wait until the app whose windows are `near` (none: not running) may
    /// have changed after `mark`, or `timeout` passed; false when it surely
    /// did not. Backends that get change events return once the app sent
    /// some and they settled; the default just waits one poll interval.
    async fn wait_change(
        &self,
        _near: &[Self::Id],
        _mark: u64,
        timeout: std::time::Duration,
    ) -> bool {
        tokio::time::sleep(timeout.min(std::time::Duration::from_millis(50))).await;
        true
    }
    /// Whether `wait_change` hears of changes (else it only paces polls).
    fn changes_live(&self) -> bool {
        false
    }
    /// Whether the effect line reads the app's content before and after
    /// an input to see a change (a display whose name changed while focus
    /// and title stayed): for backends that hear of no changes. It costs a
    /// subtree read before the input and one or more after.
    fn compares_content(&self) -> bool {
        !self.changes_live()
    }
    /// Whether the app whose windows (or elements) are `near` reported a
    /// change after `mark`, or windows or apps came or went; None when the
    /// backend gets no change events. Cheap: no round trip.
    fn changed_since(&self, _near: &[Self::Id], _mark: u64) -> Option<bool> {
        None
    }
    /// Elements that were shown or created after `mark` (`change_mark`),
    /// oldest first, without repeats: a menu, popup, dialog or window that
    /// opened, and often what it holds. Cheap: no round trip. None when
    /// the backend hears of no such events (callers look at the active
    /// app's windows instead).
    fn shown_since(&self, _mark: u64) -> Option<Vec<Self::Id>> {
        None
    }
    /// Wait until `shown_since(mark)` names something of the app whose
    /// elements are `near` (none: of any app) and the burst of events
    /// settled, or `timeout` passed; false when nothing was shown. The
    /// default (no such events, nothing listed) returns false at once.
    async fn wait_shown(
        &self,
        _near: &[Self::Id],
        _mark: u64,
        _timeout: std::time::Duration,
    ) -> bool {
        false
    }
    /// Whether roles name menus, popups and dialogs the way
    /// `render::surface_kind` knows them (AT-SPI's), so what an input
    /// opened can be listed. UIA's do not (a dialog is a "window").
    fn names_surfaces(&self) -> bool {
        false
    }
    /// Whether what an input opened can be listed at least for menus:
    /// `names_surfaces`, or menus are found by `open_menus`.
    fn names_menus(&self) -> bool {
        self.names_surfaces()
    }
    /// The menus showing inside `windows` that are no windows of their own
    /// and not below the entry that opened them (UIA's XAML flyouts, in a
    /// popup inside the app's window), for a backend without show events
    /// (`shown_since` None); None when it does not look for them.
    async fn open_menus(&self, _windows: &[Self::Id]) -> Option<Vec<Self::Id>> {
        None
    }
    /// The dialogs the window `w` shows (a save prompt), for a backend whose
    /// roles do not name them (`names_surfaces` false): each is listed as
    /// a dialog, whatever its role.
    async fn dialogs_of(&self, _w: &WindowGeo) -> Vec<Self::Id> {
        Vec::new()
    }
    /// Whether `window`, a dialog, is a file dialog `file_dialog` fills.
    async fn fills_file_dialog(&self, _window: &Self::Id) -> bool {
        false
    }
    /// Name of the app `id` belongs to, as `list_apps` names it; None when
    /// it could not be read (empty, or the call failed). Callers take the
    /// active app only when `app_key` is None as well.
    async fn app_name(&self, _id: &Self::Id) -> Option<String> {
        None
    }
    /// The element holding `id`; None at the top or when unknown.
    async fn parent(&self, _id: &Self::Id) -> Option<Self::Id> {
        None
    }
    /// Title of the window `id` is in (`WindowWalk`), for a NOT_ACTIVE
    /// refusal; None when it is not found.
    async fn window_title(&self, id: &Self::Id) -> Option<String> {
        self.window_of(id).await.map(|(_, title)| title)
    }
    /// The window `id` is in (`WindowWalk`) and its title; None when it
    /// is not found.
    async fn window_of(&self, id: &Self::Id) -> Option<(Self::Id, String)> {
        let mut walk = WindowWalk::default();
        let mut cur = id.clone();
        for _ in 0..WINDOW_WALK_MAX {
            let (role, name) = self.identity(&cur).await;
            if let Some(w) = walk.step((cur.clone(), name), &role) {
                return Some(w);
            }
            match self.parent(&cur).await {
                Some(p) => cur = p,
                None => break,
            }
        }
        walk.end()
    }
    /// A mark for `unchanged_since`, taken before a read that may be kept
    /// and reused; None when the backend cannot tell that an app's tree
    /// stayed the same (no events for all that a read sees), so reads are
    /// never reused.
    fn read_mark(&self) -> Option<u64> {
        None
    }
    /// Whether the app whose windows are `near` sent no change event
    /// since `mark` (`read_mark`), and no app or window came or went.
    /// Cheap: no round trip.
    fn unchanged_since(&self, _near: &[Self::Id], _mark: u64) -> bool {
        false
    }
    /// Whether the app whose windows are `near` sent change events since
    /// this server listens: a kept read of it is reused longer, as any
    /// change it makes drops the read anyway (`unchanged_since`).
    fn heard_changes(&self, _near: &[Self::Id]) -> bool {
        false
    }
    /// Whether a read of the windows `near` may be kept at all: their app
    /// is known to send change events (`unchanged_since` means something),
    /// and no document there is still loading.
    async fn may_keep(&self, _near: &[Self::Id]) -> bool {
        false
    }
    /// Whether an element taken from a kept read still exists and is
    /// visible, as cheaply as the platform allows (one round trip).
    async fn still_there(&self, id: &Self::Id) -> bool {
        let info = self.info(id, 0).await;
        !info.role.is_empty() && info.showing
    }
    /// App name owning the foreground window, "" when unknown.
    async fn active_app(&self) -> String;
    /// The processes of the client running this server (its ancestors and
    /// their terminals), read once at start for the self-client guard;
    /// empty where the platform cannot tell.
    async fn self_client(&self) -> crate::selfguard::SelfClient {
        crate::selfguard::SelfClient::default()
    }
    /// Process id of the app owning the foreground window, after an
    /// `active_app` call; None when unknown.
    async fn active_pid(&self) -> Option<u32> {
        None
    }
    /// What the window of process `pid` titled `title` (None: the active
    /// window) shows of its terminals: those its processes hold and the tab
    /// in front, as far as the platform tells.
    /// `me` is the client (`self_client`), whose daemon's interactive
    /// clients the view lists.
    async fn term_view(
        &self,
        _pid: u32,
        _title: Option<&str>,
        _me: &crate::selfguard::SelfClient,
    ) -> crate::selfguard::TermView {
        crate::selfguard::TermView::default()
    }
    /// The tab of terminal process `pid` on pty `tty` ("pts/3"), when the
    /// terminal can switch tabs (Konsole); None otherwise.
    async fn term_tab(&self, _pid: u32, _tty: &str) -> Option<TermTab> {
        None
    }
    /// Bring `tab` (`term_tab`) to the front of its window.
    async fn show_tab(&self, _tab: &TermTab) -> R<()> {
        Err("this terminal cannot switch tabs".into())
    }
    /// The terminal tabs running an interactive client of the daemon the
    /// server runs under (`SelfClient::daemon`), for doctor.
    async fn client_tabs(
        &self,
        _me: &crate::selfguard::SelfClient,
    ) -> Vec<crate::selfguard::ClientTab> {
        Vec::new()
    }
    /// Process id of the app the element belongs to; None when unknown.
    async fn element_pid(&self, _id: &Self::Id) -> Option<u32> {
        None
    }

    async fn info(&self, id: &Self::Id, text_limit: usize) -> Info<Self::Id>;
    /// Role and name only, as cheaply as the platform allows (one round
    /// trip); role "" when the element is gone. Checks an id before use.
    async fn identity(&self, id: &Self::Id) -> (String, String) {
        let info = self.info(id, 0).await;
        (info.role, info.name)
    }
    /// `identity`, with the name None when it could not be read (the app
    /// did not answer in time), as opposed to an empty one: an id is not
    /// called stale for a read that failed.
    async fn identity_checked(&self, id: &Self::Id) -> (String, Option<String>) {
        let (role, name) = self.identity(id).await;
        (role, Some(name))
    }
    /// Fetch `roots` and their descendants into `cache`, as fast as the
    /// platform allows. Children of hidden nodes may be skipped when
    /// `only_showing`; stop after roughly `limit` new nodes.
    async fn prefetch(
        &self,
        cache: &mut Cache<Self::Id>,
        roots: Vec<Self::Id>,
        only_showing: bool,
        text_limit: usize,
        limit: usize,
    );

    /// `prefetch` with the reads of `Fetch`. Backends that cannot skip
    /// anything read everything; `actions` and `stop_roles` only save work.
    async fn prefetch_with(&self, cache: &mut Cache<Self::Id>, roots: Vec<Self::Id>, f: &Fetch) {
        self.prefetch(cache, roots, f.only_showing, f.text_limit, f.limit)
            .await
    }
    /// Read the action names of `ids` into `cache`, for nodes fetched with
    /// `Fetch::actions` false. A backend whose `prefetch_with` always reads
    /// actions keeps this default, which does nothing.
    async fn fill_actions(&self, _cache: &mut Cache<Self::Id>, _ids: &[Self::Id]) {}

    /// The document a top-level window shows, when the platform says so in
    /// one call (Firefox: the window's EMBEDS relation names the current
    /// tab's page). None to search the window for it instead.
    async fn embedded_document(&self, _window: &Self::Id) -> Option<Self::Id> {
        None
    }

    /// The web page `doc` (a document element) is: title, address and
    /// whether it loads. None when it is no document or no longer shows
    /// (gone, a tab in the background), and on platforms that do not say.
    async fn page(&self, _doc: &Self::Id) -> Option<Page> {
        None
    }

    /// Whether a document in `windows` says it is still loading (a
    /// browser page waiting for the network sends no change events).
    async fn loading(&self, _windows: &[Self::Id]) -> bool {
        false
    }

    /// `id` as a root that the next `prefetch` reads afresh, for a read of
    /// an element that changed since it was found (a combo box that opened
    /// its list). Backends whose reads are always live return it as is.
    fn live(&self, id: &Self::Id) -> Self::Id {
        id.clone()
    }

    /// Whether `menu` may open the submenu entry `id` through its action
    /// to read entries the app lists only while it is open.
    async fn may_open_menu(&self, _id: &Self::Id) -> bool {
        true
    }

    async fn actions(&self, id: &Self::Id) -> Vec<String>;
    /// The toolkit's id of an element (Qt: object names joined by dots,
    /// e.g. `…QMenuBar.file.file.file_save_as`); empty when it has none.
    async fn object_id(&self, _id: &Self::Id) -> String {
        String::new()
    }
    /// What else names a field besides its name: the names of the labels
    /// it is labelled by, its placeholder text and its description; empty
    /// when it has none (or the backend reads none).
    async fn labels(&self, _id: &Self::Id) -> Vec<String> {
        Vec::new()
    }
    /// The element label `id` is the label for (AT-SPI relation
    /// LABEL_FOR); None without one, or where the backend cannot tell.
    async fn label_target(&self, _id: &Self::Id) -> Option<Self::Id> {
        None
    }
    async fn do_action(&self, id: &Self::Id, index: usize) -> R<bool>;
    /// The element's states as `act`'s verified actions read them, fresh.
    async fn toggles(&self, id: &Self::Id) -> Toggles {
        Toggles::from_info(&self.info(id, 0).await)
    }
    /// Select the list entry `item` through its container's selection
    /// interface (AT-SPI Selection.SelectChild): no pointer, no focus.
    /// Err when the platform or the container offers none.
    async fn select_item(&self, _item: &Self::Id) -> R<bool> {
        Err(crate::delivery::nothing_sent(NO_SELECTION))
    }
    /// Ask the app to scroll the element into view (AT-SPI
    /// Component.ScrollTo, else on its parent): no pointer. Ok(false) when
    /// the app declined.
    async fn scroll_into_view(&self, _id: &Self::Id) -> R<bool> {
        Err(crate::delivery::nothing_sent(NO_SCROLL_TO))
    }
    /// The nearest scrollable ancestor that is on screen (a scroll pane, a
    /// list, a web page), for a wheel over it; None when unknown.
    async fn scroll_container(&self, _id: &Self::Id) -> Option<Self::Id> {
        None
    }
    /// Where to turn the wheel over the container `pane`: the centre of
    /// the part of it inside its window (a long list or web page reaches
    /// past it). Err as `element_center`, or when none of it is inside.
    async fn wheel_point(&self, pane: &Self::Id) -> R<(i32, i32)> {
        self.element_center(pane).await
    }
    /// The toolkit of the element's app, lower case ("qt", "gtk", "gecko",
    /// "chromium"); empty when unknown.
    async fn toolkit_of(&self, _id: &Self::Id) -> String {
        String::new()
    }
    /// Whether the element is editable and whether it holds more than one
    /// line (a text area, a rich text editor), in one read; None when
    /// unknown.
    async fn edit_states(&self, _id: &Self::Id) -> Option<(bool, bool)> {
        None
    }
    /// Complete text content (falls back to the name).
    async fn full_text(&self, id: &Self::Id, limit: usize) -> R<String>;
    /// Replace the contents; Err when the element is not editable.
    async fn set_text(&self, id: &Self::Id, text: &str) -> R<bool>;
    /// Names the application `id` belongs to for as long as it runs (Linux:
    /// its AT-SPI bus name), so what was learnt about it (set_text writes
    /// that do nothing) is reused; None when the backend has no such key.
    fn app_key(&self, _id: &Self::Id) -> Option<String> {
        None
    }
    async fn is_focused(&self, id: &Self::Id) -> bool;
    /// The element holding keyboard focus now, when the backend tracks it.
    /// Only an element whose app has the active window; None otherwise.
    async fn focused(&self) -> Option<Focused<Self::Id>> {
        None
    }
    /// The deepest element at screen point (`x`, `y`) in the active
    /// window, as `focused` gives one (role, name and states; its app).
    /// None when unsure: the point is outside that window, a popup of its
    /// app may cover it, or the element's box does not hold the point.
    async fn element_at(&self, _x: i64, _y: i64) -> Option<Focused<Self::Id>> {
        None
    }
    /// Focus without synthesising pointer input. Ok(Some(method)) when it
    /// worked, Ok(None) so the caller can fall back to a click.
    async fn try_focus(&self, id: &Self::Id) -> R<Option<String>>;
    /// Centre of the element in the coordinate space `pointer` accepts.
    async fn element_center(&self, id: &Self::Id) -> R<(i32, i32)>;
    /// `element_center` of an element whose window (its nearest frame,
    /// window or dialog ancestor, or itself) is known to be `frame`, so it
    /// need not be looked up.
    async fn element_center_in(&self, id: &Self::Id, _frame: &Self::Id) -> R<(i32, i32)> {
        self.element_center(id).await
    }
    /// `element_center` of several elements at once (a drag's two ends), so
    /// what they share (the active window's origin) is looked up once.
    async fn element_centers(&self, ids: &[Self::Id]) -> Vec<R<(i32, i32)>> {
        futures_util::future::join_all(ids.iter().map(|id| self.element_center(id))).await
    }
    /// `element_center_in` of several (element, frame) pairs at once.
    async fn element_centers_in(&self, items: &[(Self::Id, Self::Id)]) -> Vec<R<(i32, i32)>> {
        futures_util::future::join_all(items.iter().map(|(id, f)| self.element_center_in(id, f)))
            .await
    }
    /// Whether each element has an on-screen area (width and height above
    /// zero), in front or not: Some(false) for none, None when unknown.
    /// The default asks `element_center`, which suits a backend whose
    /// centre does not depend on the active window; one that checks it
    /// first reads the size alone.
    async fn has_area(&self, ids: &[Self::Id]) -> Vec<Option<bool>> {
        self.element_centers(ids)
            .await
            .into_iter()
            .map(|c| match c {
                Ok(_) => Some(true),
                Err(e) if e == NO_AREA => Some(false),
                Err(_) => None,
            })
            .collect()
    }

    /// Boxes (x, y, width, height, in the coordinates `pointer` takes) of
    /// elements of the window `target` names, in front or not, to mark
    /// them on its capture; None for one without an area or when unknown.
    async fn element_boxes(
        &self,
        _target: &ShotTarget,
        ids: &[Self::Id],
    ) -> Vec<Option<(f64, f64, f64, f64)>> {
        vec![None; ids.len()]
    }

    /// Check a chord such as "ctrl+s" without pressing it.
    fn check_combo(&self, combo: &str) -> R<()>;
    async fn press_combo(&self, combo: &str) -> R<()>;
    /// Type `text`; Ok holds a note for the reply ("" when none), e.g. that
    /// the clipboard could not be put back after a paste.
    async fn type_text(&self, text: &str) -> R<String>;
    async fn pointer(&self, x: i64, y: i64, button: &str, clicks: i64, scroll: i64) -> R<()>;
    /// Move the cursor to screen coordinates without clicking.
    async fn move_pointer(&self, x: i64, y: i64) -> R<()>;
    /// Press (`down`) or release a mouse button where the cursor is.
    async fn button(&self, button: &str, down: bool) -> R<()>;
    /// Press (`down`) or release one key ("ctrl", "shift", "a", ...) and
    /// leave it so: modifiers around a click, keys held across calls.
    async fn key(&self, key: &str, down: bool) -> R<()>;
    /// Where the cursor is, in the coordinates `pointer` takes.
    async fn cursor_position(&self) -> R<(i64, i64)> {
        Err("the cursor position is not available on this desktop".into())
    }
    /// Raise the first window of an allowed app whose title or app name
    /// contains `query`, and wait until it is in front. Some names the
    /// window in front when that wait already found it; None leaves it to
    /// the caller to look.
    async fn activate_window(&self, query: &str, allowed: &[String]) -> R<Option<Activated>>;
    /// The accessibility app name of the process behind `w` (the name the
    /// allowlist uses), when it differs from the compositor's app id.
    async fn window_app(&self, w: &WindowGeo) -> String {
        w.app.clone()
    }
    /// Windows of allowed apps whose title or app contains `query` (all when
    /// empty).
    async fn windows(&self, _query: &str, _allowed: &[String]) -> R<Vec<WindowGeo>> {
        Err(crate::delivery::nothing_sent(NO_WINDOW_CONTROL))
    }
    /// `windows` without what costs extra (terminals), for polling.
    async fn windows_quick(&self, query: &str, allowed: &[String]) -> R<Vec<WindowGeo>> {
        self.windows(query, allowed).await
    }
    /// `screens`, the virtual desktops and `windows` together, for backends
    /// that read them at once. Desktops are empty where there are none.
    async fn layout(&self, query: &str, allowed: &[String]) -> Layout {
        let (screens, windows) = tokio::join!(self.screens(), self.windows(query, allowed));
        Layout {
            screens,
            desktops: Vec::new(),
            windows,
        }
    }
    /// Which of the windows `windows` lists for a query `set_window`
    /// changes: the first, unless the backend picks another.
    fn window_to_change(&self, list: &[WindowGeo]) -> Option<usize> {
        (!list.is_empty()).then_some(0)
    }
    /// Move, resize, maximize, minimize or restore the window
    /// `window_to_change` picks among those matching `query`.
    async fn set_window(
        &self,
        _query: &str,
        _allowed: &[String],
        _change: &WindowChange,
    ) -> R<WindowGeo> {
        Err(crate::delivery::nothing_sent(NO_WINDOW_CONTROL))
    }
    /// Ask the only window of an allowed app whose title or app contains
    /// `query` to close, as its close button does: the app may still ask to
    /// save changes. Returns that window as it was; Err when no window or
    /// more than one matches.
    async fn close_window(&self, _query: &str, _allowed: &[String]) -> R<WindowGeo> {
        Err(crate::delivery::nothing_sent(NO_WINDOW_CONTROL))
    }
    /// Read the clipboard as text, at most `limit` characters.
    async fn clipboard_get(&self, _limit: usize) -> R<Clip> {
        Err(crate::delivery::nothing_sent(NO_CLIPBOARD))
    }
    async fn clipboard_set(&self, _text: &str) -> R<()> {
        Err(crate::delivery::nothing_sent(NO_CLIPBOARD))
    }
    /// Start `app` (an allowed name) with `args`, without a shell, and wait
    /// up to `wait` for its window; `allowed` limits which windows are seen.
    async fn launch(
        &self,
        _app: &str,
        _args: &[String],
        _allowed: &[String],
        _wait: std::time::Duration,
    ) -> R<Launched> {
        Err(crate::delivery::nothing_sent(NO_LAUNCH))
    }
    async fn screens(&self) -> Vec<Screen> {
        Vec::new()
    }
    /// Who owns the seat: the user's input and the stop shortcut, watched
    /// by the backend (see takeover.rs). None where nothing watches.
    fn takeover(&self) -> Option<std::sync::Arc<crate::takeover::Takeover>> {
        None
    }
    /// Show what the agent is doing on screen, when the desktop has an
    /// indicator.
    async fn indicate(&self, _label: &str) {}
    /// The active window as a file dialog; Err when it is none.
    async fn active_file_dialog(&self) -> R<FileDialog<Self::Id>> {
        Err(crate::delivery::nothing_sent(NO_FILE_DIALOG))
    }
    /// Title of the window a file dialog `window` shows in front of itself
    /// (Windows' overwrite confirmation, an error box); None when it shows
    /// none or the platform does not say.
    async fn file_dialog_prompt(&self, _window: &Self::Id) -> Option<String> {
        None
    }
    /// Platform checks for `doctor`.
    async fn doctor(&self) -> Vec<Check> {
        Vec::new()
    }
    /// The desktop session, as doctor's summary names it ("kde-plasma",
    /// "hyprland", "windows").
    fn session(&self) -> &'static str {
        ""
    }
    /// The active window a screenshot would capture, with its app as the
    /// allowlist names it; Err with the cause when there is none or it
    /// cannot be read.
    async fn shot_target(&self) -> R<ShotTarget>;
    /// The window `activate_window(query)` would bring forward, as a
    /// screenshot target `screenshot` captures where it is, without
    /// activating it, and whether it is the active one. None where the
    /// backend cannot (only KDE captures by handle), or that window can
    /// not be captured so (minimized, on another virtual desktop, no
    /// handle): the caller activates it first.
    async fn background_target(
        &self,
        _query: &str,
        _allowed: &[String],
    ) -> R<Option<(ShotTarget, bool)>> {
        Ok(None)
    }
    /// Capture `target` (from `shot_target`) and nothing else: a capture
    /// that could show another window fails instead. `path` is a new
    /// private file. Err names the real cause (a tool missing or failing,
    /// the compositor's error, the temporary file).
    async fn screenshot(&self, target: &ShotTarget) -> R<Shot>;
}

/// Why `close_window` closed nothing: no window or several match `query`.
pub fn not_one_window(query: &str, matches: &[WindowGeo]) -> String {
    // Nothing was closed: the caller's write sent nothing.
    if matches.is_empty() {
        return crate::delivery::nothing_sent(format!(
            "no window of an allowed app matches '{query}'"
        ));
    }
    let list: Vec<String> = matches
        .iter()
        .map(|w| format!("{:?} [{}]", w.title, w.app))
        .collect();
    crate::delivery::nothing_sent(format!(
        "{} windows match '{query}': {}; pass more of the title so only one does",
        matches.len(),
        list.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    /// What `WindowWalk` picks over these levels, element first.
    fn window_of(levels: &[(&'static str, &'static str)]) -> Option<&'static str> {
        let mut walk = super::WindowWalk::default();
        for (name, role) in levels {
            if let Some(w) = walk.step(*name, role) {
                return Some(w);
            }
        }
        walk.end()
    }

    #[test]
    fn a_page_modal_is_no_window_but_a_dialog_window_is() {
        let firefox = ("İzinler — Mozilla Firefox", "frame");
        // A button in a web page's modal: the browser's frame.
        let modal = [
            ("Personel", "combo box"),
            ("İzin talebi", "dialog"),
            ("İzinler", "section"),
            ("İzinler", "document web"),
            ("", "internal frame"),
            firefox,
            ("Firefox", "application"),
        ];
        assert_eq!(window_of(&modal), Some(firefox.0));
        // A dialog window, and a plain element of the frame.
        let save = [("Kaydet", "push button"), ("Farklı Kaydet", "dialog")];
        assert_eq!(window_of(&save), Some("Farklı Kaydet"));
        let save = [("OK", "push button"), ("Ayarlar", "dialog"), firefox];
        assert_eq!(window_of(&save), Some("Ayarlar"));
        assert_eq!(
            window_of(&[("OK", "push button"), firefox]),
            Some(firefox.0)
        );
        assert_eq!(window_of(&[("OK", "push button")]), None);
    }

    #[test]
    fn windows_rank_title_then_app_then_parts() {
        let rank = |q, t, a| super::window_rank(q, t, &[a]);
        // The terminal titled "~ : claude" loses to Claude Desktop.
        assert_eq!(rank("Claude", "Claude", "com.anthropic.Claude"), Some(0));
        assert_eq!(rank("claude", "Chat — x", "com.anthropic.Claude"), Some(1));
        assert_eq!(
            rank("claude", "~ : claude — Konsole", "org.kde.konsole"),
            Some(3)
        );
        assert_eq!(rank("kate", "notes — Kate", "org.kde.kate"), Some(1));
        assert_eq!(rank("dolp", "x", "org.kde.dolphin"), Some(2));
        assert_eq!(rank("zzz", "x", "y"), None);
    }
}
