//! `pause`.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::waits::wait_ms;

impl<B: Backend> Server<B> {
    pub(crate) async fn pause(&self, a: &Json) -> R<String> {
        let (ms, note) = wait_ms(a, "ms", 1000);
        tokio::time::sleep(Duration::from_millis(ms)).await;
        Ok(format!("paused {ms} ms{note}"))
    }
}
