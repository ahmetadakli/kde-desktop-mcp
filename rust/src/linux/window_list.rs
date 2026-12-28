//! Windows and which one is active.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Activated, Backend, R, WindowGeo};
use crate::linux::atspi::Obj;
use crate::linux::backend_impl::ACTIVATE_WAIT;
use crate::linux::{Compositor, LinuxBackend, atspi, hyprland, kwin, terminals};

impl LinuxBackend {
    /// (app name, window title) of the first AT-SPI window with the
    /// ACTIVE state.
    pub(super) async fn a11y_active_window(&self) -> Option<(String, String)> {
        for (_, name, windows) in self.a11y.apps_with_windows().await {
            for w in windows {
                if self.a11y.has_state(&w, atspi::ACTIVE).await {
                    return Some((name, self.a11y.identity(&w).await.1));
                }
            }
        }
        None
    }

    pub(super) async fn active_caption(&self) -> Option<String> {
        let w = match &self.comp {
            Compositor::Kde(kwin) => kwin.active_parent().await.ok().flatten()?,
            Compositor::Hyprland(h) => h.active_window().await.ok().flatten()?,
        };
        w.get("caption")
            .or(w.get("title"))
            .and_then(Json::as_str)
            .map(str::to_string)
    }

    /// Every window of an allowed app, without terminals (launch's poll).
    pub(super) async fn all_windows(&self, allowed: &[String]) -> R<Vec<WindowGeo>> {
        self.windows_quick("", allowed).await
    }

    /// Whether the window holding `id` (its nearest frame, window or
    /// dialog ancestor) is ACTIVE.
    pub(super) async fn frame_active(&self, id: &Obj) -> bool {
        match self.a11y.frame_of(id).await {
            Some(f) => self.a11y.has_state(&f, atspi::ACTIVE).await,
            None => false,
        }
    }

    /// After KWin raised the window `raised`: wait until the toolkit
    /// reports it ACTIVE, reading only the windows of the AT-SPI apps of its
    /// process (`apps` is the scan the allowlist was built from). None when
    /// no AT-SPI app has that pid (no accessibility, or a sandbox proxy owns
    /// its bus) or the wait ran out.
    pub(super) async fn kde_wait_active(
        &self,
        raised: &kwin::Raised,
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
    ) -> Option<Activated> {
        let mine: Vec<(&Obj, &str, &Obj)> = apps
            .iter()
            .filter(|(pid, ..)| *pid == Some(raised.pid))
            .flat_map(|(_, app, name, ws)| ws.iter().map(move |w| (app, name.as_str(), w)))
            .collect();
        if mine.is_empty() {
            return None;
        }
        let a11y = &self.a11y;
        let start = std::time::Instant::now();
        loop {
            let seen = futures_util::future::join_all(mine.iter().map(|(_, _, w)| async move {
                let (name, st) = tokio::join!(a11y.name(w), a11y.states(w));
                (name, atspi::has(st.unwrap_or(0), atspi::ACTIVE))
            }))
            .await;
            if let Some(i) = active_index(&raised.caption, &seen) {
                let (app, name, _) = mine[i];
                a11y.note_active_bus(app.bus.clone());
                return Some(Activated {
                    app: name.to_string(),
                    title: seen[i].0.trim().to_string(),
                });
            }
            if start.elapsed() >= ACTIVATE_WAIT {
                crate::trace::note("activation: no window of its app reported ACTIVE in time");
                return None;
            }
            // A round reads only this app's windows: cheap enough to look often.
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    }

    pub(super) async fn kde_frame_active(&self, caption: &str) -> bool {
        let want = hyprland::norm(caption);
        let a11y = &self.a11y;
        for (_, _, windows) in a11y.apps_with_windows().await {
            for w in windows {
                let (name, active) = tokio::join!(a11y.name(&w), a11y.has_state(&w, atspi::ACTIVE));
                if active && hyprland::norm(&name) == want {
                    return true;
                }
            }
        }
        false
    }
}

/// Fill in the terminals of each window from /proc (off the event loop);
/// no scan without windows.
pub(super) async fn with_terminals(list: &mut [WindowGeo]) {
    if list.is_empty() {
        return;
    }
    let pids: Vec<u32> = list.iter().map(|w| w.pid).collect();
    let found = tokio::task::spawn_blocking(move || {
        let stats = terminals::read_stats();
        pids.into_iter()
            .map(|pid| terminals::terminals_of(pid, &stats, terminals::describe))
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    for (w, t) in list.iter_mut().zip(found) {
        w.terminals = t;
    }
}

/// Which of the windows read after raising one (title, ACTIVE) is the
/// raised one in front: an ACTIVE one titled like KWin's `caption`, or the
/// app's only window once ACTIVE. With several windows a title is needed:
/// the one that was in front may still report ACTIVE for a moment.
pub(super) fn active_index(caption: &str, seen: &[(String, bool)]) -> Option<usize> {
    let want = hyprland::norm(caption);
    seen.iter()
        .position(|(name, active)| *active && hyprland::norm(name) == want)
        .or_else(|| (seen.len() == 1 && seen[0].1).then_some(0))
}

/// Whether the compositor's caption of a window and its AT-SPI title name
/// the same window (KWin may add " — App" after the title).
pub(super) fn same_caption(caption: &str, title: &str) -> bool {
    let (c, t) = (caption.trim(), title.trim());
    !t.is_empty() && (c == t || c.starts_with(&format!("{t} ")))
}
