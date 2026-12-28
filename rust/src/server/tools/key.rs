//! `key`.

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::{arg_i, req_s};
use crate::server::content::CONTENT_KEYS;
use crate::server::held::{Held, chord_keys};
use crate::trace;

impl<B: Backend> Server<B> {
    pub(crate) async fn key(&self, a: &Json) -> R<String> {
        let combo = req_s(a, "combo")?;
        let repeat = arg_i(a, "repeat", 1);
        self.b.check_combo(&combo)?;
        // Held keys stay down: pressing one again would release it.
        let keys: Vec<String> = chord_keys(&combo)
            .into_iter()
            .filter(|k| !self.is_held(&Held::Key(k.clone())))
            .collect();
        if keys.is_empty() {
            return Ok(format!(
                "nothing sent: {combo} is held already (hold with down=false releases it)"
            ));
        }
        let send = keys.join("+");
        let app = trace::time("require_input_front", self.require_input_front()).await?;
        // Enter submits, alt+left goes back: the page may change.
        let content = match CONTENT_KEYS.contains(&send.as_str()) && self.b.changes_live() {
            true => trace::time("focused", self.b.focused())
                .await
                .map(|f| (f.id, f.info.role)),
            false => None,
        };
        let pre = self.pre_content(content.as_ref().map(|(id, _)| id));
        let times = repeat.clamp(1, 100);
        for i in 0..times {
            if i > 0 {
                self.gate(true)
                    .await
                    .map_err(|e| format!("{e} after {i} of {times} presses of {send}"))?;
            }
            trace::time("press", self.b.press_combo(&send)).await?;
        }
        if let Some((id, role)) = &content {
            // Enter in a search field submits it.
            trace::time("note_content", self.note_content(pre, id, role, true)).await;
        }
        let focus = trace::time("focus_note", self.focus_note(false)).await;
        Ok(format!("sent {combo} x{repeat} to {app}{focus}"))
    }
}
