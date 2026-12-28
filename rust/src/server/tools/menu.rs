//! `menu`: runs a menu entry by its path.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Fetch, Info, R};
use crate::render;
use crate::server::Server;
use crate::server::args::req_s;
use crate::server::gate::GATE;
use crate::server::reads::{PREFETCH_MORE, search_fetch};
use crate::server::waits::WAIT_FALLBACK;

/// Why `act` opens no menu of Firefox's (see `Backend::may_open_menu`).
pub(crate) const NO_MENU_OPEN: &str = "opening its menu through accessibility can hang or crash this app \
     (Firefox); nothing sent: click it (or focus it and key alt+down), then act on the entry";

/// Rounds of fetching what a menu walk misses before giving up on a part
/// of the tree that does not answer.
pub(crate) const MENU_FETCH_ROUNDS: usize = 50;

/// How long `menu` waits for a submenu it opened to list its entries.
pub(crate) const MENU_OPEN_WAIT: Duration = Duration::from_millis(2000);

/// Between looks for a menu that is no window of its own (`open_menus`).
pub(crate) const MENU_POLL: Duration = Duration::from_millis(30);

/// After this long, a menu that showed before a submenu was opened may be
/// that submenu (opened again) rather than one about to close.
const MENU_OLD_AFTER: Duration = Duration::from_millis(400);

/// The action that runs a menu entry: press, click and the like, else its
/// only (or first) action; None without any.
pub(crate) fn menu_action(actions: &[String]) -> Option<usize> {
    const RUN: [&str; 7] = [
        "press", "click", "activate", "trigger", "toggle", "select", "check",
    ];
    actions
        .iter()
        .position(|a| RUN.contains(&a.to_lowercase().as_str()))
        .or((!actions.is_empty()).then_some(0))
}

/// Longest wait for a parent menu `open_parents` opened to show.
const PARENT_MENU_WAIT: Duration = Duration::from_millis(500);

impl<B: Backend> Server<B> {
    pub(crate) async fn menu(&self, a: &Json) -> R<String> {
        let app = req_s(a, "app")?;
        let path = render::menu_path(a.get("path"))?;
        self.b.enable().await;
        let windows = self.app_windows(&app).await?;
        self.permit(&app).await?;
        let app_key = app.to_lowercase();
        let mut cache = Cache::new();
        let bar = self.menu_bar(&app, &windows, &mut cache).await?;
        self.guard_element(&bar).await?;
        let hidden = !cache[&bar].showing;
        let mut node = bar;
        let mut trail: Vec<String> = Vec::new();
        // The menu items walked, from the bar down (`open_parents`).
        let mut chain: Vec<B::Id> = Vec::new();
        let mut opened: Vec<String> = Vec::new();
        let where_ = |trail: &[String]| {
            if trail.is_empty() {
                format!("{app}'s menu bar")
            } else {
                render::json_str(&trail.join(" > "))
            }
        };
        let open_note = |opened: &[String]| {
            if opened.is_empty() {
                String::new()
            } else {
                format!(
                    " (opened {} to read it; it may still be open: key escape closes it)",
                    opened.join(", ")
                )
            }
        };
        for seg in &path {
            let mut items = self.menu_entries(&mut cache, &node).await;
            if items.is_empty() && !trail.is_empty() {
                self.open_parents(&chain, &windows, &app_key)
                    .await
                    .map_err(|e| format!("{}: {e}{}", where_(&trail), open_note(&opened)))?;
                // Those stay open too: each takes an escape.
                for parent in trail.iter().take(trail.len().saturating_sub(1)) {
                    let name = render::json_str(parent);
                    if !opened.contains(&name) {
                        opened.push(name);
                    }
                }
                items = self
                    .open_submenu(&mut cache, &node, &windows)
                    .await
                    .map_err(|e| format!("{}: {e}{}", where_(&trail), open_note(&opened)))?;
                opened.push(render::json_str(trail.last().unwrap()));
            }
            let item = match render::pick_menu_item(&cache, &items, seg) {
                Ok(item) => item,
                // A path in another language than the UI ("File > Save As"
                // in a Turkish Kate): KDE's English object names.
                Err(e) => {
                    let ids = futures_util::future::join_all(
                        items
                            .iter()
                            .map(|id| async { (id.clone(), self.b.object_id(id).await) }),
                    )
                    .await;
                    render::pick_by_object_name(&ids, seg).ok_or_else(|| {
                        format!("in {}: {e}{}", where_(&trail), open_note(&opened))
                    })?
                }
            };
            trail.push(cache[&item].name.trim().to_string());
            chain.push(item.clone());
            node = item;
        }
        self.b
            .fill_actions(&mut cache, std::slice::from_ref(&node))
            .await;
        let list = trail.is_empty() || render::is_submenu(&cache, &cache[&node]);
        if list {
            // The listing is what opened.
            let _ = GATE.try_with(|g| g.borrow_mut().quiet = true);
            let mut items = self.menu_entries(&mut cache, &node).await;
            if items.is_empty() && !trail.is_empty() {
                self.open_parents(&chain, &windows, &app_key)
                    .await
                    .map_err(|e| format!("{}: {e}{}", where_(&trail), open_note(&opened)))?;
                // Those stay open too: each takes an escape.
                for parent in trail.iter().take(trail.len().saturating_sub(1)) {
                    let name = render::json_str(parent);
                    if !opened.contains(&name) {
                        opened.push(name);
                    }
                }
                items = self
                    .open_submenu(&mut cache, &node, &windows)
                    .await
                    .map_err(|e| format!("{}: {e}{}", where_(&trail), open_note(&opened)))?;
                opened.push(render::json_str(trail.last().unwrap()));
            }
            self.b.fill_actions(&mut cache, &items).await;
            let mut lines = vec![format!(
                "{}{}:",
                where_(&trail),
                if hidden && trail.is_empty() {
                    " (hidden: its entries still work through `menu`)"
                } else {
                    ""
                }
            )];
            for id in &items {
                let rid = self.add_ref(id, &cache[id], &app_key).await;
                // A submenu's action only opens it: "(submenu)" says that
                // ("click" is implied for menu roles, so nothing is listed).
                let line = if render::is_submenu(&cache, &cache[id]) {
                    let info = Info {
                        actions: vec!["click".into()],
                        ..cache[id].clone()
                    };
                    format!("{} (submenu)", render::describe(&info, rid))
                } else {
                    render::describe(&cache[id], rid)
                };
                lines.push(line);
            }
            if items.is_empty() {
                lines.push("(no entries)".into());
            }
            let note = open_note(&opened);
            if !note.is_empty() {
                lines.push(note.trim().to_string());
            }
            return Ok(lines.join("\n"));
        }
        let info = &cache[&node];
        let what = render::json_str(&trail.join(" > "));
        if info.states.contains(&"disabled") {
            return Err(format!("{what} is disabled{}", open_note(&opened)));
        }
        let idx = menu_action(&info.actions)
            .ok_or_else(|| format!("{what} has no action{}", open_note(&opened)))?;
        let ok = self.b.do_action(&node, idx).await?;
        let reply = format!("{what} -> {}", if ok { "ok" } else { "failed" });
        Ok(reply)
    }

    /// The menu bar of `app`'s active window, else of its other windows (a
    /// dialog in front has none). Hidden menu bars count: KDE apps keep
    /// theirs in the tree when the hamburger menu replaces it, and their
    /// entries still work.
    async fn menu_bar(&self, app: &str, windows: &[B::Id], cache: &mut Cache<B::Id>) -> R<B::Id> {
        let fetch = |limit| Fetch {
            only_showing: false,
            text_limit: 0,
            limit,
            actions: false,
            stop_roles: &render::MENU_BAR_STOP,
            offscreen: false,
        };
        self.b
            .prefetch_with(cache, windows.to_vec(), &fetch(1))
            .await;
        let mut order: Vec<&B::Id> = windows.iter().filter(|w| cache.contains_key(*w)).collect();
        order.sort_by_key(|w| {
            let i = &cache[*w];
            (!i.states.contains(&"active"), !i.showing)
        });
        for w in order {
            let kids = cache[w].children.clone();
            self.b
                .prefetch_with(cache, kids, &fetch(render::FIND_MAX_SEEN))
                .await;
            for _ in 0..MENU_FETCH_ROUNDS {
                match render::menu_bars(cache, std::slice::from_ref(w)) {
                    Ok(bars) => {
                        if let Some(bar) = bars.into_iter().next() {
                            return Ok(bar);
                        }
                        break;
                    }
                    Err(missing) => {
                        self.b
                            .prefetch_with(cache, missing, &fetch(PREFETCH_MORE))
                            .await
                    }
                }
            }
        }
        Err(format!(
            "no menu bar in '{app}'s windows; the app may have only a hamburger or \
             context menu: find its button and act on it, or use key"
        ))
    }

    /// The entries of `node` (a menu bar or submenu entry), fetching what is
    /// missing.
    async fn menu_entries(&self, cache: &mut Cache<B::Id>, node: &B::Id) -> Vec<B::Id> {
        let fetch = Fetch {
            only_showing: false,
            text_limit: 0,
            limit: PREFETCH_MORE,
            actions: false,
            stop_roles: &[],
            offscreen: false,
        };
        for _ in 0..MENU_FETCH_ROUNDS {
            match render::menu_items(cache, node) {
                Ok(items) => return items,
                Err(missing) => self.b.prefetch_with(cache, missing, &fetch).await,
            }
        }
        Vec::new()
    }

    /// Open a submenu whose entries are not in the tree until it is shown
    /// (Firefox), and wait for them.
    /// Open the menus above `node` on the way to it (`chain`, from the menu
    /// bar down, `node` last), so it opens on screen: KDE fills some menus
    /// (Dolphin's "Create New", KNewFileMenu) only when they are shown,
    /// and a submenu of a menu bar Dolphin hides is not shown by its own
    /// action. Menus already listed need no wait for their entries.
    async fn open_parents(&self, chain: &[B::Id], windows: &[B::Id], app: &str) -> R<()> {
        let Some((_, parents)) = chain.split_last() else {
            return Ok(());
        };
        // On Wayland an app shows a popup menu only after recent input from
        // the user (an input serial): actions alone left Dolphin's "Create
        // New" empty. A shift press and release, which types nothing, gives
        // it one; only while that app's window is in front.
        if self
            .require_active_allowed()
            .await
            .is_ok_and(|front| front.eq_ignore_ascii_case(app))
        {
            self.b.press_combo("shift").await?;
        }
        for p in parents {
            if !self.b.may_open_menu(p).await {
                return Ok(());
            }
            let actions = self.b.actions(p).await;
            if let Some(idx) = actions.iter().position(|a| a.to_lowercase() == "show menu") {
                // Shown before its submenu's action runs, or that one is
                // not shown either.
                let mark = self.b.change_mark();
                self.b.do_action(p, idx).await?;
                self.b.wait_change(windows, mark, PARENT_MENU_WAIT).await;
            }
        }
        Ok(())
    }

    /// The entries of the submenu `node` opened when they are not below it
    /// (`open_menus`): of the first menu showing that does not hold `node`,
    /// one that showed before it was opened (`before`) only with `old`.
    async fn detached_entries(
        &self,
        cache: &mut Cache<B::Id>,
        node: &B::Id,
        windows: &[B::Id],
        before: &[B::Id],
        old: bool,
    ) -> Vec<B::Id> {
        let Some(menus) = self.b.open_menus(windows).await else {
            return Vec::new();
        };
        let (new, seen): (Vec<B::Id>, Vec<B::Id>) =
            menus.into_iter().partition(|m| !before.contains(m));
        let menus = match old {
            true => new.into_iter().chain(seen).collect(),
            false => new,
        };
        for menu in menus {
            let mut one = Cache::new();
            self.b
                .prefetch_with(
                    &mut one,
                    vec![menu.clone()],
                    &search_fetch(0, render::FIND_MAX_SEEN),
                )
                .await;
            if render::holds(&one, &menu, node) {
                continue;
            }
            let items = self.menu_entries(&mut one, &menu).await;
            cache.extend(one);
            if !items.is_empty() {
                return items;
            }
        }
        Vec::new()
    }

    async fn open_submenu(
        &self,
        cache: &mut Cache<B::Id>,
        node: &B::Id,
        windows: &[B::Id],
    ) -> R<Vec<B::Id>> {
        if !self.b.may_open_menu(node).await {
            return Err(
                "this app lists a submenu's entries only while it is open, and opening \
                 its menus through accessibility can hang or crash it (Firefox); open the \
                 menu with key (alt + its underlined letter, or f10), then call menu again"
                    .into(),
            );
        }
        let actions = self.b.actions(node).await;
        let idx = actions
            .iter()
            .position(|a| {
                ["show menu", "expand", "open", "click", "press", "activate"]
                    .contains(&a.to_lowercase().as_str())
            })
            .or((!actions.is_empty()).then_some(0))
            .ok_or(
                "its entries are not in the accessibility tree and it has no action to open it",
            )?;
        // Menus open already (the one holding `node`, or one left open) are
        // not the submenu, unless nothing else shows.
        let mut before = self.b.open_menus(windows).await.unwrap_or_default();
        // Open already (a listing left it so): closed first, with what it
        // opened in turn, so the menu that shows is its own.
        if !before.is_empty()
            && let Some(c) = actions
                .iter()
                .position(|a| a.eq_ignore_ascii_case("collapse"))
            && self.b.info(node, 0).await.states.contains(&"expanded")
        {
            self.b.do_action(node, c).await?;
            let start = Instant::now();
            while start.elapsed() < MENU_OLD_AFTER {
                tokio::time::sleep(MENU_POLL).await;
                let now = self.b.open_menus(windows).await.unwrap_or_default();
                if now.len() < before.len() {
                    before = now;
                    break;
                }
            }
        }
        let mut mark = self.b.change_mark();
        self.b.do_action(node, idx).await?;
        let start = Instant::now();
        loop {
            // Read the entry afresh: what the cache holds predates the popup.
            let mut fresh = Cache::new();
            fresh.insert(node.clone(), self.b.info(node, 0).await);
            let mut items = self.menu_entries(&mut fresh, node).await;
            if items.is_empty() {
                let old = start.elapsed() >= MENU_OLD_AFTER;
                items = self
                    .detached_entries(&mut fresh, node, windows, &before, old)
                    .await;
            }
            cache.extend(fresh);
            if !items.is_empty() {
                return Ok(items);
            }
            let left = MENU_OPEN_WAIT.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!(
                    "opened it, but no entries appeared within {} ms",
                    MENU_OPEN_WAIT.as_millis()
                ));
            }
            self.b
                .wait_change(windows, mark, left.min(WAIT_FALLBACK))
                .await;
            mark = self.b.change_mark();
        }
    }
}
