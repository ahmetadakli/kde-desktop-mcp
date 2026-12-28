//! `cursor_position`.

use crate::backend::{Backend, R};
use crate::server::Server;

impl<B: Backend> Server<B> {
    pub(crate) async fn cursor_position(&self) -> R<String> {
        let (x, y) = self.b.cursor_position().await?;
        Ok(format!("cursor at ({x},{y})"))
    }
}
