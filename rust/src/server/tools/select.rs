//! act's `select`: an entry of a combo box, list, tab list or menu button.

use std::time::{Duration, Instant};

use crate::backend::{Backend, Cache, Fetch, R};
use crate::server::Server;
use crate::server::locate::Target;
use crate::server::reads::search_fetch;
use crate::server::tools::menu::{MENU_FETCH_ROUNDS, MENU_OPEN_WAIT, NO_MENU_OPEN};
use crate::server::waits::{VERIFY_POLL, VERIFY_WAIT, WAIT_FALLBACK};
use crate::{render, semantic};

/// Nodes `act(action=select)` reads under a control for its entries.
const OPTIONS_FETCH: usize = 2000;

impl<B: Backend> Server<B> {
    /// The fallback for a closed combo box that takes no focus without the
    /// pointer (Qt's): open its list through its own action (a shown popup
    /// takes the keyboard), press down or up from the entry it highlights
    /// (selected or focused there, else the current value) to `want`, and
    /// Enter. Needs the full tier, like `key_on`.
    async fn select_in_popup(&self, t: &Target<B::Id>, want: &str) -> R<String> {
        self.keys_permitted(t, "enter", "select it").await?;
        let control = &t.id;
        if !self.b.may_open_menu(control).await {
            return Err(NO_MENU_OPEN.into());
        }
        let actions = self.b.actions(control).await;
        let open = actions
            .iter()
            .position(|a| semantic::norm(a) == "showmenu")
            .or_else(|| actions.iter().position(|a| semantic::norm(a) == "press"))
            .ok_or("it has no action that opens its list")?;
        self.b.do_action(control, open).await?;
        // Keys go to the popup once its list shows (Qt reports no focus
        // for it): wait for that.
        let start = Instant::now();
        let (cache, items) = loop {
            let (cache, items) = self.read_options(control).await;
            if items.iter().any(|id| cache[id].showing) {
                break (cache, items);
            }
            if start.elapsed() >= VERIFY_WAIT {
                return Err(format!(
                    "opened its list ({}), but no list showed; no key sent (it may still be \
                     open: key escape closes it)",
                    actions[open]
                ));
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        let enabled: Vec<&B::Id> = items
            .iter()
            .filter(|id| !cache[*id].states.contains(&"disabled"))
            .collect();
        let at = |id: &B::Id| enabled.iter().position(|e| *e == id);
        let wanted = enabled
            .iter()
            .position(|id| render::menu_norm(&cache[*id].name) == render::menu_norm(want))
            .ok_or("its list does not show that entry; no key sent (key escape closes it)")?;
        let lit = |state: &str| {
            enabled
                .iter()
                .position(|id| cache[*id].states.contains(&state))
        };
        let from = lit("focused")
            .or_else(|| lit("selected"))
            .or_else(|| semantic::current(&cache, control, &items).and_then(|c| at(&c)))
            .ok_or(
                "cannot tell which entry its list highlights; no key sent (key escape closes it)",
            )?;
        let steps = wanted as i64 - from as i64;
        let key = if steps > 0 { "down" } else { "up" };
        let n = steps.unsigned_abs();
        let open_note = "; its list may still be open: key escape closes it";
        for i in 0..n {
            if i > 0 {
                self.gate(true)
                    .await
                    .map_err(|e| format!("{e} after {i} of {n} presses of {key}{open_note}"))?;
            }
            self.b.press_combo(key).await?;
        }
        self.gate(true)
            .await
            .map_err(|e| format!("{e} after opening its list, before enter{open_note}"))?;
        self.b.press_combo("enter").await?;
        Ok(match steps {
            0 => format!("{} + key enter", actions[open]),
            n => format!(
                "{} + key {key} x{} + enter",
                actions[open],
                n.unsigned_abs()
            ),
        })
    }

    /// The control's subtree, hidden parts included (a closed combo box's
    /// list), and its entries.
    async fn read_options(&self, control: &B::Id) -> (Cache<B::Id>, Vec<B::Id>) {
        let mut cache = Cache::new();
        let fetch = Fetch {
            only_showing: false,
            text_limit: render::FIND_TEXT_LIMIT,
            limit: OPTIONS_FETCH,
            actions: false,
            stop_roles: &[],
            offscreen: false,
        };
        // Its entries may have come or gone since it was found.
        let mut next = vec![self.b.live(control)];
        for _ in 0..MENU_FETCH_ROUNDS {
            self.b.prefetch_with(&mut cache, next, &fetch).await;
            let (items, missing) = semantic::walk_options(&cache, control);
            // What the read skipped (past its limit, or a backend that
            // reads one level a call), until enough was read.
            if missing.is_empty() || cache.len() >= OPTIONS_FETCH {
                return (cache, items);
            }
            next = missing;
        }
        let items = semantic::options(&cache, control);
        (cache, items)
    }

    /// Whether `control` shows the entry `label` (of `labels`, all its
    /// entries) as its value, or the entry `item` reads selected or
    /// checked; waits up to VERIFY_WAIT for it. Also what it shows then.
    async fn option_shown(
        &self,
        control: &B::Id,
        item: &B::Id,
        label: &str,
        labels: &[String],
    ) -> (bool, String) {
        let start = Instant::now();
        let near = std::slice::from_ref(control);
        let want = render::menu_norm(label);
        loop {
            let mark = self.b.change_mark();
            let (info, state) = tokio::join!(self.b.info(control, 0), self.b.toggles(item));
            let named = semantic::named_option(&info.name, info.text.as_deref(), labels);
            let ok = match named {
                Some(i) => render::menu_norm(&labels[i]) == want,
                None => state.selected || state.checked,
            };
            let left = VERIFY_WAIT.saturating_sub(start.elapsed());
            if ok || left.is_zero() {
                let shows = match named {
                    Some(i) => format!("it shows {}", render::json_str(&labels[i])),
                    None if ok => format!("{} reads selected", render::json_str(label)),
                    None => format!("{} is not selected", render::json_str(label)),
                };
                return (ok, shows);
            }
            self.b.wait_change(near, mark, left.min(VERIFY_POLL)).await;
        }
    }

    /// select with `option`: pick the entry of a combo box, list, tab list
    /// or menu button named `want`, without the pointer: through the
    /// list's Selection, else the entry's own action, else (a closed combo
    /// box, full tier) focus and arrow keys; each tried only while the one
    /// before is not verified.
    pub(crate) async fn select_option(&self, t: &Target<B::Id>, want: &str) -> R<String> {
        let control = &t.id;
        let (mut cache, mut items) = self.read_options(control).await;
        let opened = items.is_empty();
        let mut open_note = String::new();
        if opened {
            let (how, found) = self.open_options(t, &mut cache).await?;
            items = found;
            open_note = format!("opened it ({how}); ");
        }
        let item = semantic::pick_option(&cache, &items, want).map_err(|e| {
            let left = if opened {
                " (it may still be open: key escape closes it)"
            } else {
                "; nothing sent"
            };
            format!("{open_note}{e}{left}")
        })?;
        let label = cache[&item].name.trim().to_string();
        let quoted = render::json_str(&label);
        let labels: Vec<String> = items.iter().map(|id| cache[id].name.clone()).collect();
        let current = semantic::current(&cache, control, &items);
        if !opened && current.as_ref() == Some(&item) {
            return Ok(format!("already {quoted}; nothing sent"));
        }
        // Opened, its menu may still show: the opening was sent.
        let still_open = if opened {
            " (it may still be open: key escape closes it)"
        } else {
            ""
        };
        let none = if opened {
            "nothing selected"
        } else {
            "nothing sent"
        };
        if cache[&item].states.contains(&"disabled") {
            return Err(format!(
                "{open_note}{quoted} is disabled; {none}{still_open}"
            ));
        }
        let mut tried: Vec<String> = Vec::new();
        let mut shows = String::new();
        // In a web page, Selection sets the entry's selected state without
        // the events the page's script listens to: the entry's own action
        // runs them.
        let web = matches!(
            self.b.toolkit_of(control).await.as_str(),
            "gecko" | "chromium"
        );
        if !opened && !web && self.b.select_item(&item).await.is_ok() {
            tried.push("Selection".into());
            let (ok, s) = self.option_shown(control, &item, &label, &labels).await;
            if ok {
                let more = self.also_selected(control, &item).await;
                return Ok(format!("{quoted} selected (Selection; verified){more}"));
            }
            shows = s;
        }
        let actions = self.b.actions(&item).await;
        if let Some(idx) = semantic::item_action(&actions) {
            self.b.do_action(&item, idx).await?;
            tried.push(format!("the entry's {} action", actions[idx]));
            let (ok, s) = self.option_shown(control, &item, &label, &labels).await;
            if ok {
                let more = match opened {
                    true => String::new(),
                    false => self.also_selected(control, &item).await,
                };
                return Ok(format!(
                    "{open_note}{quoted} selected ({}; verified){more}",
                    actions[idx]
                ));
            }
            if opened && !self.b.toggles(&item).await.showing {
                // A menu button that does not show its value: the entry ran
                // and its menu closed.
                return Ok(format!(
                    "{open_note}{quoted}: {} -> ok (the menu closed; the control does not \
                     show a value to verify)",
                    actions[idx]
                ));
            }
            shows = s;
        }
        // A closed combo box takes arrow keys: as many as entries between
        // the one shown now (read afresh after the steps above) and the one
        // wanted, by label; disabled ones are skipped.
        let steps = if opened || self.b.toggles(control).await.expanded {
            None
        } else {
            let (now, now_items) = if tried.is_empty() {
                (cache.clone(), items.clone())
            } else {
                self.read_options(control).await
            };
            let enabled: Vec<String> = now_items
                .iter()
                .filter(|id| !now[*id].states.contains(&"disabled"))
                .map(|id| render::menu_norm(&now[id].name))
                .collect();
            let at = |label: &str| enabled.iter().position(|l| *l == render::menu_norm(label));
            semantic::current(&now, control, &now_items)
                .and_then(|cur| at(&now[&cur].name))
                .zip(at(&label))
                .map(|(c, w)| w as i64 - c as i64)
        };
        let sent = |tried: &[String]| {
            if tried.is_empty() {
                "nothing sent".to_string()
            } else {
                format!("sent {}", tried.join(", then "))
            }
        };
        if let Some(steps) = steps.filter(|s| *s != 0) {
            let key = if steps > 0 { "down" } else { "up" };
            match self
                .key_on(t, key, steps.unsigned_abs() as usize, "select it")
                .await
            {
                Ok(how) => {
                    tried.push(how.clone());
                    let (ok, s) = self.option_shown(control, &item, &label, &labels).await;
                    if ok {
                        return Ok(format!("{quoted} selected ({how}; verified)"));
                    }
                    shows = s;
                }
                // Qt's combo boxes take no focus without the pointer:
                // open the list through its action and pick from there.
                Err(e) if e.contains("cannot be focused without the pointer") => {
                    match self.select_in_popup(t, &label).await {
                        Ok(how) => {
                            tried.push(how.clone());
                            let (ok, s) = self.option_shown(control, &item, &label, &labels).await;
                            if ok {
                                return Ok(format!("{quoted} selected ({how}; verified)"));
                            }
                            return Err(format!("{}, but {s} afterwards", sent(&tried)));
                        }
                        Err(e2) if tried.is_empty() => return Err(e2),
                        Err(e2) => {
                            return Err(format!(
                                "{}, but {shows} afterwards; the key fallback: {e2}",
                                sent(&tried)
                            ));
                        }
                    }
                }
                Err(e) if tried.is_empty() => return Err(e),
                Err(e) => {
                    return Err(format!(
                        "{}, but {shows} afterwards; the key fallback: {e}",
                        sent(&tried)
                    ));
                }
            }
        }
        if tried.is_empty() {
            return Err(format!(
                "{open_note}found {quoted}, but no way to select it without the pointer; \
                 {none}: click the control, then click the entry{still_open}"
            ));
        }
        Err(format!(
            "{open_note}{}, but {shows} afterwards{still_open}",
            sent(&tried)
        ))
    }

    /// After `item` was selected in `control`: "; N other entries stay
    /// selected too" when a multi-selection list kept others selected
    /// (a following Delete or Enter would act on all of them), else "".
    async fn also_selected(&self, control: &B::Id, item: &B::Id) -> String {
        let (cache, items) = self.read_options(control).await;
        let others = items
            .iter()
            .filter(|id| *id != item && cache[*id].states.contains(&"selected"))
            .count();
        match others {
            0 => String::new(),
            1 => "; 1 other entry stays selected too".into(),
            n => format!("; {n} other entries stay selected too"),
        }
    }

    /// For a control that lists no entries until opened (a menu button):
    /// open it through its action and wait for a popup menu of its app
    /// to show entries. The action that opened it, and the entries.
    async fn open_options(
        &self,
        t: &Target<B::Id>,
        cache: &mut Cache<B::Id>,
    ) -> R<(String, Vec<B::Id>)> {
        let id = &t.id;
        // Only a control that opens a popup: pressing anything else (OK,
        // Delete, a file's row) would do what it does.
        let (info, now) = tokio::join!(self.b.info(id, 0), self.b.toggles(id));
        if !semantic::may_open(&info.role, &info.actions, now.popup) {
            return Err(format!(
                "it lists no entries ({}): not a combo box, list or menu button; nothing sent",
                info.role
            ));
        }
        if !self.b.may_open_menu(id).await {
            return Err(format!(
                "it lists no entries until opened, and {NO_MENU_OPEN}"
            ));
        }
        let actions = info.actions;
        let idx = semantic::open_action(&actions)
            .ok_or("it lists no entries and has no action to open; nothing sent")?;
        let windows = self.app_windows(&t.app).await?;
        let how = actions[idx].clone();
        let mut mark = self.b.change_mark();
        self.b.do_action(id, idx).await?;
        let start = Instant::now();
        loop {
            let (fresh, items) = self.read_options(id).await;
            let showing: Vec<B::Id> = items.into_iter().filter(|i| fresh[i].showing).collect();
            cache.extend(fresh);
            if !showing.is_empty() {
                return Ok((how, showing));
            }
            let mut popups = Cache::new();
            let mut next = windows.clone();
            for _ in 0..MENU_FETCH_ROUNDS {
                let fetch = search_fetch(0, render::FIND_MAX_SEEN);
                self.b.prefetch_with(&mut popups, next, &fetch).await;
                next = popups
                    .values()
                    .filter(|i| i.showing)
                    .flat_map(|i| i.children.iter())
                    .filter(|c| !popups.contains_key(*c))
                    .cloned()
                    .collect();
                if next.is_empty() || popups.len() >= render::FIND_MAX_SEEN {
                    break;
                }
            }
            let menus: Vec<B::Id> = popups
                .iter()
                .filter(|(_, i)| {
                    i.showing && render::surface_kind(&i.role) == Some(render::Surface::Menu)
                })
                .map(|(id, _)| id.clone())
                .collect();
            let found: Vec<B::Id> = menus
                .iter()
                .flat_map(|m| semantic::options(&popups, m))
                .filter(|i| popups[i].showing)
                .collect();
            cache.extend(popups);
            if !found.is_empty() {
                return Ok((how, found));
            }
            let left = MENU_OPEN_WAIT.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err(format!(
                    "opened it ({how}), but no entries showed within {} ms (it may still be \
                     open: key escape closes it)",
                    MENU_OPEN_WAIT.as_millis()
                ));
            }
            self.b
                .wait_change(&windows, mark, left.min(WAIT_FALLBACK))
                .await;
            mark = self.b.change_mark();
        }
    }
}
