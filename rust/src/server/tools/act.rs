//! `act`: accessibility actions, and the verified check, expand and the like.

use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use crate::backend::{Backend, Info, R, Toggles};
use crate::policy::Tier;
use crate::semantic::Verb;
use crate::server::Server;
use crate::server::args::arg_s;
use crate::server::call::refusal;
use crate::server::gate::GATE;
use crate::server::held::{Held, chord_keys};
use crate::server::locate::Target;
use crate::server::surfaces::OPENER_ROLES;
use crate::server::tools::menu::NO_MENU_OPEN;
use crate::server::waits::{VERIFY_POLL, VERIFY_WAIT};
use crate::{render, semantic};

/// For a verified action on an element not of the kind it needs: Ok(None)
/// when the element still has an action named `action` (it then runs as a
/// plain action), else the error, with nothing sent.
fn not_of_kind<Id>(info: &Info<Id>, action: &str, kind: &str) -> R<Option<String>> {
    let want = semantic::norm(action);
    if info.actions.iter().any(|a| semantic::norm(a) == want) {
        return Ok(None);
    }
    Err(format!(
        "it is not {kind} ({}); nothing sent{}",
        info.role,
        actions_hint(info)
    ))
}

/// The error for a verified action that found no action to run.
fn no_action<Id>(info: &Info<Id>, what: &str) -> String {
    format!(
        "it has no action to {what} it; nothing sent{}",
        actions_hint(info)
    )
}

/// ": its actions are [...]; act with one, or click" (or ": use click").
fn actions_hint<Id>(info: &Info<Id>) -> String {
    let list: Vec<String> = render::shown_actions(info)
        .into_iter()
        .map(render::py_repr)
        .collect();
    if list.is_empty() {
        ": use click".into()
    } else {
        format!(
            ": its actions are [{}]; act with one, or click",
            list.join(", ")
        )
    }
}

/// Roles of a button that opens a menu when it also has an "expand"
/// action (UIA's drop-down and split buttons).
const DROP_DOWN_ROLES: [&str; 3] = ["button", "push button", "split button"];

impl<B: Backend> Server<B> {
    pub(crate) async fn act(&self, a: &Json) -> R<String> {
        let action = arg_s(a, "action", "");
        // Clients that fill every optional field send "": no option.
        let option = match a.get("option") {
            None | Some(Json::Null) => None,
            Some(Json::String(s)) if s.trim().is_empty() => None,
            Some(Json::String(s)) => Some(s.trim().to_string()),
            Some(_) => return Err("option must be the label of the entry to select".into()),
        };
        let verb = match (Verb::parse(&action), option.is_some()) {
            (None, true) if action.is_empty() => Some(Verb::Select),
            (Some(Verb::Select), has) => has.then_some(Verb::Select),
            (v, false) => v,
            (_, true) => {
                return Err(format!(
                    "option goes with action=select, not '{action}'; nothing sent"
                ));
            }
        };
        let t = self.target(a).await?;
        let id = &t.id;
        // Expanding a menu entry opens its submenu: the reply waits for it
        // (`opened_note`).
        let opens = |name: &str| ["expand", "show menu"].contains(&name.to_lowercase().as_str());
        let menu_like =
            render::role_in(&t.role, &OPENER_ROLES) || render::role_in(&t.role, &DROP_DOWN_ROLES);
        if menu_like && (verb == Some(Verb::Expand) || opens(&action)) {
            let _ = GATE.try_with(|g| g.borrow_mut().opener = true);
        }
        // A drop-down button (UIA: a button that expands) opens a menu
        // whatever its action.
        let drop_down = |names: &[String]| {
            render::role_in(&t.role, &DROP_DOWN_ROLES)
                && names.iter().any(|n| n.eq_ignore_ascii_case("expand"))
        };
        if let Some(verb) = verb {
            let done = self.verified(&t, verb, &action, option.as_deref()).await;
            // None: not of the kind, but it has an action of that name.
            if let Some(reply) = done.map_err(|e| t.reply(&e))? {
                let _ = GATE.try_with(|g| g.borrow_mut().verified = true);
                return Ok(t.reply(&reply));
            }
        }
        let names = self.b.actions(id).await;
        if names.is_empty() {
            return Err("element has no actions; try click, or focus + key".into());
        }
        // Chromium lists showContextMenu on every element: never the
        // default. Tree and find do not show it, so an element with nothing
        // else looks plain there; opening its context menu instead (a chat
        // row's Archive / Delete) would surprise.
        let mut idx = names
            .iter()
            .position(|n| !n.eq_ignore_ascii_case("showcontextmenu"))
            .unwrap_or(usize::MAX);
        if action.is_empty() && idx == usize::MAX {
            return Err(
                "element has no default action (only showContextMenu); use click, \
                 or act with action=showContextMenu"
                    .into(),
            );
        }
        if !action.is_empty() {
            let lowered: Vec<String> = names.iter().map(|n| n.to_lowercase()).collect();
            idx = lowered
                .iter()
                .position(|n| *n == action.to_lowercase())
                .ok_or_else(|| {
                    let list: Vec<String> = names.iter().map(|n| render::py_repr(n)).collect();
                    format!("action '{action}' not in [{}]", list.join(", "))
                })?;
        }
        if (render::role_in(&t.role, &OPENER_ROLES) && opens(&names[idx])) || drop_down(&names) {
            let _ = GATE.try_with(|g| g.borrow_mut().opener = true);
        }
        let pre = self.pre_content(Some(id));
        let ok = self.b.do_action(id, idx).await?;
        if ok && !names[idx].eq_ignore_ascii_case("showcontextmenu") {
            self.note_content(pre, id, &t.role, false).await;
        }
        // A window that opened or closed shows in the effect line.
        Ok(t.reply(&format!(
            "{} -> {}",
            names[idx],
            if ok { "ok" } else { "failed" }
        )))
    }

    // ------------------------------------------------- verified actions

    /// `act`'s verified actions: the reply, or Ok(None) when the element is
    /// not of the kind the verb needs (not checkable, not expandable) but
    /// has an action named `action`, which then runs as a plain action.
    /// Nothing is sent when the element already is as asked; a state read
    /// back that contradicts the request is an error saying what was sent.
    pub(crate) async fn verified(
        &self,
        t: &Target<B::Id>,
        verb: Verb,
        action: &str,
        option: Option<&str>,
    ) -> R<Option<String>> {
        match verb {
            Verb::Check | Verb::Uncheck | Verb::Toggle => self.set_checked(t, verb, action).await,
            Verb::Expand => self.set_expanded(t, Some(true), action).await,
            Verb::Collapse => self.set_expanded(t, Some(false), action).await,
            Verb::Select => self
                .select_option(t, option.unwrap_or_default())
                .await
                .map(Some),
            Verb::ScrollTo => self.scroll_to(t).await.map(Some),
        }
    }

    /// Read `id`'s states until `done` holds or `limit` passed; the last
    /// read.
    pub(crate) async fn await_state(
        &self,
        id: &B::Id,
        limit: Duration,
        done: impl Fn(&Toggles) -> bool,
    ) -> Toggles {
        let start = Instant::now();
        let near = std::slice::from_ref(id);
        loop {
            let mark = self.b.change_mark();
            let s = self.b.toggles(id).await;
            let left = limit.saturating_sub(start.elapsed());
            if done(&s) || left.is_zero() {
                return s;
            }
            self.b.wait_change(near, mark, left.min(VERIFY_POLL)).await;
        }
    }

    /// check, uncheck, toggle: idempotent, then verified.
    async fn set_checked(&self, t: &Target<B::Id>, verb: Verb, action: &str) -> R<Option<String>> {
        let id = &t.id;
        let (info, now) = tokio::join!(self.b.info(id, 0), self.b.toggles(id));
        let checkable = now.checkable || semantic::is_check_role(&info.role);
        if !checkable {
            // An action of that name runs as before (Qt's Toggle on an
            // item-view row selects it); toggle flips the expansion only
            // of an element without one.
            let want = semantic::norm(action);
            let named = info.actions.iter().any(|a| semantic::norm(a) == want);
            let expandable =
                now.expandable || now.expanded || semantic::has_expand_action(&info.actions);
            if verb == Verb::Toggle && expandable && !named {
                return self.set_expanded(t, None, action).await;
            }
            return not_of_kind(&info, action, "checkable");
        }
        let want = match verb {
            Verb::Check => true,
            Verb::Uncheck => false,
            _ => !now.checked,
        };
        let word = |on: bool| if on { "checked" } else { "unchecked" };
        if now.checked == want {
            return Ok(Some(format!("already {}; nothing sent", word(want))));
        }
        if !want && semantic::is_radio(&info.role) {
            return Err(
                "a radio button is unchecked by checking another one of its group; nothing sent"
                    .into(),
            );
        }
        if now.disabled {
            return Err("it is disabled; nothing sent".into());
        }
        // Qt's Toggle on a row selects it rather than check it.
        let qt = semantic::is_item_role(&info.role) && self.b.toolkit_of(id).await == "qt";
        let how = match semantic::check_action(&info.role, &info.actions, want, qt) {
            Some(idx) => {
                self.b.do_action(id, idx).await?;
                info.actions[idx].clone()
            }
            // A checkable row or cell: its generic action would select or
            // open it; space on it checks it.
            None if semantic::is_item_role(&info.role) => {
                let what = if want { "check it" } else { "uncheck it" };
                self.key_on(t, "space", 1, what).await?
            }
            None => return Err(no_action(&info, if want { "check" } else { "uncheck" })),
        };
        let name = &how;
        let after = self
            .await_state(id, VERIFY_WAIT, |s| s.checked == want)
            .await;
        if after.checked == want {
            Ok(Some(format!("{name} -> {} (verified)", word(want))))
        } else {
            Err(format!(
                "sent {name}, but it reads {} afterwards",
                word(after.checked)
            ))
        }
    }

    /// expand, collapse (`want`; None: the other way): idempotent, then
    /// verified. An element with no action for it (Qt's tree items) is
    /// focused and sent right or left, where the app's tier allows keys.
    async fn set_expanded(
        &self,
        t: &Target<B::Id>,
        want: Option<bool>,
        action: &str,
    ) -> R<Option<String>> {
        let id = &t.id;
        let (info, now) = tokio::join!(self.b.info(id, 0), self.b.toggles(id));
        if !(now.expandable || now.expanded || semantic::has_expand_action(&info.actions)) {
            return not_of_kind(&info, action, "expandable");
        }
        let want = want.unwrap_or(!now.expanded);
        let word = |on: bool| if on { "expanded" } else { "collapsed" };
        if now.expanded == want {
            return Ok(Some(format!("already {}; nothing sent", word(want))));
        }
        if now.disabled {
            return Err("it is disabled; nothing sent".into());
        }
        if semantic::opens_menu(&info.role) && !self.b.may_open_menu(id).await {
            return Err(NO_MENU_OPEN.into());
        }
        let how = match semantic::expand_action(&info.role, &info.actions, want) {
            Some(idx) => {
                self.b.do_action(id, idx).await?;
                info.actions[idx].clone()
            }
            None => {
                let key = if want { "right" } else { "left" };
                let what = if want { "expand it" } else { "collapse it" };
                self.key_on(t, key, 1, what).await?
            }
        };
        let after = self
            .await_state(id, VERIFY_WAIT, |s| s.expanded == want)
            .await;
        if after.expanded == want {
            Ok(Some(format!("{how} -> {} (verified)", word(want))))
        } else {
            Err(format!(
                "sent {how}, but it reads {} afterwards",
                word(after.expanded)
            ))
        }
    }

    /// The keyboard fallback for what an element has no action for: focus
    /// `t` without the pointer, then press `combo` `times` times. Needs the
    /// full tier (keys) in its app; refused, with nothing sent, when the
    /// focus cannot be moved there or its window is not in front. The
    /// reply says what was done.
    pub(crate) async fn key_on(
        &self,
        t: &Target<B::Id>,
        combo: &str,
        times: usize,
        what: &str,
    ) -> R<String> {
        self.keys_permitted(t, combo, what).await?;
        let Some(method) = self.b.try_focus(&t.id).await? else {
            return Err(format!(
                "there is no action to {what}, and it cannot be focused without the \
                 pointer; nothing sent: click it, then key {combo}"
            ));
        };
        // Keys go to the focused element of the window in front.
        match self.b.focused().await {
            Some(f) if f.id == t.id => {}
            _ => {
                return Err(format!(
                    "focused it ({method}) to {what}, but its window is not in front; no key \
                     sent: pass window=…"
                ));
            }
        }
        for i in 0..times {
            // The user may take over between presses.
            if i > 0 {
                self.gate(true)
                    .await
                    .map_err(|e| format!("{e} after {i} of {times} presses of {combo}"))?;
            }
            self.b.press_combo(combo).await?;
        }
        let times = if times > 1 {
            format!(" x{times}")
        } else {
            String::new()
        };
        Ok(format!("focus ({method}) + key {combo}{times}"))
    }

    /// Whether the key fallback may press `combo` for `t`'s app: the full
    /// tier, its confirmation, and the key not held already.
    pub(crate) async fn keys_permitted(&self, t: &Target<B::Id>, combo: &str, what: &str) -> R<()> {
        let policy = self.policy();
        let tier = policy.tier(&t.app).unwrap_or(Tier::View);
        if tier < Tier::Full {
            return Err(refusal(format!(
                "there is no action to {what}, and the fallback, key {combo}, needs the \
                 full tier ('{}' has {tier}); nothing sent",
                t.app
            )));
        }
        // One confirmation covers the whole call: the act call's own
        // (by elicitation, or its confirm: true) covers its keys too.
        let (confirmed, confirm_arg) = GATE
            .try_with(|g| {
                let g = g.borrow();
                (g.confirmed, g.args.get("confirm").cloned())
            })
            .unwrap_or((false, None));
        if !confirmed && policy.needs_confirm("key", Some(&t.app)) {
            let mut args = json!({"combo": combo});
            if let Some(c) = confirm_arg {
                args["confirm"] = c;
            }
            self.confirm("key", Some(&t.app), &args).await?;
        }
        // A held key stays down: pressing it again would release it.
        if chord_keys(combo)
            .iter()
            .any(|k| self.is_held(&Held::Key(k.clone())))
        {
            return Err(format!(
                "there is no action to {what}, and the fallback, key {combo}, is held already \
                 (hold with down=false releases it); nothing sent"
            ));
        }
        Ok(())
    }
}
