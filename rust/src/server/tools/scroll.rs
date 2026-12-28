//! `scroll`, and act's `scroll_to`.

use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::arg_i;
use crate::server::held::{modifiers_arg, with_modifiers_note};
use crate::server::locate::Target;
use crate::server::waits::VERIFY_WAIT;

/// scroll_to's wheel fallback: notches per round, rounds, and how long
/// each round waits for the element to show.
const WHEEL_STEP: i64 = 5;

const WHEEL_ROUNDS: usize = 10;

const WHEEL_WAIT: Duration = Duration::from_millis(200);

impl<B: Backend> Server<B> {
    /// scroll_to: ask the app to scroll the element into view, else turn
    /// the wheel over its scrollable container (the pointer moves; said
    /// so) until it shows.
    pub(crate) async fn scroll_to(&self, t: &Target<B::Id>) -> R<String> {
        let id = &t.id;
        let now = self.b.toggles(id).await;
        if now.showing {
            return Ok("already in view; nothing sent".into());
        }
        let why = match self.b.scroll_into_view(id).await {
            Ok(true) => {
                if self
                    .await_state(id, VERIFY_WAIT, |s| s.showing)
                    .await
                    .showing
                {
                    return Ok("in view (ScrollTo; verified)".into());
                }
                "ScrollTo was accepted, but it did not show".to_string()
            }
            Ok(false) => "the app declined ScrollTo".to_string(),
            Err(e) => e,
        };
        // A wheel cannot show what a closed popup or collapsed branch holds.
        if !now.offscreen {
            return Err(format!(
                "{why}; it is hidden (in a closed popup or collapsed branch?), not scrolled \
                 out of view; no wheel turned: open or expand what holds it"
            ));
        }
        let Some(pane) = self.b.scroll_container(id).await else {
            return Err(format!(
                "{why}; no scrollable container found to turn the wheel over: scroll it with \
                 scroll on the list or page"
            ));
        };
        let (active, pane_at, at) = tokio::join!(
            self.require_input_front(),
            self.b.wheel_point(&pane),
            self.b.element_center(id)
        );
        let (x, y) = active
            .and(pane_at)
            .map_err(|e| format!("{why}; the wheel fallback: {e}"))?;
        // Off-screen elements still have a position: above or below.
        let dir = match at {
            Ok((_, ey)) if ey < y => -1,
            _ => 1,
        };
        let way = if dir > 0 { "down" } else { "up" };
        let mut total = 0;
        for round in 0..WHEEL_ROUNDS {
            // The user may take over between turns.
            if round > 0 {
                self.gate(true)
                    .await
                    .map_err(|e| format!("{e} after wheel {total} {way} at {x},{y}"))?;
            }
            self.b
                .pointer(x as i64, y as i64, "left", 0, dir * WHEEL_STEP)
                .await?;
            total += WHEEL_STEP;
            if self
                .await_state(id, WHEEL_WAIT, |s| s.showing)
                .await
                .showing
            {
                return Ok(format!(
                    "in view (wheel {total} {way} at {x},{y}, the pointer moved; verified)"
                ));
            }
        }
        Err(format!(
            "{why}; turned the wheel {total} {way} at {x},{y} (the pointer moved), but it is \
             still not in view"
        ))
    }

    pub(crate) async fn scroll(&self, a: &Json) -> R<String> {
        let amount = arg_i(a, "amount", 3).clamp(-50, 50);
        let mods = modifiers_arg(a)?;
        let (t, (x, y)) = self.target_center(a).await?;
        self.with_modifiers(&mods, self.b.pointer(x as i64, y as i64, "left", 0, amount))
            .await?;
        let m = with_modifiers_note(&mods);
        Ok(t.reply(&format!("scrolled {amount} at {x},{y}{m}")))
    }
}
