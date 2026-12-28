//! `focus`.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::waits::wait_for;
use crate::trace;

impl<B: Backend> Server<B> {
    pub(crate) async fn focus(&self, a: &Json) -> R<String> {
        let t = self.target(a).await?;
        let id = &t.id;
        if let Some(method) = trace::time("try_focus", self.b.try_focus(id)).await? {
            return Ok(t.reply(&format!("ok ({method})")));
        }
        let (x, y) = self.active_center(id).await?;
        self.b.pointer(x as i64, y as i64, "left", 1, 0).await?;
        if wait_for(Duration::from_millis(150), || self.b.is_focused(id)).await {
            return Ok(t.reply(&format!("ok (clicked at {x},{y})")));
        }
        Ok(t.reply(&format!(
            "clicked at {x},{y} but element did not report focus"
        )))
    }
}
