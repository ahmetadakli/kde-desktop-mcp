//! Matching Hyprland's windows to accessible ones.

use std::collections::HashMap;

use serde_json::Value as Json;

use crate::backend::{Activated, NO_AREA, NOT_ACTIVE, R};
use crate::linux::atspi::Obj;
use crate::linux::geometry::zero_size;
use crate::linux::hyprland::Hypr;
use crate::linux::{LinuxBackend, atspi, hyprland};

impl LinuxBackend {
    /// What `activate_window` reports for the Hyprland client it focused:
    /// the AT-SPI app of its process and the title of its AT-SPI window, as
    /// `list_apps` matches them (the only window, else by title), so the
    /// title compares equal to `list_apps`' later; the client's own class
    /// and title when no AT-SPI app or window matches.
    pub(super) async fn hypr_activated(
        &self,
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
        names: &HashMap<i64, String>,
        client: &Json,
    ) -> Activated {
        let pid = client["pid"].as_i64();
        let title = client["title"].as_str().unwrap_or("");
        let want = hyprland::norm(title);
        for (p, _, name, windows) in apps {
            if p.map(i64::from) != pid || windows.is_empty() {
                continue;
            }
            let titles =
                futures_util::future::join_all(windows.iter().map(|w| self.a11y.name(w))).await;
            let found = if titles.len() == 1 {
                titles.into_iter().next()
            } else {
                titles.into_iter().find(|t| hyprland::norm(t) == want)
            };
            if let Some(t) = found {
                return Activated {
                    app: name.clone(),
                    title: t.trim().to_string(),
                };
            }
        }
        Activated {
            app: Self::client_app_name(names, client),
            title: title.trim().to_string(),
        }
    }

    /// Screen centre of `id` when its window is `active` (Hyprland's
    /// `activewindow`). Wayland clients report extents relative to their
    /// window, which Hyprland places at `at`: the client area, without
    /// borders. Toolkits that draw their own shadow and count it in the
    /// window extents (GTK3) come out off by the shadow's width.
    /// An element without an area says so whether its window is active
    /// or not.
    pub(super) async fn hypr_center(&self, active: Option<&Json>, id: &Obj) -> R<(i32, i32)> {
        let a11y = &self.a11y;
        let xwayland = active.is_some_and(|aw| aw["xwayland"].as_bool().unwrap_or(false));
        // X11 clients report real screen coordinates.
        let coords = if xwayland {
            atspi::COORD_SCREEN
        } else {
            atspi::COORD_WINDOW
        };
        let (frame, ext) = tokio::join!(a11y.frame_of(id), a11y.extents(id, coords));
        if zero_size(&ext) {
            return Err(NO_AREA.into());
        }
        let Some(aw) = active else {
            return Err(NOT_ACTIVE.into());
        };
        let Some(frame) = frame else {
            return Err(NOT_ACTIVE.into());
        };
        if !self.same_window(&frame, aw).await {
            return Err(NOT_ACTIVE.into());
        }
        let (x, y, w, h) = ext?;
        let (ox, oy) = if xwayland {
            (0.0, 0.0)
        } else {
            (
                aw["at"][0].as_f64().unwrap_or(0.0),
                aw["at"][1].as_f64().unwrap_or(0.0),
            )
        };
        Ok((
            (ox + x as f64 + w as f64 / 2.0) as i32,
            (oy + y as f64 + h as f64 / 2.0) as i32,
        ))
    }

    pub(super) async fn same_window(&self, frame: &Obj, client: &Json) -> bool {
        let app = Self::app_of(frame);
        if self.pid(&app.bus).await.map(i64::from) != client["pid"].as_i64() {
            return false;
        }
        if self.a11y.children(&app).await.len() <= 1 {
            return true;
        }
        hyprland::norm(&self.a11y.name(frame).await)
            == hyprland::norm(client["title"].as_str().unwrap_or(""))
    }

    /// Hyprland's monitors, and the clients of allowed apps whose title or
    /// class contains `query`, from one batched request. Like KWin's
    /// windows: a client's pid sorted by its AT-SPI app name decides, else
    /// its class.
    pub(super) async fn hypr_clients(
        &self,
        h: &Hypr,
        query: &str,
        allowed: &[String],
    ) -> R<(hyprland::Snapshot, Vec<hyprland::Client>)> {
        let (snap, allow) = tokio::join!(h.snapshot(), self.kwin_allow(allowed));
        let snap = snap?;
        let q = query.to_lowercase();
        let list = hyprland::clients_of(&snap)
            .into_iter()
            .filter(|c| allow.permits(c.geo.pid, &[&c.geo.app, &c.initial_class]) && c.matches(&q))
            .collect();
        Ok((snap, list))
    }
}
