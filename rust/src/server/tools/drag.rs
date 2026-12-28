//! `drag`.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::{arg_b, arg_s, req_i};
use crate::server::held::Held;

/// Intermediate pointer moves in a drag, so apps see motion, not a jump.
pub(crate) const DRAG_STEPS: i64 = 12;

const DRAG_STEP_GAP: Duration = Duration::from_millis(12);

/// One end of a drag before the element (if any) is measured.
enum DragEnd<Id> {
    Element(Id),
    Point((i64, i64)),
}

impl<B: Backend> Server<B> {
    /// One end of a drag: `<end>_id` (an element, resolved), else
    /// `<end>_x`/`<end>_y`, as screenshot pixels when `image` is true.
    async fn drag_end(&self, a: &Json, end: &str) -> R<DragEnd<B::Id>> {
        if let Some(rid) = a.get(format!("{end}_id")).and_then(Json::as_i64) {
            let (id, app) = self.resolve_with_app(rid).await?;
            self.permit(&app).await?;
            self.guard_element(&id).await?;
            return Ok(DragEnd::Element(id));
        }
        let (x, y) = (
            req_i(a, &format!("{end}_x"))?,
            req_i(a, &format!("{end}_y"))?,
        );
        if arg_b(a, "image", false) {
            let map = self.shot_map("image=true needs").await?;
            return Ok(DragEnd::Point(map.to_screen(x, y)));
        }
        Ok(DragEnd::Point((x, y)))
    }

    /// Both ends of a drag in screen coordinates. The active-window check,
    /// both ends and their element centres are looked up together (the
    /// backend reads the window origin once); errors are reported in the
    /// order they would come one by one: active window, `from`, `to`.
    async fn drag_points(&self, a: &Json) -> R<(String, (i64, i64), (i64, i64))> {
        let (app, from, to) = tokio::join!(
            self.require_input_front(),
            self.drag_end(a, "from"),
            self.drag_end(a, "to")
        );
        let app = app?;
        let ids: Vec<B::Id> = [&from, &to]
            .into_iter()
            .filter_map(|e| match e {
                Ok(DragEnd::Element(id)) => Some(id.clone()),
                _ => None,
            })
            .collect();
        let mut named = Vec::new();
        if !ids.is_empty() {
            for (id, c) in ids.iter().zip(self.b.element_centers(&ids).await) {
                named.push(self.name_window(id, c).await);
            }
        }
        for end in [&from, &to] {
            if let Ok(DragEnd::Point((x, y))) = end {
                self.guard_point(*x, *y).await?;
            }
        }
        let mut centers = named.into_iter();
        let mut point = |end: R<DragEnd<B::Id>>| -> R<(i64, i64)> {
            match end? {
                DragEnd::Point(p) => Ok(p),
                DragEnd::Element(_) => {
                    let (x, y) = centers.next().ok_or("element centre missing")??;
                    Ok((x as i64, y as i64))
                }
            }
        };
        let from = point(from)?;
        let to = point(to)?;
        Ok((app, from, to))
    }

    pub(crate) async fn drag(&self, a: &Json) -> R<String> {
        let button = arg_s(a, "button", "left");
        self.check_button_free(&button)?;
        let (app, (x0, y0), (x1, y1)) = self.drag_points(a).await?;
        self.b.move_pointer(x0, y0).await?;
        // Recorded as held while it is down: a cancelled drag releases it.
        let held = Held::Button(button.clone());
        self.press_held(&held).await?;
        let mut moved = Ok(());
        for i in 1..=DRAG_STEPS {
            let x = x0 + (x1 - x0) * i / DRAG_STEPS;
            let y = y0 + (y1 - y0) * i / DRAG_STEPS;
            // The user took over (or pressed the stop shortcut): let go.
            moved = self.gate(true).await.map_err(|e| {
                format!(
                    "{e} after {} of {DRAG_STEPS} moves from ({x0},{y0}); the button was released",
                    i - 1
                )
            });
            if moved.is_err() {
                break;
            }
            moved = self.b.move_pointer(x, y).await;
            if moved.is_err() {
                break;
            }
            tokio::time::sleep(DRAG_STEP_GAP).await;
        }
        // Never leave the button held, whatever happened on the way.
        let released = self.release_held(&held).await;
        moved?;
        released?;
        Ok(format!(
            "dragged {button} from ({x0},{y0}) to ({x1},{y1}) in {app}"
        ))
    }
}
