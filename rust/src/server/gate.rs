//! The input gate: input waits while the user types, stops on the stop
//! shortcut, and lets the app settle between inputs.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::call::refusal;

/// The tool call running on this task, for the allowlist checks deep in
/// the tools (`Server::permit`): its name, its arguments, and whether the
/// user already confirmed it. Set by `call_inner` (per batch step too).
pub(crate) struct Gate {
    pub(crate) tool: String,
    pub(crate) args: Json,
    pub(crate) confirmed: bool,
    /// The change mark taken before the input of a call whose reply a
    /// batch tests, until `Server::settle` waited for it.
    pub(crate) settle: Option<u64>,
    /// The input is likely to open a menu, list or dialog (a click on a
    /// combo box or menu entry): its reply waits for one to show.
    pub(crate) opener: bool,
    /// The reply lists what opened already (`menu` listing a submenu).
    pub(crate) quiet: bool,
    /// The surfaces (`id_hash`) this call's reply listed already.
    pub(crate) reported: Vec<u64>,
    /// "before it, opened: …" lines for what showed after the previous
    /// input's reply (`Server::opened_before`), said with this call's.
    pub(crate) before: String,
    /// `act` ran a verified action (check, expand, select, scroll_to): it
    /// read the state back already, so the effect line does not wait
    /// PAGE_SETTLE for a page to react on top.
    pub(crate) verified: bool,
}

tokio::task_local! {
    pub(crate) static GATE: std::cell::RefCell<Gate>;
}

/// Default and longest settle before the effect line and observation.
pub(crate) const SETTLE_MS: i64 = 150;

pub(crate) const MAX_SETTLE_MS: i64 = 5000;

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ takeover

    /// For a call whose reply a batch tests (`call_inner`'s `settle`), once
    /// per call: wait up to SETTLE_MS for the app whose elements are `near`
    /// to report a change since the input, and its burst of events to end.
    /// True when it waited.
    pub(crate) async fn settle(&self, near: &[B::Id]) -> bool {
        let Some(mark) = GATE
            .try_with(|g| g.borrow_mut().settle.take())
            .ok()
            .flatten()
        else {
            return false;
        };
        self.b
            .wait_change(near, mark, Duration::from_millis(SETTLE_MS as u64))
            .await;
        true
    }

    /// Note that a run of input starts now (the input lock was just taken).
    pub(crate) fn start_run(&self) {
        *self.run_start.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.run_acted
            .store(false, std::sync::atomic::Ordering::SeqCst);
    }

    /// `gate` at the start of a gated call. While the user's input is
    /// recent but the pause would end within takeover::WAIT_LIMIT all told,
    /// it waits (holding the input lock, sending nothing) and lets the call
    /// go on; the time waited, if any. The stop shortcut and an
    /// interruption of a run that already sent input (a batch step after
    /// the user started using the seat) are refused at once: the run's
    /// later steps were planned for what the screen showed before. Until
    /// a run's first gated input went ahead, the user's input since its
    /// start (during a batch's reads) only pauses it, and the run starts
    /// over once the wait is done. Cancelling the call ends the wait.
    pub(crate) async fn gate_wait(&self, in_run: bool) -> R<Option<Duration>> {
        let Some(t) = &self.takeover else {
            return Ok(None);
        };
        let began = Instant::now();
        let mut shown = false;
        loop {
            let acted = self.run_acted.load(std::sync::atomic::Ordering::SeqCst);
            let start = match in_run && acted {
                true => *self.run_start.lock().unwrap_or_else(|e| e.into_inner()),
                false => None,
            };
            let now = Instant::now();
            match t.plan(start, now.saturating_duration_since(began), now) {
                Ok(None) => {
                    if !acted {
                        // The run's input starts now: user input before
                        // (waited out) does not interrupt it.
                        *self.run_start.lock().unwrap_or_else(|e| e.into_inner()) = Some(now);
                        self.run_acted
                            .store(true, std::sync::atomic::Ordering::SeqCst);
                    }
                    return Ok(shown.then(|| began.elapsed()));
                }
                Ok(Some(next)) => {
                    if !shown {
                        // Shown while it waits, so the user sees why.
                        if let Err(block) = t.check_since(start, now) {
                            self.b.indicate(&block.label()).await;
                        }
                        shown = true;
                    }
                    tokio::time::sleep(next).await;
                }
                Err(block) => {
                    self.b.indicate(&block.label()).await;
                    return Err(refusal(block.message(t.window())));
                }
            }
        }
    }

    /// Whether a gated tool may act now: not after the stop shortcut, not
    /// while the user uses the seat, and in a run of input (a batch, a
    /// drag), not once the user started using it after the run began. A
    /// refusal shows on the indicator.
    /// `in_run`: called inside a run that holds the input lock (a batch
    /// step, a drag's moves), whose start counts.
    pub(crate) async fn gate(&self, in_run: bool) -> R<()> {
        let Some(t) = &self.takeover else {
            return Ok(());
        };
        let start = match in_run {
            true => *self.run_start.lock().unwrap_or_else(|e| e.into_inner()),
            false => None,
        };
        match t.check_since(start, Instant::now()) {
            Ok(()) => Ok(()),
            Err(block) => {
                self.b.indicate(&block.label()).await;
                Err(refusal(block.message(t.window())))
            }
        }
    }
}
