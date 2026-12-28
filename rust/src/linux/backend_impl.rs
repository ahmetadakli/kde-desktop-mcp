//! `Backend` for Linux: one method per question or input the tool layer has, in
//! the order of the trait; the longer work is in the files next to it.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use crate::backend::{
    Activated, AppEntry, Backend, Cache, Check, Clip, Fetch, FileDialog, Focused, Info, Launched,
    Layout, NO_AREA, R, Screen, Shot, ShotTarget, Toggles, WindowChange, WindowEntry, WindowGeo,
};
use crate::linux::apps::ACTIVE_PID_AGE;
use crate::linux::atspi::Obj;
use crate::linux::file_dialog::NOT_A_FILE_DIALOG;
use crate::linux::focus::{FOCUS_POLL, FOCUS_POLL_GECKO, FocusMethod};
use crate::linux::geometry::{
    ITEM_VIEW_ROLES, SCROLL_CONTAINER_LEVELS, SCROLL_ROLES, clip_offset, pick_scroll_container,
    screen_center, scrolled_away, zero_size,
};
use crate::linux::hit_test::HIT_LIMIT;
use crate::linux::paste::set_clipboard;
use crate::linux::process::{poll, which};
use crate::linux::shot::{hypr_area, kde_target, still_target, temp_png, tool_wrote};
use crate::linux::window_list::{same_caption, with_terminals};
use crate::linux::{
    Compositor, LinuxBackend, atspi, clipboard, hyprland, image, input, konsole, kwin, launch,
    takeover, terminals,
};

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

pub(super) const ACTIVATE_WAIT: Duration = Duration::from_millis(500);

/// Toolkits (AT-SPI ToolkitName, lower case) whose apps send every
/// registered change event: reads of them may be kept before any was
/// heard. Others (GTK 4, Java...) only once they sent one.
const EVENT_TOOLKITS: [&str; 3] = ["qt", "gecko", "chromium"];

/// Levels `scroll_into_view` tries ScrollTo on: the element and its
/// nearest ancestors.
const SCROLL_TO_LEVELS: usize = 3;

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

/// Whether process `pid` is an interactive client of the daemon the server
/// runs under (`SelfClient::is_client`).
fn is_client(me: &crate::selfguard::SelfClient, pid: u32) -> bool {
    terminals::exe_and_argv(pid).is_some_and(|(exe, argv)| me.is_client(&exe, &argv))
}
