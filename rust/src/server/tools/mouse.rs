//! `mouse`: clicks at screen or screenshot coordinates.

use serde_json::Value as Json;

use crate::backend::{Backend, Focused, R};
use crate::server::Server;
use crate::server::args::{arg_i, arg_s, req_i};
use crate::server::call::note_step_element;
use crate::server::held::{modifiers_arg, with_modifiers_note};
use crate::{render, trace};

/// How many ancestors of a pixel click's element are asked whether one
/// clicks them (a link holds a heading, a span, an image).
const CLICK_ANCESTORS: usize = 6;

impl<B: Backend> Server<B> {
    pub(crate) async fn mouse(&self, a: &Json) -> R<String> {
        let (x, y) = match (a.get("image_x"), a.get("image_y")) {
            (Some(_), Some(_)) => {
                let map = self.shot_map("image_x/image_y need").await?;
                map.to_screen(req_i(a, "image_x")?, req_i(a, "image_y")?)
            }
            _ => (req_i(a, "x")?, req_i(a, "y")?),
        };
        let button = arg_s(a, "button", "left");
        let clicks = arg_i(a, "clicks", 1).clamp(0, 3);
        let mods = modifiers_arg(a)?;
        if clicks > 0 {
            self.check_button_free(&button)?;
        }
        let app = self.require_input_front().await?;
        // The element under the pointer, read before the input changes
        // the page: the reply names it, and a left click on something one
        // clicks (a link, a button, or inside one) waits for the page as a
        // click by id does; one on text, a double or triple click does not.
        let waits = button == "left" && clicks == 1 && mods.is_empty();
        let hit = async {
            let hit = trace::time("element_at", self.b.element_at(x, y)).await;
            let role = match &hit {
                Some(h) if waits => self.clicked_role(&h.id, &h.info.role).await,
                _ => None,
            };
            hit.map(|h| (h, role))
        };
        let (guard, hit) = tokio::join!(self.guard_point(x, y), hit);
        guard?;
        let hit = hit.filter(|(h, _)| self.is_allowed(&h.app));
        let pre = self.pre_content(hit.as_ref().map(|(h, _)| &h.id));
        self.with_modifiers(
            &mods,
            self.b.pointer(x, y, &button, clicks, arg_i(a, "scroll", 0)),
        )
        .await?;
        let on = match hit {
            Some((Focused { id, info, app: of }, role)) => {
                if let Some(role) = role {
                    self.note_content(pre, &id, &role, false).await;
                }
                let rid = self.add_ref(&id, &info, &of.to_lowercase()).await;
                note_step_element(rid, false);
                let at = if clicks > 0 { "on" } else { "over" };
                format!(" {at} {}", render::describe(&info, rid))
            }
            None => String::new(),
        };
        let m = with_modifiers_note(&mods);
        Ok(format!("pointer at ({x},{y}) in {app}{on}{m}"))
    }

    /// The role of what a click on `id` (of role `role`) operates: it, or
    /// the nearest of a few ancestors one clicks (a link around a heading);
    /// None for text, images and other parts of a page.
    async fn clicked_role(&self, id: &B::Id, role: &str) -> Option<String> {
        let (mut cur, mut role) = (id.clone(), role.to_string());
        for _ in 0..CLICK_ANCESTORS {
            if render::INTERACTIVE_ROLES.contains(&role.as_str()) {
                return Some(role);
            }
            if render::DOCUMENT_ROLES.contains(&role.as_str())
                || matches!(role.as_str(), "frame" | "window")
            {
                return None;
            }
            cur = self.b.parent(&cur).await?;
            role = self.b.identity(&cur).await.0;
        }
        None
    }
}
