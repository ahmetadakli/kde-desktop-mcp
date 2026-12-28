//! `clipboard_get` and `clipboard_set`.

use serde_json::Value as Json;

use crate::backend::{Backend, Clip, R};
use crate::server::Server;
use crate::server::args::{arg_i, req_s};

impl<B: Backend> Server<B> {
    /// The clipboard's text. Only with an allowed app in front: the
    /// clipboard may hold anything the user copied anywhere.
    pub(crate) async fn clipboard_get(&self, a: &Json) -> R<String> {
        let limit = arg_i(a, "limit", 20000).max(0) as usize;
        self.require_active_allowed().await?;
        Ok(match self.b.clipboard_get(limit).await? {
            Clip::Empty => "(the clipboard is empty)".into(),
            Clip::Secret => {
                "(the clipboard holds a password, marked so by the app that copied it; not read)"
                    .into()
            }
            Clip::Other(types) => format!(
                "(the clipboard holds no text; types: {})",
                types.iter().take(5).cloned().collect::<Vec<_>>().join(", ")
            ),
            Clip::Text { text, truncated } if truncated => {
                format!("{text}\n(cut at {limit} chars)")
            }
            Clip::Text { text, .. } => text,
        })
    }

    pub(crate) async fn clipboard_set(&self, a: &Json) -> R<String> {
        let text = req_s(a, "text")?;
        self.require_active_allowed().await?;
        self.b.clipboard_set(&text).await?;
        Ok(format!("clipboard set to {} chars", text.chars().count()))
    }
}
