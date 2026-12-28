//! `move_window`.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, R, WindowChange};
use crate::server::Server;
use crate::server::args::req_s;
use crate::server::window_geo::{describe_window, desktop_arg, same_id, window_reached};
use crate::{policy, schemas};

/// How long move_window waits for a window to take its new geometry.
const WINDOW_SETTLE: Duration = Duration::from_millis(1000);

impl<B: Backend> Server<B> {
    pub(crate) async fn move_window(&self, a: &Json) -> R<String> {
        let query = req_s(a, "query")?;
        let num = |k: &str| a.get(k).and_then(Json::as_f64);
        let change = WindowChange {
            x: num("x"),
            y: num("y"),
            width: num("width").map(|w| w.max(1.0)),
            height: num("height").map(|h| h.max(1.0)),
            state: a.get("state").and_then(Json::as_str).map(str::to_string),
            desktop: desktop_arg(a)?,
        };
        if let Some(st) = &change.state
            && !schemas::WINDOW_STATES.contains(&st.as_str())
        {
            return Err(format!(
                "state must be maximize, minimize or restore, not '{st}'"
            ));
        }
        if change.state.is_none()
            && change.desktop.is_none()
            && [change.x, change.y, change.width, change.height]
                .iter()
                .all(Option::is_none)
        {
            return Err("pass x/y, width/height, state or desktop".into());
        }
        // The window it will move, for the tier check (and confirmation);
        // only apps with that tier are passed on, so it stays the same one.
        let policy = self.policy();
        let allowed = policy.names();
        if let Ok(list) = self.b.windows(&query, &allowed).await
            && let Some(w) = self.b.window_to_change(&list).and_then(|i| list.get(i))
        {
            self.permit(&self.window_app(w).await).await?;
        }
        let tiered = policy.names_with(policy::needed_tier("move_window", a));
        let mut w = self.b.set_window(&query, &tiered, &change).await?;
        // On Wayland the app applies a new size (and KWin a state) a moment
        // later; wait for it so the reply, and the next call, see the result.
        let start = Instant::now();
        while !window_reached(&w, &change) && start.elapsed() < WINDOW_SETTLE {
            tokio::time::sleep(Duration::from_millis(25)).await;
            let now = self.b.windows(&w.title, &allowed).await?;
            match now.into_iter().find(|n| n.app == w.app && same_id(n, &w)) {
                Some(n) => w = n,
                None => break,
            }
        }
        let note = if window_reached(&w, &change) {
            ""
        } else {
            " (not what was asked: the app may limit its size or position)"
        };
        Ok(format!("now: {}{note}", describe_window(&w)))
    }
}
