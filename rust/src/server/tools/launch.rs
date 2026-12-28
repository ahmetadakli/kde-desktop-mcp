//! `launch`.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::{arg_i, req_s};
use crate::server::window_geo::describe_window;

/// How long `launch` waits for the app's window by default, and at most.
const LAUNCH_WAIT_MS: i64 = 15_000;

const MAX_LAUNCH_WAIT_MS: i64 = 60_000;

impl<B: Backend> Server<B> {
    pub(crate) async fn launch(&self, a: &Json) -> R<String> {
        let app = req_s(a, "app")?.trim().to_lowercase();
        // Refused before anything is resolved or started.
        if !self.is_allowed(&app) {
            return Err(self.not_allowed(&app));
        }
        self.permit(&app).await?;
        let bad_args = || "args must be a list of strings".to_string();
        let args = match a.get("args") {
            None | Some(Json::Null) => Vec::new(),
            Some(Json::Array(v)) => v
                .iter()
                .map(|x| x.as_str().map(str::to_string).ok_or_else(bad_args))
                .collect::<R<Vec<_>>>()?,
            Some(_) => return Err(bad_args()),
        };
        let asked = arg_i(a, "wait_ms", LAUNCH_WAIT_MS);
        let ms = asked.clamp(0, MAX_LAUNCH_WAIT_MS);
        let cut = if asked > MAX_LAUNCH_WAIT_MS {
            format!(" (wait_ms {asked} is above the {MAX_LAUNCH_WAIT_MS} ms limit)")
        } else {
            String::new()
        };
        let wait = Duration::from_millis(ms as u64);
        let l = self.b.launch(&app, &args, &self.allowed(), wait).await?;
        let started = format!("started {} (pid {})", l.command, l.pid);
        match l.window {
            Some(w) => {
                if w.active {
                    *self.last_active.lock().await = Some(w.title.clone());
                }
                let how = if l.note.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", l.note)
                };
                Ok(format!("{started}; window{how}: {}", describe_window(&w)))
            }
            None if !l.note.is_empty() => Ok(format!("{started}; {}", l.note)),
            None => Err(format!(
                "{started}, but no window of '{app}' appeared within {ms} ms{cut}; \
                 it may still be starting (see windows)"
            )),
        }
    }
}
