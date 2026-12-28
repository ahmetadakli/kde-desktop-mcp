//! `batch`: several calls in one, with conditions and repeats (parsed in
//! `crate::flow`).

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::call::{Out, STEP_ELEMENT, window_arg, with_refusals};
use crate::server::notes::BATCH_FOCUS;
use crate::server::tool_sets::INPUT_TOOLS;
use crate::server::waits::MAX_WAIT_MS;
use crate::{delivery, flow, schemas, trace};

/// What one tool call of a batch step left.
struct StepResult {
    pub(crate) result: R<Out>,
    /// The element it produced (`STEP_ELEMENT`).
    pub(crate) element: Option<u64>,
    /// It failed by a refusal (`with_refusals`).
    pub(crate) refused: bool,
    /// It sent input (`delivery::track`).
    pub(crate) wrote: bool,
}

/// A running batch: its reply so far and what its steps left.
#[derive(Default)]
struct BatchRun {
    pub(crate) out: Vec<String>,
    pub(crate) images: Vec<(String, &'static str)>,
    /// Records of the top-level steps run so far, for `"$N"` and conditions.
    pub(crate) done: Vec<flow::Record>,
    /// A printed step failed.
    pub(crate) failed: bool,
    /// Top-level steps that sent input, and those that failed after
    /// sending some (`delivery::stopped`).
    pub(crate) sent: Vec<usize>,
    pub(crate) maybe: Vec<usize>,
}

impl BatchRun {
    /// Note what a call of top-level step `n` sent: maybe once one of its
    /// calls failed after writing, else sent once one wrote.
    pub(crate) fn deliver(&mut self, n: usize, r: &StepResult) {
        if !r.wrote {
            return;
        }
        if r.result.is_err() {
            self.sent.retain(|&k| k != n);
            if !self.maybe.contains(&n) {
                self.maybe.push(n);
            }
        } else if !self.sent.contains(&n) && !self.maybe.contains(&n) {
            self.sent.push(n);
        }
    }

    /// The reply line of a call labelled `label` ("3", "2.1", "4.on_fail").
    pub(crate) fn print(&mut self, label: &str, call: &flow::Call, r: &StepResult, optional: bool) {
        let tool = &call.tool;
        match &r.result {
            Ok(o) => {
                self.out.push(format!("[{label}] {tool}: {}", o.text));
                self.images.extend(o.images.iter().cloned());
            }
            Err(e) => {
                self.failed = true;
                let opt = if optional { " (optional)" } else { "" };
                self.out.push(format!("[{label}] {tool} failed{opt}: {e}"));
            }
        }
    }

    fn record(&mut self, tool: String, ok: bool, r: StepResult) {
        let text = match r.result {
            Ok(o) => o.text,
            Err(e) => e,
        };
        let element = r.element;
        self.done.push(flow::Record {
            tool,
            outcome: flow::Outcome::Ran { ok, element, text },
        });
    }

    pub(crate) fn skip(&mut self, tool: &str) {
        self.done.push(flow::Record {
            tool: tool.into(),
            outcome: flow::Outcome::Skipped,
        });
    }
}

/// Longest run of a batch's repeat: it starts no new run after this.
const REPEAT_TIME: Duration = Duration::from_millis(MAX_WAIT_MS as u64);

impl<B: Backend> Server<B> {
    /// Run `steps` in order, with their control flow (`flow`: if, on_fail,
    /// repeat, stop_if), all checked before anything runs. A batch with any
    /// input step holds the input lock for its whole run (its steps are
    /// called as already holding it), so two batches' input never
    /// interleaves. A step's `id`/`*_id` argument "$N" names the element
    /// step N produced (`STEP_ELEMENT`).
    pub(crate) async fn batch(&self, a: &Json) -> R<Out> {
        // Steps share the focus they reported last (BATCH_FOCUS).
        BATCH_FOCUS
            .scope(std::cell::RefCell::new(None), self.batch_steps(a))
            .await
    }

    pub(crate) async fn batch_steps(&self, a: &Json) -> R<Out> {
        let raw = a
            .get("steps")
            .and_then(Json::as_array)
            .ok_or("missing array argument 'steps'")?;
        let steps = flow::parse(raw, schemas::is_tool)
            .map_err(|e| format!("not run (nothing sent): {e}"))?;
        // A step with `window` activates a window: input too.
        let input = steps.iter().flat_map(flow::Step::calls).any(|c| {
            INPUT_TOOLS.contains(&c.tool.as_str())
                || matches!(window_arg(&c.tool, &c.args), Ok(Some(_)))
        });
        let _input = if input {
            let guard = self.input.lock().await;
            self.start_run();
            Some(guard)
        } else {
            None
        };
        // Input steps a later condition tests settle before their reply.
        let tested: Vec<usize> = steps
            .iter()
            .filter_map(|s| match (&s.cond, &s.body) {
                (_, flow::Body::Stop(c)) | (Some(c), _) => Some(c.step),
                _ => None,
            })
            .collect();
        let mut run = BatchRun::default();
        for (i, step) in steps.iter().enumerate() {
            let n = i + 1;
            let left = steps.len() - n;
            if let Some(c) = &step.cond
                && !c.holds(&run.done)
            {
                run.out.push(format!("[{n}] skipped (if {})", c.describe()));
                run.skip(step.name());
                continue;
            }
            let (ok, hard) = match &step.body {
                flow::Body::Stop(c) => {
                    let stop = c.holds(&run.done);
                    run.skip("stop_if");
                    if stop {
                        let rest = match left {
                            0 => String::new(),
                            k => format!("; {k} step(s) not run"),
                        };
                        run.out.push(format!("[{n}] stop ({}){rest}", c.describe()));
                        break;
                    }
                    continue;
                }
                flow::Body::Tool(call) => {
                    let settle = tested.contains(&n);
                    let r = self.batch_call(call, n, &run.done, input, settle).await;
                    run.deliver(n, &r);
                    let hard = r.refused;
                    let ok = r.result.is_ok();
                    run.print(&n.to_string(), call, &r, step.optional);
                    run.record(call.tool.clone(), ok, r);
                    (ok, hard)
                }
                flow::Body::Repeat { steps, until, max } => {
                    let r = flow::Repeat {
                        steps,
                        until,
                        max: *max,
                    };
                    self.repeat(&mut run, n, r, step.optional, input).await
                }
            };
            if ok {
                continue;
            }
            // Failed: its on_fail steps instead (never after a refusal or
            // the user taking over), else the batch stops unless optional.
            let mut handled = false;
            if !step.on_fail.is_empty() && hard {
                run.out.push(format!("[{n}.on_fail] not run (refused)"));
            }
            if !step.on_fail.is_empty() && !hard {
                handled = true;
                for (k, call) in step.on_fail.iter().enumerate() {
                    let label = match step.on_fail.len() {
                        1 => format!("{n}.on_fail"),
                        _ => format!("{n}.on_fail.{}", k + 1),
                    };
                    let r = self.batch_call(call, n, &run.done, input, false).await;
                    run.deliver(n, &r);
                    run.print(&label, call, &r, call.optional);
                    if r.result.is_err() && !call.optional {
                        handled = false;
                        break;
                    }
                }
            }
            if !handled && !step.optional {
                // What reached the desktop, so a retry repeats none of it.
                if input || left > 0 {
                    let line = delivery::stopped(&run.sent, &run.maybe, n, steps.len(), input);
                    run.out.push(line);
                }
                return Err(format!("{}{}", run.out.join("\n"), self.where_note().await));
            }
        }
        let mut text = run.out.join("\n");
        // A step failed or found nothing: say what is on screen once, unless
        // the batch ends with a look at it.
        let failed = run.failed || run.out.iter().any(|l| l.ends_with(": no matches"));
        // (Run to the end, the last step not skipped.)
        let looked = run.done.len() == steps.len()
            && steps
                .last()
                .is_some_and(|s| ["screenshot", "tree"].contains(&s.name()))
            && run
                .done
                .last()
                .is_some_and(|r| !matches!(r.outcome, flow::Outcome::Skipped));
        if failed && !looked {
            text.push_str(&self.where_note().await);
        }
        Ok(Out {
            text,
            images: run.images,
            structured: None,
        })
    }

    /// One tool call of batch step `n`: its `"$N"` resolved, then run as a
    /// call of its own, noting the element it produced and whether it was
    /// refused. `settle`: its reply is tested (`call_inner`).
    async fn batch_call(
        &self,
        call: &flow::Call,
        n: usize,
        done: &[flow::Record],
        held: bool,
        settle: bool,
    ) -> StepResult {
        let mut args = call.args.clone();
        if let Err(e) = flow::resolve_refs(&mut args, n, done) {
            return StepResult {
                result: Err(e),
                element: None,
                refused: false,
                wrote: false,
            };
        }
        let (((result, refused), element), wrote) =
            delivery::track(STEP_ELEMENT.scope(std::cell::Cell::new(None), async {
                let step = format!("step {n} {}", call.tool);
                let r = with_refusals(trace::time(
                    &step,
                    self.call_inner(&call.tool, &args, held, settle),
                ))
                .await;
                (r, STEP_ELEMENT.with(|e| e.get()))
            }))
            .await;
        StepResult {
            result,
            element,
            refused,
            wrote,
        }
    }

    /// Run a repeat (batch step `n`) until `until` holds on its last step,
    /// at most `max` runs and REPEAT_TIME. Prints its header and its last
    /// run's lines and records it. Returns (succeeded, failed by a refusal
    /// or the user taking over).
    async fn repeat(
        &self,
        run: &mut BatchRun,
        n: usize,
        flow::Repeat { steps, until, max }: flow::Repeat<'_>,
        optional: bool,
        held: bool,
    ) -> (bool, bool) {
        let start = Instant::now();
        let mut runs = 0;
        loop {
            runs += 1;
            let mut lines = BatchRun::default();
            let mut last = None;
            let mut broke = None;
            for (k, call) in steps.iter().enumerate() {
                // Its until (or a later step) tests what the input did.
                let r = self.batch_call(call, n, &run.done, held, true).await;
                run.deliver(n, &r);
                let label = format!("{n}.{}", k + 1);
                lines.print(&label, call, &r, call.optional);
                let hard = r.refused;
                if r.result.is_err() && (!call.optional || hard) {
                    broke = Some((label, hard));
                }
                last = Some(r);
                if broke.is_some() {
                    break;
                }
            }
            let last = last.expect("a repeat has steps");
            let text = match &last.result {
                Ok(o) => o.text.clone(),
                Err(e) => e.clone(),
            };
            let in_runs = match runs {
                1 => "1 run".to_string(),
                k => format!("{k} runs"),
            };
            let (ok, head, hard) = match broke {
                Some((label, hard)) => (false, format!("step {label} failed in run {runs}"), hard),
                None if until.holds(last.result.is_ok(), last.element, &text) => {
                    (true, format!("until met in run {runs}"), false)
                }
                None if runs >= max => (false, format!("until not met in {in_runs}"), false),
                None if start.elapsed() >= REPEAT_TIME => (
                    false,
                    format!("until not met in {in_runs} (time limit)"),
                    false,
                ),
                None => continue,
            };
            let head = match (ok, optional) {
                (true, _) => format!("[{n}] repeat: {head}"),
                (false, false) => format!("[{n}] repeat failed: {head}"),
                (false, true) => format!("[{n}] repeat failed (optional): {head}"),
            };
            run.out.push(head);
            run.out.append(&mut lines.out);
            run.images.append(&mut lines.images);
            run.failed |= lines.failed || !ok;
            run.done.push(flow::Record {
                tool: "repeat".into(),
                outcome: flow::Outcome::Ran {
                    ok,
                    element: last.element,
                    text,
                },
            });
            return (ok, hard);
        }
    }
}
