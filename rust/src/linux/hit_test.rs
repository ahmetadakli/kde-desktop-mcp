//! The element at a screen point.

use std::time::Duration;

use zbus::zvariant::OwnedObjectPath;

use crate::backend::{Focused, Info};
use crate::linux::apps::APP_ROOT;
use crate::linux::atspi::Obj;
use crate::linux::geometry::{box_holds, may_cover};
use crate::linux::kwin::KWin;
use crate::linux::{LinuxBackend, atspi};

/// Longest `element_at` takes before giving up (it runs before a pointer
/// input): about 40 levels of a web page's tree read one by one.
pub(super) const HIT_LIMIT: Duration = Duration::from_millis(40);

/// Levels `element_at` descends from the window.
const HIT_DEPTH: usize = 40;

/// How recent `active_app`'s look at the app in front must be for
/// `element_at` to take its answer (the input tool's check just ran it).
const HIT_ACTIVE_AGE: Duration = Duration::from_millis(1000);

impl LinuxBackend {
    /// Whether a top-level window of `app` (an app root) is ACTIVE.
    pub(super) async fn app_active(&self, app: &Obj) -> bool {
        let a11y = &self.a11y;
        let windows = a11y.children(app).await;
        futures_util::future::join_all(windows.iter().map(|w| a11y.states(w)))
            .await
            .into_iter()
            .any(|st| atspi::has(st.unwrap_or(0), atspi::ACTIVE))
    }

    /// `element_at` on KDE: AT-SPI reports boxes in window coordinates, so
    /// the point goes into the active window (KWin's client origin), and
    /// GetAccessibleAtPoint descends from that window's frame. Unsure (no
    /// name): the AT-SPI app in front has no ACTIVE window, a popup of it
    /// shows, another window (of any app: a notification, one kept above)
    /// covers the point, the point is outside the frame, or the element's
    /// box does not hold it.
    /// The deepest element under window point (x, y), from `frame` down.
    async fn descend_at(&self, frame: &Obj, x: i32, y: i32) -> Obj {
        let mut cur = frame.clone();
        for _ in 0..HIT_DEPTH {
            match self
                .a11y
                .accessible_at_point(&cur, x, y, atspi::COORD_WINDOW)
                .await
            {
                Some(c) if c != cur => cur = c,
                _ => break,
            }
        }
        cur
    }

    pub(super) async fn kde_element_at(&self, kwin: &KWin, x: i64, y: i64) -> Option<Focused<Obj>> {
        let a11y = &self.a11y;
        let bus = match a11y.recent_active_bus(HIT_ACTIVE_AGE) {
            Some(bus) => bus,
            None => {
                a11y.active_app().await;
                a11y.recent_active_bus(HIT_ACTIVE_AGE)?
            }
        };
        let app = Obj::new(&bus, OwnedObjectPath::try_from(APP_ROOT).ok()?);
        // The server's own pointer indicator sits over the point it shows.
        let skip: Vec<u32> = self
            .indicator
            .lock()
            .await
            .child
            .as_ref()
            .and_then(|(c, _, _)| c.id())
            .into_iter()
            .collect();
        let (origin, windows) =
            tokio::join!(kwin.active_origin_at(x, y, &skip), a11y.children(&app));
        let ((gx, gy), covered, scale) = origin.ok()?;
        if covered {
            return None;
        }
        let states = futures_util::future::join_all(windows.iter().map(|w| a11y.states(w))).await;
        let mut frame = None;
        let mut others = Vec::new();
        for (w, st) in windows.iter().zip(states) {
            let st = st.unwrap_or(0);
            if atspi::has(st, atspi::ACTIVE) && frame.is_none() {
                frame = Some(w.clone());
            } else if atspi::has(st, atspi::SHOWING) {
                others.push(w);
            }
        }
        let frame = frame?;
        let roles = futures_util::future::join_all(others.iter().map(|w| a11y.role(w))).await;
        if roles.iter().any(|r| may_cover(r)) {
            return None;
        }
        let (wx, wy) = (
            (x as f64 - gx).floor() as i32,
            (y as f64 - gy).floor() as i32,
        );
        if !box_holds(
            a11y.extents(&frame, atspi::COORD_WINDOW).await.ok()?,
            wx,
            wy,
        ) {
            return None;
        }
        // Gecko takes GetAccessibleAtPoint's point in device pixels on a
        // scaled screen while it reports extents in logical ones: when the
        // logical point lands on an element that does not hold it, ask
        // again with the point scaled. The box check below decides.
        let mut cur = self.descend_at(&frame, wx, wy).await;
        if cur != frame
            && (scale - 1.0).abs() > 0.01
            && !matches!(a11y.extents(&cur, atspi::COORD_WINDOW).await, Ok(b) if box_holds(b, wx, wy))
        {
            let (sx, sy) = (
                (wx as f64 * scale).round() as i32,
                (wy as f64 * scale).round() as i32,
            );
            cur = self.descend_at(&frame, sx, sy).await;
        }
        if cur == frame {
            return None;
        }
        let root = Self::app_of(&cur);
        let (ext, (role, name), states, app_name) = tokio::join!(
            a11y.extents(&cur, atspi::COORD_WINDOW),
            a11y.identity(&cur),
            a11y.states(&cur),
            a11y.name(&root)
        );
        let st = states?;
        if !box_holds(ext.ok()?, wx, wy) || !atspi::has(st, atspi::SHOWING) || role.is_empty() {
            return None;
        }
        let info = Info {
            role,
            name,
            states: atspi::state_labels(Some(st)),
            showing: true,
            actions: Vec::new(),
            text: None,
            children: Vec::new(),
            operable: false,
        };
        Some(Focused {
            id: cur,
            info,
            app: app_name,
        })
    }
}
