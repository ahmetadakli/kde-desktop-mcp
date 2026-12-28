//! Requests the server sends to the MCP client (elicitation), and their replies.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::{Value as Json, json};

use crate::backend::{Backend, R};
use crate::server::Server;

/// The server's side of requests it sends the client. `run_loop` sets `out`
/// and hands responses to `pending`; `initialize` notes what the client can
/// do.
#[derive(Default)]
pub(crate) struct ClientLink {
    /// The client declared `elicitation` in initialize: it can ask the user.
    pub(crate) elicitation: bool,
    pub(crate) out: Option<tokio::sync::mpsc::UnboundedSender<Json>>,
    /// Requests waiting for their response, by id (its JSON text).
    pub(crate) pending: HashMap<String, tokio::sync::oneshot::Sender<Json>>,
    pub(crate) next: u64,
}

impl<B: Backend> Server<B> {
    /// Send the client a request and wait up to `limit` for its response
    /// (its `result`). Other messages keep flowing meanwhile: `run_loop`
    /// hands the response over through `ClientLink::pending`.
    pub(crate) async fn request(&self, method: &str, params: Json, limit: Duration) -> R<Json> {
        let (key, rx) = {
            let mut link = self.link.borrow_mut();
            let out = link.out.clone().ok_or("the client connection is closed")?;
            link.next += 1;
            let id = json!(format!("desktop-mcp-{}", link.next));
            let (tx, rx) = tokio::sync::oneshot::channel();
            link.pending.insert(id.to_string(), tx);
            out.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }))
                .map_err(|_| "the client connection is closed")?;
            (id.to_string(), rx)
        };
        // Forget the request however this ends (answer, timeout, the call
        // cancelled while waiting).
        struct Forget<'a>(&'a std::cell::RefCell<ClientLink>, String);
        impl Drop for Forget<'_> {
            fn drop(&mut self) {
                self.0.borrow_mut().pending.remove(&self.1);
            }
        }
        let _forget = Forget(&self.link, key);
        let reply = match tokio::time::timeout(limit, rx).await {
            Err(_) => return Err(format!("no answer within {} s", limit.as_secs())),
            Ok(Err(_)) => return Err("the client connection closed before it answered".into()),
            Ok(Ok(reply)) => reply,
        };
        match reply.get("error") {
            Some(e) => Err(format!(
                "the client answered with an error: {}",
                e["message"].as_str().unwrap_or("unknown")
            )),
            None => Ok(reply["result"].clone()),
        }
    }

    /// A response from the client to one of `request`'s requests.
    pub(crate) fn deliver(&self, msg: Json) {
        let tx = self
            .link
            .borrow_mut()
            .pending
            .remove(&msg["id"].to_string());
        if let Some(tx) = tx {
            let _ = tx.send(msg);
        }
    }
}
