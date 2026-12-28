//! `click`, and the point an element is clicked at.

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::{arg_i, arg_s};
use crate::server::gate::GATE;
use crate::server::held::{modifiers_arg, with_modifiers_note};
use crate::server::locate::Target;
use crate::server::surfaces::OPENER_ROLES;
use crate::{backend, render, trace};

impl<B: Backend> Server<B> {
    pub(crate) async fn click(&self, a: &Json) -> R<String> {
        let button = arg_s(a, "button", "left");
        let clicks = arg_i(a, "clicks", 1).clamp(0, 3);
        let mods = modifiers_arg(a)?;
        if clicks > 0 {
            self.check_button_free(&button)?;
        }
        let (t, (x, y)) = self.target_center(a).await?;
        if clicks > 0 && render::role_in(&t.role, &OPENER_ROLES) {
            let _ = GATE.try_with(|g| g.borrow_mut().opener = true);
        }
        let pre = self.pre_content(Some(&t.id));
        self.with_modifiers(
            &mods,
            self.b.pointer(x as i64, y as i64, &button, clicks, 0),
        )
        .await?;
        // A plain left click: with modifiers it opens a new tab or selects.
        if button == "left" && clicks > 0 && mods.is_empty() {
            self.note_content(pre, &t.id, &t.role, false).await;
        }
        let m = with_modifiers_note(&mods);
        Ok(t.reply(&format!("clicked {button} x{clicks} at {x},{y}{m}")))
    }

    /// Centre of `id` for a pointer tool, once the active window is checked
    /// to be an allowed app's. Both lookups are reads and independent, so
    /// they run together; the allowlist error still comes first.
    pub(crate) async fn active_center(&self, id: &B::Id) -> R<(i32, i32)> {
        let (active, center) = tokio::join!(self.require_input_front(), self.b.element_center(id));
        active?;
        self.name_window(id, center).await
    }

    /// `center` of `id`, its NOT_ACTIVE error naming the element's window
    /// when the backend did not: the agent passes that title as `window`
    /// (its usual miss is a hit in another window of the app, such as a
    /// private browser window behind).
    pub(crate) async fn name_window(&self, id: &B::Id, center: R<(i32, i32)>) -> R<(i32, i32)> {
        match center {
            Err(e) if e == backend::NOT_ACTIVE => Err(match self.b.window_title(id).await {
                Some(title) => backend::not_active(&title),
                None => e,
            }),
            other => other,
        }
    }

    /// The element a pointer tool names and its centre, once the active
    /// window is checked to be an allowed app's. The active-window check
    /// runs alongside finding and measuring the element (all reads); errors
    /// keep the order of doing it step by step: the target, the active
    /// window, then the centre.
    pub(crate) async fn target_center(&self, a: &Json) -> R<(Target<B::Id>, (i32, i32))> {
        let (active, found) = tokio::join!(
            trace::time("require_input_front", self.require_input_front()),
            async {
                let target = self.target_and_center(a, true, true);
                let (t, center) = trace::time("target", target).await?;
                let center = match center {
                    Some(c) => c,
                    None => trace::time("element_center", self.b.element_center(&t.id)).await,
                };
                Ok::<_, String>((t, center))
            }
        );
        let (t, center) = found?;
        active?;
        let center = self.name_window(&t.id, center).await?;
        Ok((t, center))
    }
}
