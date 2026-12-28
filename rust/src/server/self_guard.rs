//! Keeping input away from the client that runs this server: its terminal tab
//! and its own window (what a terminal shows: `crate::selfguard`).

use serde_json::Value as Json;

use crate::backend::{Backend, R, WindowGeo};
use crate::policy::Tier;
use crate::server::Server;
use crate::server::call::refusal;
use crate::server::gate::GATE;
use crate::{backend, policy, selfguard};

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ self-client guard

    /// The client running this server (`selfguard`), read once; None when
    /// the guard is off (`self-client: allow`) or no client was found.
    pub(crate) async fn guarded_client(&self) -> Option<&selfguard::SelfClient> {
        if self.policy().self_client {
            return None;
        }
        let me = self
            .self_client
            .get_or_init(|| async { self.b.self_client().await })
            .await;
        (!me.is_empty()).then_some(me)
    }

    pub(crate) fn allow_file_text(&self) -> String {
        self.allow_file.display().to_string()
    }

    /// Refuse input to the window in front when it is the agent's own: its
    /// terminal tab, or the window of the client running this server.
    /// Asks the backend for terminals only when the window in front
    /// belongs to one of the client's processes.
    pub(crate) async fn guard_front(&self) -> R<()> {
        let Some(me) = self.guarded_client().await else {
            return Ok(());
        };
        let Some(pid) = self.b.active_pid().await else {
            return Ok(());
        };
        if !me.may_own(pid) {
            return Ok(());
        }
        let view = self.b.term_view(pid, None, me).await;
        match me.front_owner(pid, &view) {
            None => Ok(()),
            Some(own) => {
                let title = self.active_title().await.unwrap_or_default();
                Err(refusal(selfguard::refusal(
                    &own,
                    &title,
                    &self.allow_file_text(),
                )))
            }
        }
    }

    /// Refuse a tool that acts on element `id` (click tier and up) when the
    /// element belongs to the agent's own client (Claude Desktop's own
    /// buttons). A terminal's own elements (its tabs) stay usable, but not
    /// its entries that send input into the agent's terminal (Paste).
    pub(crate) async fn guard_element(&self, id: &B::Id) -> R<()> {
        let (tool, args) = GATE
            .try_with(|g| {
                let g = g.borrow();
                (g.tool.clone(), g.args.clone())
            })
            .unwrap_or_else(|_| (String::new(), Json::Null));
        if policy::needed_tier(&tool, &args) < Tier::Click || tool == "move_window" {
            return Ok(());
        }
        let Some(me) = self.guarded_client().await else {
            return Ok(());
        };
        let Some(pid) = self.b.element_pid(id).await else {
            return Ok(());
        };
        if !me.may_own(pid) {
            return Ok(());
        }
        let view = self.b.term_view(pid, Some(""), me).await;
        let name = if view.ptys.is_empty() {
            String::new()
        } else {
            self.b.identity(id).await.1
        };
        match me.element_owner(pid, &view, &name) {
            None => Ok(()),
            Some(own) => Err(refusal(selfguard::element_refusal(
                &own,
                &self.allow_file_text(),
            ))),
        }
    }

    /// Refuse pointer input at screen point (`x`, `y`) outside the window
    /// in front, over a window of the agent's own (its terminal tab
    /// beside the browser in front): the press would land there, past
    /// `guard_front`. Windows are listed with the client's processes
    /// added to the allowlist, so a terminal not on it is seen too. A
    /// point inside the window in front, or a list that cannot be read,
    /// passes.
    pub(crate) async fn guard_point(&self, x: i64, y: i64) -> R<()> {
        let Some(me) = self.guarded_client().await else {
            return Ok(());
        };
        let mut names = self.allowed();
        names.extend(me.chain.iter().map(|p| p.name.clone()));
        // Under a daemon, the terminals showing its clients too.
        for t in self.b.client_tabs(me).await {
            names.push(t.terminal.name);
        }
        let Ok(list) = self.b.windows_quick("", &names).await else {
            return Ok(());
        };
        let (px, py) = (x as f64, y as f64);
        let over = |w: &&WindowGeo| {
            !w.minimized
                && w.width > 0.0
                && w.height > 0.0
                && (w.x..w.x + w.width).contains(&px)
                && (w.y..w.y + w.height).contains(&py)
        };
        if list.iter().filter(over).any(|w| w.active) {
            return Ok(());
        }
        for w in list.iter().filter(over) {
            if !me.may_own(w.pid) {
                continue;
            }
            let view = self.b.term_view(w.pid, Some(&w.title), me).await;
            if let Some(own) = me.front_owner(w.pid, &view) {
                return Err(refusal(selfguard::point_refusal(
                    &own,
                    (x, y),
                    &w.title,
                    &self.allow_file_text(),
                )));
            }
        }
        Ok(())
    }

    /// Whether `w` is the agent's own window: what input to it in front
    /// would reach (`SelfClient::front_owner`).
    async fn is_own_window(&self, me: &selfguard::SelfClient, w: &WindowGeo) -> bool {
        if !me.may_own(w.pid) {
            return false;
        }
        let view = self.b.term_view(w.pid, Some(&w.title), me).await;
        me.front_owner(w.pid, &view).is_some()
    }

    /// Of the windows in `list` that match `query` best (`window_rank`),
    /// the title of one that is not the agent's own, when one of them is
    /// (a second Konsole window rather than the agent's tab); None to keep
    /// the usual pick.
    pub(crate) async fn other_than_own(&self, query: &str, list: &[WindowGeo]) -> Option<String> {
        let me = self.guarded_client().await?;
        if !list.iter().any(|w| me.may_own(w.pid)) {
            return None;
        }
        let ranked: Vec<(u8, &WindowGeo)> = list
            .iter()
            .filter_map(|w| backend::window_rank(query, &w.title, &[&w.app]).map(|r| (r, w)))
            .collect();
        let best = ranked.iter().map(|(r, _)| *r).min()?;
        let (mut own, mut other) = (false, None);
        for (_, w) in ranked.iter().filter(|(r, _)| *r == best) {
            if self.is_own_window(me, w).await {
                own = true;
            } else if other.is_none() {
                other = Some(w.title.clone());
            }
        }
        if own { other } else { None }
    }
}
