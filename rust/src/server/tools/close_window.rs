//! `close_window`.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::req_s;
use crate::server::call::refusal;
use crate::server::gate::GATE;
use crate::server::window_geo::same_id;
use crate::{backend, render, selfguard};

/// How long close_window waits for the window to go before saying it is
/// still open (an app asking to save changes keeps it).
const CLOSE_SETTLE: Duration = Duration::from_millis(1500);

impl<B: Backend> Server<B> {
    pub(crate) async fn close_window(&self, a: &Json) -> R<String> {
        let query = req_s(a, "query")?;
        if query.trim().is_empty() {
            return Err("pass the title (or app name) of the window to close as `query`".into());
        }
        let allowed = self.allowed();
        // Exactly one window, named in the confirmation and the reply.
        let list = self.b.windows(&query, &allowed).await?;
        let [w] = list.as_slice() else {
            return Err(backend::not_one_window(&query, &list));
        };
        // Always confirmed, not only on the allowlist's confirm list:
        // unsaved work may go with it.
        let app = self.window_app(w).await;
        self.permit(&app).await?;
        if let Some(me) = self.guarded_client().await
            && me.ancestor(w.pid).is_some()
        {
            let view = self.b.term_view(w.pid, Some(&w.title), me).await;
            if let Some(own) = me.close_owner(w.pid, &view) {
                return Err(refusal(selfguard::close_refusal(
                    &own,
                    &w.title,
                    &self.allow_file_text(),
                )));
            }
        }
        if !GATE.try_with(|g| g.borrow().confirmed).unwrap_or(false) {
            self.confirm("close_window", Some(&app), a).await?;
        }
        let closed = self.b.close_window(&query, &allowed).await?;
        let start = Instant::now();
        let gone = loop {
            tokio::time::sleep(Duration::from_millis(100)).await;
            let open = self
                .b
                .windows(&closed.title, &allowed)
                .await
                .unwrap_or_default()
                .iter()
                .any(|n| {
                    n.app == closed.app
                        && n.pid == closed.pid
                        && n.title == closed.title
                        && same_id(n, &closed)
                });
            if !open || start.elapsed() >= CLOSE_SETTLE {
                break !open;
            }
        };
        let what = format!("{} [{}]", render::py_repr(&closed.title), closed.app);
        if gone {
            return Ok(format!("closed {what}"));
        }
        // The app's dialogs (a save prompt), with their buttons' ids.
        let named = self.b.names_surfaces();
        let windows = match named {
            true => self
                .b
                .app_windows(&app.to_lowercase())
                .await
                .unwrap_or_default(),
            false => self.b.dialogs_of(&closed).await,
        };
        let shown = self
            .surfaces_as(windows, false, Some(&app.to_lowercase()), &[], !named)
            .await;
        Ok(if shown.is_empty() {
            format!(
                "asked {what} to close; it is still open, probably asking whether to save \
                 changes (see apps, then find/act on its dialog)"
            )
        } else {
            format!(
                "asked {what} to close; it is still open, showing {}",
                shown.join("; ")
            )
        })
    }
}
