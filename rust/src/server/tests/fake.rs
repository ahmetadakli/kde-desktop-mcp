//! The fake backend: an app with one window whose elements the tests set up.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::backend::{
    AppEntry, Backend, Cache, Clip, Fetch, Focused, Info, R, Shot, WindowEntry, WindowGeo,
};
use crate::{backend, delivery, render, selfguard, semantic, shot, takeover};

/// An app "fake" whose one window is the focused element `focus` (a
/// push button "OK" unless a test changes it between calls), so finds
/// for it hit and `wait_for` anything else keeps polling until its
/// timeout; key presses and actions are logged.
/// A window's x, y, width and height.
pub(crate) type Frame = (f64, f64, f64, f64);

/// A screen point, the element `element_at` finds there and its app.
type FakePoint = ((i64, i64), u32, &'static str);

pub(crate) struct FakeBackend {
    pub(crate) allow_file: PathBuf,
    pub(crate) keys: Rc<RefCell<Vec<String>>>,
    pub(crate) focus: Rc<RefCell<Info<u32>>>,
    /// App the focused element belongs to.
    pub(crate) focus_app: Rc<RefCell<String>>,
    pub(crate) clipboard: RefCell<String>,
    /// A text field like Firefox's when Some: accessibility writes do
    /// nothing, typing replaces it, and it always has focus.
    pub(crate) field: Rc<RefCell<Option<String>>>,
    /// The active window (app, title); activate_window picks one of
    /// FAKE_WINDOWS and logs "activate <title>" in `keys`.
    pub(crate) active: Rc<RefCell<(String, String)>>,
    /// Fed by the tests: user input and the stop shortcut.
    pub(crate) takeover: std::sync::Arc<takeover::Takeover>,
    /// Elements other than `focus`, by id. An action on an empty
    /// "menu" fills it with entry 99 "Opened", as Firefox shows a
    /// submenu's entries only once it is open.
    pub(crate) nodes: Rc<RefCell<HashMap<u32, Info<u32>>>>,
    /// What kept reads see: see `FakeReads`.
    pub(crate) reads: Rc<FakeReads>,
    /// Scrolls left until "report.pdf" (REVEALED) shows under the
    /// focus element, when Some.
    pub(crate) reveal: Rc<std::cell::Cell<Option<u32>>>,
    /// "down" moves the focus this many ms after the key is released
    /// (as focus events arrive late), when not 0.
    pub(crate) lag: Rc<std::cell::Cell<u64>>,
    /// Windows of the app after `focus`, by id in `nodes`.
    pub(crate) more_windows: Rc<RefCell<Vec<u32>>>,
    /// Elements without an on-screen area.
    pub(crate) no_area: Rc<RefCell<Vec<u32>>>,
    /// Elements' windows are not in front: as on KDE and Hyprland,
    /// `element_center` then fails for every element with an area.
    pub(crate) background: Rc<std::cell::Cell<bool>>,
    /// What inputs show: see `FakeShown`.
    pub(crate) shown: Rc<FakeShown>,
    /// What `act`'s verified actions meet: see `FakeSemantic`.
    pub(crate) sem: Rc<FakeSemantic>,
    /// The client running the server (`selfguard`), and what each
    /// pid's window shows of its terminals. Window pids: `fake_pid`.
    pub(crate) client: Rc<RefCell<selfguard::SelfClient>>,
    /// Frames (x, y, width, height) of FAKE_WINDOWS by pid; none: 0x0.
    pub(crate) frames: Rc<RefCell<HashMap<u32, Frame>>>,
    pub(crate) views: Rc<RefCell<HashMap<u32, selfguard::TermView>>>,
    /// The Konsole window's terminals, as `windows` lists them. Its
    /// tabs switch (`show_tab`) when its view lists `tabs`.
    pub(crate) terms: Rc<RefCell<Vec<backend::Terminal>>>,
    /// `TermTab::front` of its tabs: "" as with one Konsole window.
    pub(crate) tab_front: Rc<RefCell<String>>,
}

impl FakeBackend {
    /// The changes an input makes (`FakeReads::next`), each later.
    fn content_input(&self) {
        for (ms, name) in self.reads.next.take() {
            let (reads, shown) = (self.reads.clone(), self.shown.clone());
            let (focus, nodes) = (self.focus.clone(), self.nodes.clone());
            tokio::task::spawn_local(async move {
                tokio::time::sleep(Duration::from_millis(ms)).await;
                if let Some((id, n)) = name {
                    fake_edit(&focus, &nodes, id, |i| i.name = n);
                }
                shown.seq.set(shown.seq.get() + 1);
                reads.changes.set(reads.changes.get() + 1);
            });
        }
    }
}

impl Backend for FakeBackend {
    type Id = u32;
    fn allow_file(&self) -> PathBuf {
        self.allow_file.clone()
    }
    fn default_allow(&self) -> &'static str {
        "fake\n"
    }
    fn apps_note(&self) -> &'static str {
        ""
    }
    fn confirm_example(&self) -> &'static str {
        "key:fake"
    }
    /// As a Store app hosted by the allowed "fake".
    fn app_aliases(&self) -> Vec<(String, &'static str)> {
        vec![("hosted".into(), "fake")]
    }
    fn boring_roles(&self) -> &'static [&'static str] {
        &[]
    }
    async fn enable(&self) {}
    fn takeover(&self) -> Option<std::sync::Arc<takeover::Takeover>> {
        Some(self.takeover.clone())
    }
    async fn indicate(&self, label: &str) {
        if label.starts_with("paused") || label.starts_with("stopped") {
            self.keys.borrow_mut().push(format!("indicate {label}"));
        }
    }
    async fn list_apps(&self) -> Vec<AppEntry> {
        // Only `fake`'s windows: the others belong to apps the fake
        // accessibility tree does not have.
        let (app, title) = self.active.borrow().clone();
        let windows = FAKE_WINDOWS
            .iter()
            .filter(|(a, _)| *a == "fake")
            .map(|(_, t)| WindowEntry {
                kind: "frame".into(),
                title: t.to_string(),
                active: app == "fake" && *t == title,
            })
            .collect();
        vec![AppEntry {
            name: "fake".into(),
            windows,
        }]
    }
    async fn app_windows(&self, app: &str) -> Option<Vec<u32>> {
        (app == "fake").then(|| {
            let mut windows = vec![FAKE_FOCUS];
            windows.extend(self.more_windows.borrow().iter());
            windows
        })
    }
    async fn active_app(&self) -> String {
        self.active.borrow().0.clone()
    }
    async fn self_client(&self) -> selfguard::SelfClient {
        self.client.borrow().clone()
    }
    async fn active_pid(&self) -> Option<u32> {
        let (app, title) = self.active.borrow().clone();
        Some(fake_pid(&app, &title))
    }
    async fn term_view(
        &self,
        pid: u32,
        _: Option<&str>,
        _: &selfguard::SelfClient,
    ) -> selfguard::TermView {
        self.views.borrow().get(&pid).cloned().unwrap_or_default()
    }
    async fn term_tab(&self, pid: u32, tty: &str) -> Option<backend::TermTab> {
        let views = self.views.borrow();
        let v = views.get(&pid)?;
        v.tabs
            .as_ref()?
            .iter()
            .any(|t| t == tty)
            .then(|| backend::TermTab {
                front: self.tab_front.borrow().clone(),
                shown: v.shown.as_deref() == Some(tty),
                handle: tty.into(),
            })
    }
    async fn show_tab(&self, tab: &backend::TermTab) -> R<()> {
        self.keys.borrow_mut().push(format!("tab {}", tab.handle));
        if let Some(v) = self.views.borrow_mut().get_mut(&100) {
            v.shown = Some(tab.handle.clone());
        }
        Ok(())
    }
    async fn client_tabs(&self, me: &selfguard::SelfClient) -> Vec<selfguard::ClientTab> {
        let mut tabs: Vec<selfguard::ClientTab> = Vec::new();
        for (&pid, v) in self.views.borrow().iter() {
            for tty in v.clients.iter().filter(|_| me.daemon) {
                tabs.push(selfguard::ClientTab {
                    tty: tty.clone(),
                    terminal: selfguard::Proc {
                        pid,
                        name: v.name.clone(),
                    },
                });
            }
        }
        tabs.sort_by(|a, b| a.tty.cmp(&b.tty));
        tabs
    }
    async fn element_pid(&self, _: &u32) -> Option<u32> {
        Some(fake_pid(&self.focus_app.borrow(), ""))
    }
    async fn info(&self, id: &u32, _: usize) -> Info<u32> {
        match *id {
            FAKE_FOCUS => self.focus.borrow().clone(),
            _ => self.nodes.borrow().get(id).cloned().unwrap_or_default(),
        }
    }
    async fn identity(&self, id: &u32) -> (String, String) {
        let s = &self.shown;
        s.identities.set(s.identities.get() + 1);
        let info = self.info(id, 0).await;
        (info.role, info.name)
    }
    async fn identity_checked(&self, id: &u32) -> (String, Option<String>) {
        let (role, name) = self.identity(id).await;
        (role, (!self.reads.unreadable_name.get()).then_some(name))
    }
    fn change_mark(&self) -> u64 {
        self.shown.seq.get()
    }
    fn shown_since(&self, mark: u64) -> Option<Vec<u32>> {
        let s = &self.shown;
        s.live.get().then(|| {
            let mut out: Vec<u32> = Vec::new();
            for (n, id) in s.events.borrow().iter() {
                if *n > mark && !out.contains(id) {
                    out.push(*id);
                }
            }
            out
        })
    }
    async fn parent(&self, id: &u32) -> Option<u32> {
        self.shown.parents.borrow().get(id).copied()
    }
    fn names_surfaces(&self) -> bool {
        !self.shown.uia_roles.get()
    }
    fn names_menus(&self) -> bool {
        self.names_surfaces() || !self.shown.flyouts.borrow().is_empty()
    }
    async fn open_menus(&self, windows: &[u32]) -> Option<Vec<u32>> {
        if self.shown.flyouts.borrow().is_empty() {
            return None;
        }
        let mut out = Vec::new();
        let mut stack: Vec<u32> = Vec::new();
        for w in windows {
            stack.extend(self.info(w, 0).await.children);
        }
        while let Some(id) = stack.pop() {
            let info = self.info(&id, 0).await;
            if !info.showing {
                continue;
            }
            if info.role == "menu" {
                out.push(id);
            }
            stack.extend(info.children);
        }
        Some(out)
    }
    async fn fills_file_dialog(&self, window: &u32) -> bool {
        self.shown.file_dialogs.borrow().contains(window)
    }
    async fn app_name(&self, id: &u32) -> Option<String> {
        (!self.shown.nameless.borrow().contains(id)).then(|| "fake".into())
    }
    async fn dialogs_of(&self, _w: &WindowGeo) -> Vec<u32> {
        // The dialog `close_window` opened, when set to name it.
        match self.shown.names_dialogs.get() {
            true => self.shown.close_opens.get().into_iter().collect(),
            false => Vec::new(),
        }
    }
    async fn close_window(&self, query: &str, allowed: &[String]) -> R<WindowGeo> {
        let dialog = self
            .shown
            .close_opens
            .get()
            .ok_or_else(|| delivery::nothing_sent(backend::NO_WINDOW_CONTROL))?;
        let list = self.windows(query, allowed).await?;
        let [w] = list.as_slice() else {
            return Err(backend::not_one_window(query, &list));
        };
        self.more_windows.borrow_mut().push(dialog);
        self.shown.next.borrow_mut().push(dialog);
        self.shown.input();
        Ok(w.clone())
    }
    fn read_mark(&self) -> Option<u64> {
        self.reads.live.get().then(|| self.reads.changes.get())
    }
    fn changes_live(&self) -> bool {
        self.reads.events.get()
    }
    fn compares_content(&self) -> bool {
        self.reads.content.get()
    }
    fn changed_since(&self, near: &[u32], mark: u64) -> Option<bool> {
        // Events on one element of the app (its windows), when set;
        // else any change since `mark` while events are on.
        if let Some(w) = self.reads.events_on.get() {
            return Some(near.contains(&w));
        }
        self.reads.events.get().then(|| self.shown.seq.get() > mark)
    }
    /// As on Linux: returns once a change came and its burst settled.
    async fn wait_change(&self, _: &[u32], mark: u64, timeout: Duration) -> bool {
        if !self.reads.events.get() {
            tokio::time::sleep(timeout.min(Duration::from_millis(50))).await;
            return true;
        }
        let start = Instant::now();
        loop {
            if self.shown.seq.get() > mark {
                loop {
                    let seq = self.shown.seq.get();
                    tokio::time::sleep(Duration::from_millis(15)).await;
                    if self.shown.seq.get() == seq {
                        return true;
                    }
                }
            }
            let left = timeout.saturating_sub(start.elapsed());
            if left.is_zero() {
                return false;
            }
            tokio::time::sleep(left.min(Duration::from_millis(5))).await;
        }
    }
    async fn loading(&self, _: &[u32]) -> bool {
        self.reads.loading.get()
    }
    fn unchanged_since(&self, _: &[u32], mark: u64) -> bool {
        self.reads.live.get() && self.reads.changes.get() == mark
    }
    fn heard_changes(&self, _: &[u32]) -> bool {
        self.reads.heard.get()
    }
    async fn page(&self, doc: &u32) -> Option<backend::Page> {
        let info = self.info(doc, 0).await;
        (info.showing && render::DOCUMENT_ROLES.contains(&info.role.as_str()))
            .then(|| self.reads.page.borrow().clone())
            .flatten()
    }
    async fn may_keep(&self, _: &[u32]) -> bool {
        self.reads.live.get() && !self.reads.loading.get()
    }
    async fn still_there(&self, _: &u32) -> bool {
        self.reads.checks.set(self.reads.checks.get() + 1);
        !self.reads.gone.get()
    }
    async fn element_at(&self, x: i64, y: i64) -> Option<Focused<u32>> {
        let points = self.sem.points.borrow().clone();
        let (_, id, app) = points.into_iter().find(|(p, ..)| *p == (x, y))?;
        let mut info = self.info(&id, 0).await;
        info.children.clear();
        Some(Focused {
            id,
            info,
            app: app.into(),
        })
    }
    async fn focused(&self) -> Option<Focused<u32>> {
        Some(Focused {
            id: FAKE_FOCUS,
            info: self.focus.borrow().clone(),
            app: self.focus_app.borrow().clone(),
        })
    }
    async fn prefetch(&self, cache: &mut Cache<u32>, roots: Vec<u32>, _: bool, _: usize, _: usize) {
        self.reads.prefetches.set(self.reads.prefetches.get() + 1);
        let ms = self.reads.read_ms.get();
        if ms > 0 {
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        for id in roots {
            let info = self.info(&id, 0).await;
            cache.insert(id, info);
        }
    }
    /// As on Linux, a read without `actions` leaves them out:
    /// `fill_actions` reads them.
    async fn prefetch_with(&self, cache: &mut Cache<u32>, roots: Vec<u32>, f: &Fetch) {
        // Off-screen reads (a page's rows below the fold) take the
        // whole subtree, as Linux's does up to its limit.
        let mut read = roots.clone();
        if f.offscreen {
            let mut stack = roots;
            while let Some(id) = stack.pop()
                && read.len() < 10_000
            {
                let kids = self.info(&id, 0).await.children;
                read.extend(kids.iter().copied());
                stack.extend(kids);
            }
        }
        self.prefetch(cache, read.clone(), f.only_showing, f.text_limit, f.limit)
            .await;
        if !f.actions {
            for id in &read {
                if let Some(info) = cache.get_mut(id) {
                    info.actions.clear();
                }
            }
        }
    }
    async fn fill_actions(&self, cache: &mut Cache<u32>, ids: &[u32]) {
        for id in ids {
            let actions = self.actions(id).await;
            if let Some(info) = cache.get_mut(id) {
                info.actions = actions;
            }
        }
    }
    async fn actions(&self, id: &u32) -> Vec<String> {
        if self.reads.noise.get() {
            self.shown.seq.set(self.shown.seq.get() + 1);
        }
        self.info(id, 0).await.actions
    }
    async fn toggles(&self, id: &u32) -> backend::Toggles {
        let info = self.info(id, 0).await;
        backend::Toggles {
            checkable: info.states.contains(&"checkable"),
            expandable: info.operable,
            // Hidden rather than scrolled away: named so.
            offscreen: !info.showing && !info.name.contains("(hidden)"),
            ..backend::Toggles::from_info(&info)
        }
    }
    async fn select_item(&self, item: &u32) -> R<bool> {
        let commit =
            self.sem.selection.get().ok_or_else(|| {
                delivery::nothing_sent("its list offers no accessibility selection")
            })?;
        self.keys.borrow_mut().push(format!("select {item}"));
        if self.sem.adds.get() {
            fake_edit(&self.focus, &self.nodes, *item, |i| {
                i.states.push("selected")
            });
        } else {
            fake_pick(&self.focus, &self.nodes, *item, commit);
        }
        Ok(true)
    }
    async fn toolkit_of(&self, _: &u32) -> String {
        self.sem.toolkit.borrow().clone()
    }
    async fn labels(&self, id: &u32) -> Vec<String> {
        self.sem
            .labels
            .borrow()
            .get(id)
            .cloned()
            .unwrap_or_default()
    }
    /// "multi line" stands for the state tree and find do not show.
    async fn edit_states(&self, id: &u32) -> Option<(bool, bool)> {
        let st = self.info(id, 0).await.states;
        Some((st.contains(&"editable"), st.contains(&"multi line")))
    }
    async fn scroll_into_view(&self, id: &u32) -> R<bool> {
        let works = self.sem.scroll_to.get().ok_or(backend::NO_SCROLL_TO)?;
        self.keys.borrow_mut().push(format!("scroll_to {id}"));
        if works {
            fake_edit(&self.focus, &self.nodes, *id, |i| i.showing = true);
        }
        Ok(works)
    }
    async fn scroll_container(&self, id: &u32) -> Option<u32> {
        if self.focus.borrow().children.contains(id) {
            return Some(FAKE_FOCUS);
        }
        self.nodes
            .borrow()
            .iter()
            .find(|(_, i)| i.children.contains(id))
            .map(|(k, _)| *k)
    }
    async fn may_open_menu(&self, _: &u32) -> bool {
        !self.sem.no_menu_open.get()
    }
    async fn do_action(&self, id: &u32, index: usize) -> R<bool> {
        self.keys
            .borrow_mut()
            .push(format!("action {index} on {id}"));
        self.shown.input();
        if let Some(next) = self.reads.page_next.take() {
            *self.reads.page.borrow_mut() = Some(next);
        }
        self.content_input();
        let info = self.info(id, 0).await;
        // As AT-SPI's DoAction when the app does not reply in time.
        if info.name.contains("timeout") {
            return Err("DoAction got no reply in 2 s".into());
        }
        let action = info.actions.get(index).map(|a| semantic::norm(a));
        if !info.name.to_lowercase().contains("stuck") {
            if semantic::is_check_role(&info.role) || info.states.contains(&"checkable") {
                fake_edit(&self.focus, &self.nodes, *id, |i| {
                    flip(&mut i.states, "checked")
                });
            } else if info.operable {
                fake_edit(&self.focus, &self.nodes, *id, |i| {
                    flip(&mut i.states, "expanded")
                });
            } else if info.role == "list item"
                && matches!(action.as_deref(), Some("select" | "click"))
            {
                fake_pick(&self.focus, &self.nodes, *id, true);
            }
        }
        let mut nodes = self.nodes.borrow_mut();
        let flyouts = self.shown.flyouts.borrow();
        if let Some(menu) = flyouts.get(id)
            && let Some(host) = nodes.get_mut(&FAKE_POPUP_HOST)
        {
            match action.as_deref() {
                Some("expand") if !host.children.contains(menu) => host.children.push(*menu),
                // Closes the submenus opened from it too (higher ids).
                Some("collapse") => host.children.retain(|m| m < menu),
                _ => {}
            }
        }
        drop(flyouts);
        if let Some(n) = nodes.get_mut(id)
            && n.role == "menu"
            && n.children.is_empty()
        {
            n.children = vec![99];
            nodes.insert(99, fake_node("menu item", "Opened", &[]));
        }
        Ok(true)
    }
    async fn full_text(&self, _: &u32, _: usize) -> R<String> {
        let field = self.field.borrow().clone();
        if field.is_some() {
            self.keys.borrow_mut().push("read".into());
        }
        Ok(field.unwrap_or_default())
    }
    async fn set_text(&self, _: &u32, text: &str) -> R<bool> {
        if let Some(f) = self.field.borrow_mut().as_mut() {
            self.keys.borrow_mut().push("write".into());
            if let Some(write) = self.sem.write.get() {
                *f = write(text);
            }
        }
        Ok(true)
    }
    fn app_key(&self, id: &u32) -> Option<String> {
        match self.shown.nameless.borrow().contains(id) {
            true => Some(":1.99".into()),
            false => Some("fake".into()),
        }
    }
    async fn is_focused(&self, _: &u32) -> bool {
        match self.sem.focus_late.get() {
            0 => {}
            1 => {
                self.sem.focus_late.set(0);
                *self.field.borrow_mut() = Some(String::new());
            }
            n => self.sem.focus_late.set(n - 1),
        }
        self.field.borrow().is_some()
    }
    async fn try_focus(&self, _: &u32) -> R<Option<String>> {
        Ok(self.sem.focusable.get().then(|| "grab_focus".into()))
    }
    async fn element_center(&self, id: &u32) -> R<(i32, i32)> {
        if self.no_area.borrow().contains(id) {
            return Err(backend::NO_AREA.into());
        }
        if self.background.get() {
            return Err(backend::NOT_ACTIVE.into());
        }
        Ok((0, 0))
    }
    async fn element_boxes(&self, _: &backend::ShotTarget, ids: &[u32]) -> Vec<Option<Frame>> {
        let boxes = self.sem.boxes.borrow();
        ids.iter().map(|id| boxes.get(id).copied()).collect()
    }
    async fn has_area(&self, ids: &[u32]) -> Vec<Option<bool>> {
        let no_area = self.no_area.borrow();
        ids.iter().map(|id| Some(!no_area.contains(id))).collect()
    }
    fn check_combo(&self, _: &str) -> R<()> {
        Ok(())
    }
    async fn press_combo(&self, combo: &str) -> R<()> {
        self.keys.borrow_mut().push(format!("down {combo}"));
        // Deletes the field's text, which ctrl+a selected.
        if combo == "backspace"
            && let Some(f) = self.field.borrow_mut().as_mut()
        {
            f.clear();
        }
        self.shown.input();
        self.content_input();
        if let Some(n) = self.sem.user_after_presses.get() {
            if n <= 1 {
                self.sem.user_after_presses.set(None);
                self.takeover
                    .user_input(Instant::now(), takeover::Device::Keyboard);
            } else {
                self.sem.user_after_presses.set(Some(n - 1));
            }
        }
        // A list whose focused "Item N" moves down.
        let down = |focus: &RefCell<Info<u32>>| {
            let mut focus = focus.borrow_mut();
            if let Some(k) = focus
                .name
                .strip_prefix("Item ")
                .and_then(|k| k.parse::<u32>().ok())
            {
                focus.name = format!("Item {}", k + 1);
            }
        };
        let lag = self.lag.get();
        if combo == "down" && lag == 0 {
            down(&self.focus);
        }
        // A focused tree item expands and collapses; a focused combo
        // box moves to the next or previous entry of its list.
        let role = self.focus.borrow().role.clone();
        match (role.as_str(), combo) {
            ("tree item", "right") => self.focus.borrow_mut().states.push("expanded"),
            ("tree item", "space") => flip(&mut self.focus.borrow_mut().states, "checked"),
            ("tree item", "left") => self.focus.borrow_mut().states.retain(|s| *s != "expanded"),
            ("combo box", "down" | "up") => {
                let list = self.focus.borrow().children[0];
                let items = self.nodes.borrow()[&list].children.clone();
                let name = self.focus.borrow().name.clone();
                let at = items
                    .iter()
                    .position(|i| self.nodes.borrow()[i].name == name)
                    .unwrap_or(0);
                let to = if combo == "down" {
                    (at + 1).min(items.len() - 1)
                } else {
                    at.saturating_sub(1)
                };
                fake_pick(&self.focus, &self.nodes, items[to], true);
            }
            _ => {}
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
        self.keys.borrow_mut().push(format!("up {combo}"));
        if combo == "down" && lag > 0 {
            let focus = self.focus.clone();
            tokio::task::spawn_local(async move {
                tokio::time::sleep(Duration::from_millis(lag)).await;
                down(&focus);
            });
        }
        Ok(())
    }
    async fn type_text(&self, text: &str) -> R<String> {
        if let Some(f) = self.field.borrow_mut().as_mut() {
            *f = match self.sem.mask.get() {
                Some(mask) => mask(text),
                None => text.to_string(),
            };
        }
        Ok(String::new())
    }
    async fn clipboard_get(&self, limit: usize) -> R<Clip> {
        let text = self.clipboard.borrow().clone();
        let cut: String = text.chars().take(limit).collect();
        Ok(match text.is_empty() {
            true => Clip::Empty,
            false => Clip::Text {
                truncated: cut.len() < text.len(),
                text: cut,
            },
        })
    }
    async fn clipboard_set(&self, text: &str) -> R<()> {
        *self.clipboard.borrow_mut() = text.to_string();
        Ok(())
    }
    /// Logs clicks and scrolls; fails at x = FAIL_X, and waits at
    /// x = SLOW_X (for a call to cancel).
    async fn pointer(&self, x: i64, _: i64, button: &str, clicks: i64, scroll: i64) -> R<()> {
        if x == FAIL_X {
            return Err("pointer failed".into());
        }
        if x == SLOW_X {
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
        if clicks > 0 {
            if self.sem.click_focuses.get() && self.field.borrow().is_none() {
                *self.field.borrow_mut() = Some(String::new());
            }
            self.keys
                .borrow_mut()
                .push(format!("click {button} x{clicks}"));
            self.shown.input();
            self.content_input();
        }
        if scroll != 0 {
            self.keys.borrow_mut().push(format!("scroll {scroll}"));
            if let Some((id, n)) = self.sem.wheel.get() {
                if n > 1 {
                    self.sem.wheel.set(Some((id, n - 1)));
                } else {
                    self.sem.wheel.set(None);
                    fake_edit(&self.focus, &self.nodes, id, |i| i.showing = true);
                }
            }
            match self.reveal.get() {
                Some(n) if n > 1 => self.reveal.set(Some(n - 1)),
                Some(_) => {
                    self.reveal.set(None);
                    self.focus.borrow_mut().children.push(REVEALED);
                    self.nodes
                        .borrow_mut()
                        .insert(REVEALED, fake_node("list item", "report.pdf", &[]));
                }
                None => {}
            }
        }
        Ok(())
    }
    async fn key(&self, key: &str, down: bool) -> R<()> {
        let what = if down { "keydown" } else { "keyup" };
        self.keys.borrow_mut().push(format!("{what} {key}"));
        Ok(())
    }
    async fn cursor_position(&self) -> R<(i64, i64)> {
        Ok((12, 34))
    }
    async fn move_pointer(&self, x: i64, y: i64) -> R<()> {
        self.keys.borrow_mut().push(format!("move {x},{y}"));
        Ok(())
    }
    async fn button(&self, button: &str, down: bool) -> R<()> {
        let what = if down { "press" } else { "release" };
        self.keys.borrow_mut().push(format!("{what} {button}"));
        Ok(())
    }
    async fn activate_window(
        &self,
        query: &str,
        allowed: &[String],
    ) -> R<Option<backend::Activated>> {
        let q = query.to_lowercase();
        let (app, title) = FAKE_WINDOWS
            .into_iter()
            .find(|(app, title)| {
                allowed.iter().any(|a| a == app)
                    && (title.to_lowercase().contains(&q) || app.contains(&q))
            })
            .ok_or_else(|| {
                delivery::nothing_sent(format!("no window of an allowed app matches '{query}'"))
            })?;
        self.keys.borrow_mut().push(format!("activate {title}"));
        *self.active.borrow_mut() = (app.into(), title.into());
        Ok(Some(backend::Activated {
            app: app.into(),
            title: title.into(),
        }))
    }
    async fn windows(&self, query: &str, allowed: &[String]) -> R<Vec<WindowGeo>> {
        let q = query.to_lowercase();
        let active = self.active.borrow().clone();
        Ok(FAKE_WINDOWS
            .into_iter()
            .filter(|(app, title)| {
                allowed.iter().any(|a| a == app)
                    && (title.to_lowercase().contains(&q) || app.contains(&q))
            })
            .map(|(app, title)| {
                let pid = fake_pid(app, title);
                let (x, y, width, height) =
                    self.frames.borrow().get(&pid).copied().unwrap_or_default();
                let terminals = match app {
                    "konsole" => self.terms.borrow().clone(),
                    _ => Vec::new(),
                };
                WindowGeo {
                    title: title.into(),
                    app: app.into(),
                    active: (app, title) == (active.0.as_str(), active.1.as_str()),
                    terminals,
                    pid,
                    x,
                    y,
                    width,
                    height,
                    ..WindowGeo::default()
                }
            })
            .collect())
    }
    async fn shot_target(&self) -> R<backend::ShotTarget> {
        // "classy": an app without an accessibility name, known by its
        // window class only.
        let (app, title) = self.active.borrow().clone();
        let class = match app.as_str() {
            "" => "org.example.mystery".to_string(),
            "classy" => "org.example.Fake".to_string(),
            _ => app.clone(),
        };
        let by_class = app == "classy";
        Ok(backend::ShotTarget {
            app: if by_class { class.to_lowercase() } else { app },
            by_class,
            class,
            caption: title.clone(),
            area: Some((10.0, 20.0, 400.0, 200.0)),
            client: Some((10.0, 40.0)),
            handle: title,
        })
    }
    async fn background_target(
        &self,
        query: &str,
        _allowed: &[String],
    ) -> R<Option<(backend::ShotTarget, bool)>> {
        if !self.shown.background_shots.get() {
            return Ok(None);
        }
        let q = query.to_lowercase();
        let found = FAKE_WINDOWS
            .into_iter()
            .find(|(app, title)| title.to_lowercase().contains(&q) || app.contains(&q));
        Ok(found.map(|(app, title)| {
            let target = backend::ShotTarget {
                app: app.into(),
                by_class: false,
                class: app.into(),
                caption: title.into(),
                area: Some((10.0, 20.0, 400.0, 200.0)),
                client: Some((10.0, 40.0)),
                handle: title.into(),
            };
            (target, self.active.borrow().1 == title)
        }))
    }
    async fn screenshot(&self, target: &backend::ShotTarget) -> R<Shot> {
        if let Some(e) = self.shown.shot_error.borrow().clone() {
            return Err(e);
        }
        if self.shown.refuse_behind.get() && self.active.borrow().1 != target.handle {
            self.shown.refuse_behind.set(false);
            self.shown.background_shots.set(false);
            return Err(format!("{} it where it is", backend::SHOT_REFUSED_BEHIND));
        }
        // The capture is of the window checked, or fails; where
        // windows are captured where they are, of any window.
        let known = self.shown.background_shots.get()
            && FAKE_WINDOWS.iter().any(|(_, t)| *t == target.handle);
        if self.active.borrow().1 != target.handle && !known {
            return Err("the active window changed".into());
        }
        // A 200x100 image of a 400x200 area at (10, 20): 2x scaling.
        let path = self.allow_file.with_extension("png");
        std::fs::write(&path, b"").map_err(|e| e.to_string())?;
        Ok(Shot {
            path: path.display().to_string(),
            pixels: Some(Box::new(|| {
                Ok(shot::Pixels {
                    width: 200,
                    height: 100,
                    channels: 3,
                    data: vec![128; 200 * 100 * 3],
                })
            })),
            area: target.area,
        })
    }
}

/// The pid of a fake window's process: Konsole 100, each Fake window a
/// process of its own (notes 200, todo 201).
fn fake_pid(app: &str, title: &str) -> u32 {
    match (app, title.starts_with("todo")) {
        ("konsole", _) => 100,
        ("fake", false) => 200,
        ("fake", true) => 201,
        _ => 0,
    }
}

/// How the fake answers `act`'s verified actions. Actions flip a check
/// box's `checked` and an expandable (operable) element's `expanded`,
/// unless its name has "stuck"; an entry's select or click action picks
/// it (and its combo box shows it).
#[derive(Default)]
pub(crate) struct FakeSemantic {
    /// `set_text` (the accessibility write) leaves the field (`field`)
    /// holding this of the text, when Some; else it changes nothing.
    pub(crate) write: std::cell::Cell<Option<FakeMask>>,
    /// `select_item`: None: no Selection interface; Some(true): picks
    /// the entry; Some(false): only marks it selected, as Qt's hidden
    /// combo box list does.
    pub(crate) selection: std::cell::Cell<Option<bool>>,
    /// `scroll_into_view`: None: no ScrollTo; Some(true) shows the
    /// element; Some(false): declined.
    pub(crate) scroll_to: std::cell::Cell<Option<bool>>,
    /// The wheel shows element `.0` after `.1` turns.
    pub(crate) wheel: std::cell::Cell<Option<(u32, u32)>>,
    /// `try_focus` works.
    pub(crate) focusable: std::cell::Cell<bool>,
    /// The field (`field` None) takes focus once this many more
    /// `is_focused` reads went by (a late grab), when not 0.
    pub(crate) focus_late: std::cell::Cell<u32>,
    /// A click gives the field (`field` None) the focus.
    pub(crate) click_focuses: std::cell::Cell<bool>,
    /// `may_open_menu` says no (Firefox).
    pub(crate) no_menu_open: std::cell::Cell<bool>,
    /// `toolkit_of` for every element ("" by default).
    pub(crate) toolkit: RefCell<String>,
    /// `select_item` adds to the selection, as AT-SPI's SelectChild
    /// does in a multi-selection list that is not cleared first.
    pub(crate) adds: std::cell::Cell<bool>,
    /// `element_at`: the element at each point, and its app.
    pub(crate) points: RefCell<Vec<FakePoint>>,
    /// `element_boxes`: each element's screen box.
    pub(crate) boxes: RefCell<HashMap<u32, Frame>>,
    /// The user types once this many more key presses went out.
    pub(crate) user_after_presses: std::cell::Cell<Option<usize>>,
    /// `labels` per element.
    pub(crate) labels: RefCell<HashMap<u32, Vec<String>>>,
    /// What the field keeps of typed text (an input mask), when Some.
    pub(crate) mask: std::cell::Cell<Option<FakeMask>>,
}

/// What a fake field keeps of the text typed into it.
type FakeMask = fn(&str) -> String;

/// The fake's node `id` (the focus element too), changed by `f`.
fn fake_edit(
    focus: &RefCell<Info<u32>>,
    nodes: &RefCell<HashMap<u32, Info<u32>>>,
    id: u32,
    f: impl FnOnce(&mut Info<u32>),
) {
    if id == FAKE_FOCUS {
        f(&mut focus.borrow_mut());
    } else if let Some(n) = nodes.borrow_mut().get_mut(&id) {
        f(n);
    }
}

/// Toggle `state` in `states`.
fn flip(states: &mut Vec<&'static str>, state: &'static str) {
    match states.iter().position(|s| *s == state) {
        Some(i) => {
            states.remove(i);
        }
        None => states.push(state),
    }
}

/// Pick entry `item` of a fake list: it alone is selected, and with
/// `commit` the combo box holding the list is named after it.
fn fake_pick(
    focus: &RefCell<Info<u32>>,
    nodes: &RefCell<HashMap<u32, Info<u32>>>,
    item: u32,
    commit: bool,
) {
    let (list, label) = {
        let n = nodes.borrow();
        let Some(list) = n
            .iter()
            .find(|(_, i)| i.children.contains(&item))
            .map(|(k, _)| *k)
        else {
            return;
        };
        (list, n[&item].name.clone())
    };
    let siblings = nodes.borrow()[&list].children.clone();
    for sib in siblings {
        fake_edit(focus, nodes, sib, |i| {
            i.states.retain(|s| *s != "selected");
            if sib == item {
                i.states.push("selected");
            }
        });
    }
    if commit {
        let combo = if focus.borrow().children.contains(&list) {
            Some(FAKE_FOCUS)
        } else {
            nodes
                .borrow()
                .iter()
                .find(|(_, i)| i.children.contains(&list))
                .map(|(k, _)| *k)
        };
        if let Some(c) = combo {
            fake_edit(focus, nodes, c, |i| {
                if i.role == "combo box" && i.name != "Encoding" {
                    i.name = label.clone();
                }
            });
        }
    }
}

/// Elements the fake app shows (a menu or dialog opening) and the
/// events it sends for them.
#[derive(Default)]
pub(crate) struct FakeShown {
    /// `shown_since` hears of them (else None: callers scan).
    pub(crate) live: std::cell::Cell<bool>,
    /// The change sequence: `change_mark`.
    pub(crate) seq: std::cell::Cell<u64>,
    /// (sequence number, element) per shown event.
    pub(crate) events: RefCell<Vec<(u64, u32)>>,
    /// Elements the next input (click, key, action) shows.
    pub(crate) next: RefCell<Vec<u32>>,
    /// Parent of an element, by id.
    pub(crate) parents: RefCell<HashMap<u32, u32>>,
    /// `dialogs_of` names the dialog `close_window` opens.
    pub(crate) names_dialogs: std::cell::Cell<bool>,
    /// `close_window` leaves the window open and opens this dialog
    /// window; without it, the fake has no window control.
    pub(crate) close_opens: std::cell::Cell<Option<u32>>,
    /// `identity` calls so far.
    pub(crate) identities: std::cell::Cell<u32>,
    /// Elements of another app (another `app_key`) whose name cannot
    /// be read (`app_name` None).
    pub(crate) nameless: RefCell<Vec<u32>>,
    /// Roles do not name surfaces (as UIA's): `names_surfaces` false.
    pub(crate) uia_roles: std::cell::Cell<bool>,
    /// Dialogs `fills_file_dialog` takes for file dialogs.
    pub(crate) file_dialogs: RefCell<Vec<u32>>,
    /// Submenus open apart from their entry, as UIA's XAML flyouts:
    /// expanding entry k shows menu `flyouts[k]` in the pane
    /// FAKE_POPUP_HOST; `open_menus` finds them.
    pub(crate) flyouts: RefCell<HashMap<u32, u32>>,
    /// `screenshot` fails with this cause.
    pub(crate) shot_error: RefCell<Option<String>>,
    /// Screenshots capture a window where it is (as on KDE):
    /// `background_target` finds any window, allowed or not, so the
    /// server's own check shows.
    pub(crate) background_shots: std::cell::Cell<bool>,
    /// As an older KWin: the first capture of a window not in front is
    /// refused, and windows are no longer captured where they are.
    pub(crate) refuse_behind: std::cell::Cell<bool>,
}

impl FakeShown {
    /// The elements an input shows appear, with an event each.
    pub(crate) fn input(&self) {
        for id in self.next.take() {
            self.seq.set(self.seq.get() + 1);
            self.events.borrow_mut().push((self.seq.get(), id));
        }
    }
}

/// Where the fake shows a flyout (`FakeShown::flyouts`).
pub(crate) const FAKE_POPUP_HOST: u32 = 40;

/// A change an input makes: after this many ms, renaming an element.
type FakeChange = (u64, Option<(u32, String)>);

/// The fake's change events, for kept reads: off unless a test turns
/// them on.
#[derive(Default)]
pub(crate) struct FakeReads {
    /// Names cannot be read (`identity_checked`): the app is busy.
    pub(crate) unreadable_name: std::cell::Cell<bool>,
    /// Change events are listened to and the app sends them.
    pub(crate) live: std::cell::Cell<bool>,
    /// The app was heard sending change events (`heard_changes`).
    pub(crate) heard: std::cell::Cell<bool>,
    /// Bumped by a test for each change the app reports.
    pub(crate) changes: std::cell::Cell<u64>,
    /// A document of the app is loading.
    pub(crate) loading: std::cell::Cell<bool>,
    /// Elements of kept reads are gone (`still_there` false).
    pub(crate) gone: std::cell::Cell<bool>,
    /// `prefetch` calls so far: reads that were not reused.
    pub(crate) prefetches: std::cell::Cell<u32>,
    /// `still_there` calls so far.
    pub(crate) checks: std::cell::Cell<u32>,
    /// The page the app's window shows (`page`), when Some.
    pub(crate) page: RefCell<Option<backend::Page>>,
    /// The page the next action leaves shown (a link followed).
    pub(crate) page_next: RefCell<Option<backend::Page>>,
    /// `changed_since` says the app changed when asked about this
    /// element of it (the app's windows), when Some.
    pub(crate) events_on: std::cell::Cell<Option<u32>>,
    /// The effect line compares the app's content (`compares_content`).
    pub(crate) content: std::cell::Cell<bool>,
    /// `wait_change` hears of changes (`changes_live`): each bumps the
    /// change mark (`FakeShown::seq`) and `changes`.
    pub(crate) events: std::cell::Cell<bool>,
    /// Changes the next input (action, click, key) makes, each this
    /// many ms after it, renaming an element when Some.
    pub(crate) next: RefCell<Vec<FakeChange>>,
    /// The app changes on each read of an element's actions, as a live
    /// page does between an input call's start and its input.
    pub(crate) noise: std::cell::Cell<bool>,
    /// Each `prefetch` takes this many ms (a large page).
    pub(crate) read_ms: std::cell::Cell<u64>,
}

/// Windows on the fake desktop: (app, title).
pub(crate) const FAKE_WINDOWS: [(&str, &str); 3] = [
    ("konsole", "~ : bash — Konsole"),
    ("fake", "notes.txt — Fake"),
    ("fake", "todo.txt — Fake"),
];

pub(crate) const FAKE_FOCUS: u32 = 7;

/// The element `FakeBackend::reveal` shows.
const REVEALED: u32 = 60;

/// `pointer` at this x fails.
pub(crate) const FAIL_X: i64 = 666;

/// `pointer` at this x takes 5 s.
pub(crate) const SLOW_X: i64 = 777;

pub(crate) fn fake_node(role: &str, name: &str, kids: &[u32]) -> Info<u32> {
    Info {
        role: role.into(),
        name: name.into(),
        showing: true,
        actions: vec!["Press".into()],
        children: kids.to_vec(),
        ..Info::default()
    }
}
