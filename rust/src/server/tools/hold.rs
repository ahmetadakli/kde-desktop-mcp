//! `hold`: keys and buttons that stay down until released.

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::schemas;
use crate::server::Server;
use crate::server::args::arg_b;
use crate::server::held::{Held, chord_keys};

impl<B: Backend> Server<B> {
    /// Press (`down`, the default) or release a key, chord or mouse button
    /// and leave it so across calls. down=false without key or button
    /// releases everything held.
    pub(crate) async fn hold(&self, a: &Json) -> R<String> {
        let down = arg_b(a, "down", true);
        let key = a.get("key").and_then(Json::as_str).map(str::trim);
        let button = a.get("button").and_then(Json::as_str).map(str::trim);
        let items: Vec<Held> = match (key, button) {
            (Some(_), Some(_)) => return Err("give `key` or `button`, not both".into()),
            (None, None) if !down => {
                let (names, r) = self.release_all_held().await;
                r?;
                return Ok(if names.is_empty() {
                    "nothing was held".into()
                } else {
                    format!("released {}; nothing held", names.join(", "))
                });
            }
            (None, None) => {
                return Err(
                    "hold needs `key` (e.g. \"shift\") or `button` (left, right, \
                            middle); down=false alone releases everything"
                        .into(),
                );
            }
            (Some(k), None) => {
                let keys = chord_keys(k);
                if keys.is_empty() {
                    return Err("empty `key`".into());
                }
                for k in &keys {
                    self.b.check_combo(k)?;
                }
                keys.into_iter().map(Held::Key).collect()
            }
            (None, Some(b)) => {
                if !schemas::BUTTONS.contains(&b) {
                    return Err(format!("unknown button '{b}' (left, right, middle)"));
                }
                vec![Held::Button(b.to_string())]
            }
        };
        let what = items.iter().map(|h| h.name()).collect::<Vec<_>>().join("+");
        if down {
            let app = self.require_input_front().await?;
            for h in &items {
                if !self.is_held(h) {
                    self.press_held(h).await?;
                }
            }
            return Ok(format!("holding {what} in {app}"));
        }
        let mut result = Ok(());
        for h in items.iter().rev() {
            let r = self.release_held(h).await;
            if result.is_ok() {
                result = r;
            }
        }
        result?;
        let rest = if self.held_names().is_empty() {
            "; nothing held"
        } else {
            ""
        };
        Ok(format!("released {what}{rest}"))
    }
}
