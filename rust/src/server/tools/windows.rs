//! `windows`.

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::arg_s;
use crate::server::window_geo::{describe_window, desktops_line};

impl<B: Backend> Server<B> {
    pub(crate) async fn windows(&self, a: &Json) -> R<String> {
        let query = arg_s(a, "query", "");
        let allowed = self.allowed();
        let layout = self.b.layout(&query, &allowed).await;
        let mut lines: Vec<String> = layout
            .screens
            .iter()
            .map(|s| {
                format!(
                    "screen {}: at ({},{}) {}x{}, scale {}",
                    s.name, s.x, s.y, s.width, s.height, s.scale
                )
            })
            .collect();
        if !layout.desktops.is_empty() {
            lines.push(desktops_line(&layout.desktops));
        }
        let list = layout.windows?;
        if list.is_empty() {
            lines.push(if query.is_empty() {
                "no windows of allowed apps".into()
            } else {
                format!("no window of an allowed app matches '{query}'")
            });
        }
        lines.extend(list.iter().map(describe_window));
        Ok(lines.join("\n"))
    }
}
