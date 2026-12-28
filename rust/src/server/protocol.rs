//! MCP over stdio (JSON-RPC lines): the message loop, cancelling, shutdown.

use std::collections::HashMap;

use serde_json::{Value as Json, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::backend::{Backend, R};
use crate::schemas;
use crate::server::Server;
use crate::server::call::Out;

// ---------------------------------------------------------------- MCP

const PROTOCOL_VERSIONS: [&str; 4] = ["2025-06-18", "2025-03-26", "2024-11-05", "2025-11-25"];

async fn handle<B: Backend>(server: &Server<B>, msg: &Json) -> Option<Json> {
    let id = msg.get("id")?.clone();
    let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
    let params = msg.get("params").cloned().unwrap_or(Json::Null);
    let result =
        match method {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or("");
                server.link.borrow_mut().elicitation = params
                    .pointer("/capabilities/elicitation")
                    .is_some_and(Json::is_object);
                let version = if PROTOCOL_VERSIONS.contains(&asked) {
                    asked
                } else {
                    PROTOCOL_VERSIONS[0]
                };
                json!({
                    "protocolVersion": version,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "desktop", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": schemas::INSTRUCTIONS,
                })
            }
            "ping" => json!({}),
            "tools/list" => json!({ "tools": schemas::tools() }),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or("");
                let args = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let (out, is_error) = match server.call(name, &args).await {
                    Ok(o) => (o, false),
                    Err(e) => (Out::from(format!("Error executing tool {name}: {e}")), true),
                };
                let mut content = vec![json!({ "type": "text", "text": out.text })];
                content.extend(out.images.into_iter().map(
                    |(data, mime)| json!({ "type": "image", "data": data, "mimeType": mime }),
                ));
                let mut result = json!({ "content": content, "isError": is_error });
                if let Some(s) = out.structured {
                    result["structuredContent"] = s;
                }
                result
            }
            _ => {
                return Some(json!({ "jsonrpc": "2.0", "id": id,
                "error": { "code": -32601, "message": format!("Method not found: {method}") } }));
            }
        };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub(crate) async fn serve<B: Backend + 'static>(backend: B) -> R<()> {
    // Creating virtual input devices takes a moment; do it while the client
    // is still connecting so the first key/click is not delayed.
    backend.warm_up();
    let server = std::rc::Rc::new(Server::new(backend));
    server.b.enable().await;
    server.allowed();
    let result = tokio::select! {
        r = run_loop(
            server.clone(),
            BufReader::new(tokio::io::stdin()),
            tokio::io::stdout(),
        ) => r,
        _ = shutdown_signal() => Ok(()),
    };
    // On a signal the calls still running were dropped with run_loop:
    // release what they or `hold` left pressed before exiting.
    let _ = server.release_all().await;
    server.b.shutdown();
    result
}

/// SIGTERM, SIGINT or SIGHUP (Ctrl+C on Windows): the client is shutting
/// the server down. Never resolves when the handlers cannot be installed.
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let kinds = [
            SignalKind::terminate(),
            SignalKind::interrupt(),
            SignalKind::hangup(),
        ];
        let mut streams: Vec<_> = kinds.into_iter().filter_map(|k| signal(k).ok()).collect();
        if streams.is_empty() {
            std::future::pending::<()>().await;
        }
        let waits = streams.iter_mut().map(|s| Box::pin(s.recv()));
        futures_util::future::select_all(waits).await;
    }
    #[cfg(windows)]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// The JSON-RPC loop over newline-delimited messages, apart from the
/// process' stdin/stdout so tests can drive it over an in-memory pipe.
///
/// A `tools/call` request runs on its own local task, so a call that waits
/// (`wait_for`, a slow app) does not hold up the messages behind it: `ping`,
/// `initialize` and `tools/list` stay inline because they never wait. Replies
/// are matched by `id`, so they may go out in any order. Tools that send
/// input take `Server::input`, so their events still do not interleave.
/// `notifications/cancelled` aborts the call it names, and no response is
/// written for it. Every reply goes through one writer task. At end of input
/// the loop waits for the calls still running and writes their replies.
///
/// Needs a `LocalSet`: backends are not `Send` (COM objects on Windows).
pub(crate) async fn run_loop<B, Rd, Wr>(
    server: std::rc::Rc<Server<B>>,
    reader: Rd,
    stdout: Wr,
) -> R<()>
where
    B: Backend + 'static,
    Rd: tokio::io::AsyncBufRead + Unpin,
    Wr: tokio::io::AsyncWrite + Unpin + 'static,
{
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<Json>();
    let writer = tokio::task::spawn_local(async move {
        let mut stdout = stdout;
        while let Some(reply) = rx.recv().await {
            let mut out = reply.to_string();
            out.push('\n');
            stdout
                .write_all(out.as_bytes())
                .await
                .map_err(|e| e.to_string())?;
            stdout.flush().await.map_err(|e| e.to_string())?;
        }
        Ok::<(), String>(())
    });
    server.link.borrow_mut().out = Some(tx.clone());
    let in_flight = std::rc::Rc::new(std::cell::RefCell::new(InFlight::default()));
    let mut calls = tokio::task::JoinSet::new();
    let mut lines = reader.lines();
    while let Some(line) = lines.next_line().await.map_err(|e| e.to_string())? {
        // Reap finished calls so a long session does not accumulate them.
        while calls.try_join_next().is_some() {}
        if line.trim().is_empty() {
            continue;
        }
        let msg = match serde_json::from_str::<Json>(&line) {
            Ok(msg) => msg,
            Err(e) => {
                let reply = json!({ "jsonrpc": "2.0", "id": null,
                    "error": { "code": -32700, "message": format!("Parse error: {e}") } });
                if tx.send(reply).is_err() {
                    break;
                }
                continue;
            }
        };
        let method = msg.get("method").and_then(Json::as_str).unwrap_or("");
        // The client's response to a request the server sent (a running
        // call waits for it).
        if msg.get("method").is_none()
            && (msg.get("result").is_some() || msg.get("error").is_some())
        {
            server.deliver(msg);
            continue;
        }
        if method == "notifications/cancelled" {
            if let Some(id) = msg.pointer("/params/requestId")
                && in_flight.borrow_mut().cancel(id)
            {
                // Whatever the call held (a drag's button, a click's
                // modifiers, keys `hold` pressed) comes up; the release
                // takes the input lock, so it waits until the aborted call
                // has let go of it.
                let server = server.clone();
                calls.spawn_local(async move {
                    let _ = server.release_all().await;
                });
            }
            continue;
        }
        if method == "tools/call" && msg.get("id").is_some_and(|id| !id.is_null()) {
            let key = msg["id"].to_string();
            let (server, tx, registry) = (server.clone(), tx.clone(), in_flight.clone());
            let seq = in_flight.borrow_mut().next_seq();
            let handle = calls.spawn_local(async move {
                let reply = handle(&server, &msg).await;
                // A cancellation that got here first means: say nothing.
                if registry.borrow_mut().finish(&msg["id"].to_string(), seq)
                    && let Some(reply) = reply
                {
                    let _ = tx.send(reply);
                }
            });
            // The task cannot run before this: spawn_local only queues it.
            in_flight.borrow_mut().register(key, seq, handle);
            continue;
        }
        if let Some(reply) = handle(&server, &msg).await
            && tx.send(reply).is_err()
        {
            break; // the writer stopped: its error is returned below
        }
    }
    // No answer can come any more: requests still waiting fail now, so the
    // calls behind them finish, and the writer ends once they did.
    {
        let mut link = server.link.borrow_mut();
        link.out = None;
        link.pending.clear();
    }
    while calls.join_next().await.is_some() {}
    // The client went away: nothing may stay pressed after the server.
    let _ = server.release_all().await;
    drop(tx);
    writer.await.map_err(|e| e.to_string())?
}

/// The `tools/call` requests still running, by request id (its JSON text:
/// `2` and `"2"` are different ids), so `notifications/cancelled` can abort
/// the right one. The sequence number keeps a reused id from finishing or
/// cancelling another call.
#[derive(Default)]
struct InFlight {
    pub(crate) next: u64,
    by_id: HashMap<String, (u64, tokio::task::AbortHandle)>,
}

impl InFlight {
    fn next_seq(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    fn register(&mut self, key: String, seq: u64, handle: tokio::task::AbortHandle) {
        self.by_id.insert(key, (seq, handle));
    }

    /// The call is done: `true` if it should reply, `false` if it was
    /// cancelled in the meantime.
    pub(crate) fn finish(&mut self, key: &str, seq: u64) -> bool {
        match self.by_id.get(key) {
            Some((s, _)) if *s == seq => {
                self.by_id.remove(key);
                true
            }
            _ => false,
        }
    }

    /// Abort the running call with this id, if any; true when there was
    /// one. An unknown or finished id is ignored, as the MCP spec asks.
    fn cancel(&mut self, id: &Json) -> bool {
        match self.by_id.remove(&id.to_string()) {
            Some((_, handle)) => {
                handle.abort();
                true
            }
            None => false,
        }
    }
}
