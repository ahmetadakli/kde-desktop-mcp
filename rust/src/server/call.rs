//! Running one tool call: the dispatch by name and everything around the tool
//! itself (checks before it, notes, effect line and delivery marker after).

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::{arg_i, arg_s};
use crate::server::content::CONTENT_MS;
use crate::server::gate::{GATE, Gate, MAX_SETTLE_MS};
use crate::server::observe::Observe;
use crate::server::reads::InputRun;
use crate::server::tool_sets::{
    CONTEXT_TOOLS, DELIVERY_TOOLS, GATED_TOOLS, INPUT_TOOLS, NO_PERMIT_TOOLS, READ_ONLY_TOOLS,
    SURFACE_TOOLS, WINDOW_NOTE_TOOLS,
};
use crate::{backend, delivery, schemas, semantic, trace};

/// An input tool's `window` argument (schemas::WINDOW_TOOLS), trimmed; None
/// when absent, empty, or the tool takes none.
pub(crate) fn window_arg(tool: &str, a: &Json) -> R<Option<String>> {
    if !schemas::WINDOW_TOOLS.contains(&tool) {
        return Ok(None);
    }
    match a.get("window") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(w)) if w.trim().is_empty() => Ok(None),
        Some(Json::String(w)) => Ok(Some(w.trim().to_string())),
        Some(_) => Err("window must be a string (a title or app name)".into()),
    }
}

tokio::task_local! {
    /// The id of the element the running batch step produced, for `"$N"`
    /// references in later steps (see `Server::batch`). Only set inside a
    /// batch step; tools note it through `note_step_element`.
    pub(crate) static STEP_ELEMENT: std::cell::Cell<Option<u64>>;
}

/// Record `rid` as the element the running batch step produced: the one a
/// target or wait picked, or find's first hit (`replace`), else the focus
/// note's element when the step named none. Does nothing outside a batch.
pub(crate) fn note_step_element(rid: u64, replace: bool) {
    let _ = STEP_ELEMENT.try_with(|e| {
        if replace || e.get().is_none() {
            e.set(Some(rid));
        }
    });
}

tokio::task_local! {
    /// The refusals made while the running call (or batch step) ran: see
    /// `refusal` and `with_refusals`.
    static REFUSALS: std::cell::RefCell<Vec<String>>;
}

/// Note `e` as a refusal (by the allowlist, a tier, a confirmation the user
/// declined or was not asked for, a password field, or the user taking
/// over), for the batch (`with_refusals`); returns it. On_fail steps never
/// run after one, and it ends a repeat.
pub(crate) fn refusal(e: String) -> String {
    let _ = REFUSALS.try_with(|r| r.borrow_mut().push(e.clone()));
    e
}

/// Run `f`; its result, and whether its error is (or carries) a refusal
/// made while it ran. A refusal a tool got past (one candidate refused,
/// another taken) does not count: only one its error names.
pub(crate) async fn with_refusals<T>(f: impl Future<Output = R<T>>) -> (R<T>, bool) {
    REFUSALS
        .scope(std::cell::RefCell::new(Vec::new()), async {
            let r = f.await;
            let refused = match &r {
                Ok(_) => false,
                Err(e) => REFUSALS.with(|v| v.borrow().iter().any(|m| e.contains(m.as_str()))),
            };
            (r, refused)
        })
        .await
}

/// A tool's `observe` argument; None when the tool reports no effect
/// (schemas::OBSERVE_TOOLS).
pub(crate) fn observe_arg(tool: &str, a: &Json) -> R<Option<Observe>> {
    if !schemas::OBSERVE_TOOLS.contains(&tool) {
        return Ok(None);
    }
    // Without `observe` nothing is measured, so plain input stays as fast
    // as before; act, menu and close_window keep their effect line (it
    // replaced their note that the active window changed).
    let default = match tool {
        "act" | "close_window" => Some(Observe::Nothing),
        // Listing the menu bar changes nothing.
        "menu" if a.get("path").is_some_and(|p| !p.is_null()) => Some(Observe::Nothing),
        _ => None,
    };
    Ok(match a.get("observe") {
        None | Some(Json::Null) => default,
        Some(Json::String(s)) => Some(match s.trim().to_lowercase().as_str() {
            "" | "none" => return Ok(default),
            "effect" => Observe::Nothing,
            "focus" => Observe::Focus,
            "tree" => Observe::Tree,
            "screenshot" => Observe::Screenshot,
            other => {
                return Err(format!(
                    "observe '{other}': use one of {}",
                    schemas::OBSERVE_KINDS.join(", ")
                ));
            }
        }),
        Some(_) => {
            return Err("observe must be a string (none, effect, focus, tree, screenshot)".into());
        }
    })
}

/// A tool's reply: text, plus base64 PNGs sent as MCP image blocks.
pub(crate) struct Out {
    pub(crate) text: String,
    /// Inline images: base64 data and media type.
    pub(crate) images: Vec<(String, &'static str)>,
    /// MCP `structuredContent`, for a tool with an `outputSchema`.
    pub(crate) structured: Option<Json>,
}

impl From<String> for Out {
    fn from(text: String) -> Self {
        Out {
            text,
            images: Vec::new(),
            structured: None,
        }
    }
}

impl<B: Backend> Server<B> {
    /// Run a tool. When it fails, everything held is released (keys and
    /// buttons left down by `hold` would otherwise go on acting on what
    /// the agent does next, after something went wrong).
    pub(crate) fn call<'a>(
        &'a self,
        name: &'a str,
        a: &'a Json,
    ) -> Pin<Box<dyn Future<Output = R<Out>> + 'a>> {
        Box::pin(async move {
            let (result, refused) =
                with_refusals(trace::time(name, self.call_inner(name, a, false, false))).await;
            let result = match result {
                Err(e) if !self.held_names().is_empty() => {
                    let (names, released) = self.release_all().await;
                    let failed = match released {
                        Ok(()) => String::new(),
                        Err(r) => format!(" (release failed: {r})"),
                    };
                    Err(format!("{e}; released {}{failed}", names.join(", ")))
                }
                r => r,
            };
            // What is on screen when it failed or found nothing, so the next
            // call needs no screenshot to see why.
            match result {
                // Not after a refusal: that is about the allowlist, a
                // confirmation or the user taking over, not the screen.
                Err(e) if CONTEXT_TOOLS.contains(&name) && !refused => {
                    Err(format!("{e}{}", self.where_note().await))
                }
                Ok(mut o) if name == "find" && o.text.starts_with("no matches") => {
                    o.text.push_str(&self.where_note().await);
                    Ok(o)
                }
                r => r,
            }
        })
    }

    /// `call`, for a caller that may already hold the input lock (`held`: a
    /// batch with input steps), which then is not taken again. `settle`: a
    /// batch tests its reply (a repeat's until, a condition), so an input
    /// tool without `observe` lets the app react first (`Server::settle`):
    /// its focus note and the next step then see the input's effect.
    pub(crate) fn call_inner<'a>(
        &'a self,
        name: &'a str,
        a: &'a Json,
        held: bool,
        settle: bool,
    ) -> Pin<Box<dyn Future<Output = R<Out>> + 'a>> {
        let gate = Gate {
            tool: name.to_string(),
            args: a.clone(),
            confirmed: false,
            settle: None,
            opener: false,
            quiet: false,
            reported: Vec::new(),
            before: String::new(),
            verified: false,
        };
        Box::pin(GATE.scope(std::cell::RefCell::new(gate), async move {
            let (result, wrote) = delivery::track(self.call_body(name, a, held, settle)).await;
            if !DELIVERY_TOOLS.contains(&name) {
                return result;
            }
            match result {
                Ok(mut o) => {
                    delivery::reply(&mut o.text, wrote);
                    Ok(o)
                }
                Err(e) => Err(delivery::error(e, wrote)),
            }
        }))
    }

    /// `call_inner`'s work, inside its GATE scope.
    async fn call_body(&self, name: &str, a: &Json, held: bool, settle: bool) -> R<Out> {
        match self.call_body_once(name, a, held, settle).await {
            // An older KWin refused a capture where the window is, and is
            // no longer asked: the window is brought forward and captured
            // in the same call.
            Err(e) if name == "screenshot" && e.contains(backend::SHOT_REFUSED_BEHIND) => {
                self.call_body_once(name, a, held, settle).await
            }
            r => r,
        }
    }

    async fn call_body_once(&self, name: &str, a: &Json, held: bool, settle: bool) -> R<Out> {
        let window = window_arg(name, a)?;
        // A screenshot captures its window where it is when the backend
        // can (KDE): nothing is activated, so no input either.
        let (window, background) = match window {
            Some(q) if name == "screenshot" => match self.background_shot(&q).await {
                Some(t) => (None, Some(t)),
                None => (Some(q), None),
            },
            w => (w, None),
        };
        // A screenshot whose window is in front already sends no input:
        // it neither waits for the user's input to stop nor counts as a
        // run's input (a batch's last look after its input went through),
        // and takes no input lock.
        let window = match window {
            Some(q) if READ_ONLY_TOOLS.contains(&name) && self.window_in_front(&q).await => None,
            w => w,
        };
        // Tools that reach no app through `permit` are confirmed here,
        // by their `app` argument if any.
        if NO_PERMIT_TOOLS.contains(&name) {
            let app = a.get("app").and_then(Json::as_str);
            if self.policy().needs_confirm(name, app) {
                self.confirm(name, app, a).await?;
            }
        }
        let observe = observe_arg(name, a)?;
        // Reads kept from before are not reused once this may have
        // changed what an app shows, nor while it runs.
        let _changes = (!READ_ONLY_TOOLS.contains(&name) || window.is_some())
            .then(|| InputRun::start(&self.reads));
        // What the input sets for the content wait (input tools run one
        // at a time: the input lock is held).
        let input_tool = INPUT_TOOLS.contains(&name);
        if input_tool {
            self.content
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take();
        }
        // A screenshot sends no input, but activating its window does. A
        // batch that holds the input lock already runs its steps `held`.
        let _input = if (INPUT_TOOLS.contains(&name) || window.is_some()) && !held {
            let guard = trace::time("input lock", self.input.lock()).await;
            self.start_run();
            Some(guard)
        } else {
            None
        };
        let gated = GATED_TOOLS.contains(&name) || window.is_some();
        // Only an activate_window call of its own resumes after the stop
        // shortcut, never a step of a batch that was running then.
        let resumed = name == "activate_window"
            && !held
            && self.takeover.as_ref().is_some_and(|t| t.resume());
        let waited = match gated {
            true => trace::time("gate", self.gate_wait(held)).await?,
            false => None,
        };
        let _ours = match &self.takeover {
            Some(t) if gated => Some(t.ours()),
            _ => None,
        };
        if let Some(label) = indicator_label(name, a) {
            trace::time("indicate", self.b.indicate(&label)).await;
        }
        let activated = match &window {
            Some(q) => {
                // Bringing it to the front again is harmless: not
                // counted as sent.
                let ensured = delivery::untracked(self.ensure_window(q));
                trace::time("ensure_window", ensured).await?
            }
            None => None,
        };
        if input_tool {
            // An activation's own events would count as the app's.
            let base = activated.is_none().then(|| self.b.change_mark());
            *self.content_base.lock().unwrap_or_else(|e| e.into_inner()) = base;
        }
        // Taken once the window is in front, before the input.
        let before = match observe {
            Some(_) => Some((
                self.b.change_mark(),
                trace::time(
                    "fingerprint before",
                    self.input_fingerprint(self.input_app(a).await, None),
                )
                .await,
            )),
            None => None,
        };
        // What the app the focus is in reports from now on ends the
        // settle; `focus_note` waits for it, or else the end of the call.
        let settle_near = match observe {
            None if settle && WINDOW_NOTE_TOOLS.contains(&name) => {
                let mark = self.b.change_mark();
                let near: Vec<B::Id> = self.b.focused().await.map(|f| f.id).into_iter().collect();
                let _ = GATE.try_with(|g| g.borrow_mut().settle = Some(mark));
                Some(near)
            }
            _ => None,
        };
        // A window that came to the front since the last input (a dialog
        // that opened after its reply): said before this input's result.
        let pre_note = match observe {
            None if WINDOW_NOTE_TOOLS.contains(&name) && window.is_none() => {
                trace::time("window_change_note", self.window_change_note()).await
            }
            _ => String::new(),
        };
        // Before the input: what shows after it was opened by it.
        let shown_mark =
            (observe.is_none() && SURFACE_TOOLS.contains(&name)).then(|| self.b.change_mark());
        // What showed after the last input's reply, said with this
        // one's "opened:" lines (`surfaces_note`).
        if observe.is_some() || shown_mark.is_some() {
            let before = trace::time("opened before", self.opened_before()).await;
            let _ = GATE.try_with(|g| g.borrow_mut().before = before);
        }
        let result = match name {
            "apps" => self.apps().await.map(Out::from),
            "tree" => self.tree(a).await,
            "find" => self.find(a).await.map(Out::from),
            "act" => self.act(a).await.map(Out::from),
            "set_text" => self.set_text(a).await.map(Out::from),
            "get_text" => self.get_text(a).await.map(Out::from),
            "wait_for" => self.wait_for(a).await.map(Out::from),
            "wait_idle" => self.wait_idle(a).await.map(Out::from),
            "pause" => self.pause(a).await.map(Out::from),
            "focus" => self.focus(a).await.map(Out::from),
            "click" => self.click(a).await.map(Out::from),
            "drag" => self.drag(a).await.map(Out::from),
            "windows" => self.windows(a).await.map(Out::from),
            "move_window" => self.move_window(a).await.map(Out::from),
            "close_window" => self.close_window(a).await.map(Out::from),
            "menu" => self.menu(a).await.map(Out::from),
            "launch" => self.launch(a).await.map(Out::from),
            "doctor" => self.doctor().await,
            "scroll" => self.scroll(a).await.map(Out::from),
            "key" => self.key(a).await.map(Out::from),
            "type_text" => self.type_text(a).await.map(Out::from),
            "clipboard_get" => self.clipboard_get(a).await.map(Out::from),
            "clipboard_set" => self.clipboard_set(a).await.map(Out::from),
            "mouse" => self.mouse(a).await.map(Out::from),
            "hold" => self.hold(a).await.map(Out::from),
            "cursor_position" => self.cursor_position().await.map(Out::from),
            "activate_window" => self.activate_window(a).await.map(Out::from),
            "file_dialog" => self.file_dialog(a).await.map(Out::from),
            "screenshot" => self.screenshot(a, background).await,
            "batch" => self.batch(a).await,
            _ => Err(format!("Unknown tool: {name}")),
        };
        // A web page the input changes in place: wait for its new
        // content, so the next read does not see the old one.
        let content = match (&result, input_tool) {
            (Ok(_), true) => self
                .content
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .take(),
            _ => None,
        };
        let limit = match a.get("settle_ms").is_some_and(|v| !v.is_null()) {
            true => arg_i(a, "settle_ms", CONTENT_MS),
            false => CONTENT_MS,
        }
        .clamp(0, MAX_SETTLE_MS) as u64;
        let content = content.filter(|_| limit > 0);
        let mut result = result;
        if let (Ok(o), Some(c)) = (&mut result, &content) {
            let limit = Duration::from_millis(limit);
            let note = trace::time("content", self.content_wait(c, limit)).await;
            o.text.push_str(&note);
            // An accessibility action is no user gesture to a browser: a
            // file input's picker (and some popups) open only for a real
            // click. Nothing changed: say so instead of leaving a guess.
            if name == "act" && note.starts_with("; no page change seen") {
                o.text.push_str(
                    " (a browser opens file pickers and some popups only for a real click: \
                     click it)",
                );
            }
            // Waited already: no settle on top.
            let _ = GATE.try_with(|g| g.borrow_mut().settle = None);
        }
        if let (Ok(_), Some(near)) = (&result, &settle_near) {
            trace::time("settle", self.settle(near)).await;
        }
        let content_id = content.map(|c| c.id);
        let result = match (result, observe, before) {
            (Ok(mut o), Some(observe), Some((mark, before))) => {
                // A verified act that found it so already sent nothing.
                let sent = !o.text.contains("nothing sent");
                let seen = trace::time(
                    "after_input",
                    self.after_input(name, a, observe, (mark, before), sent, content_id),
                )
                .await;
                o.text.push_str(&seen.text);
                o.images.extend(seen.images);
                Ok(o)
            }
            // Without `observe`, still say when another window came to
            // the front (a dialog, a new browser window).
            (Ok(mut o), None, _) if WINDOW_NOTE_TOOLS.contains(&name) => {
                let opened = match shown_mark {
                    Some(mark) => trace::time("surfaces", self.opened_note(name, a, mark)).await,
                    None => String::new(),
                };
                if let Some(before) = pre_note.strip_prefix("; active window now ") {
                    o.text
                        .push_str(&format!("; before it, {before} had come to the front"));
                }
                o.text
                    .push_str(&trace::time("window_change_note", self.window_change_note()).await);
                o.text.push_str(&opened);
                Ok(o)
            }
            (result, _, _) => result,
        };
        // What is still held, after every input step but a batch (its
        // steps say it).
        let note = if name == "batch" {
            String::new()
        } else {
            self.held_note()
        };
        let result = result.map(|mut o| {
            o.text.push_str(&note);
            o
        });
        let result = match activated {
            Some(title) => {
                let done = format!("{title}; ");
                result
                    .map(|mut o| {
                        o.text.insert_str(0, &done);
                        o
                    })
                    .map_err(|e| format!("{done}{e}"))
            }
            None => result,
        };
        let result = match waited {
            Some(w) => {
                let done = format!("waited {} ms for the user's input to stop; ", w.as_millis());
                result
                    .map(|mut o| {
                        o.text.insert_str(0, &done);
                        o
                    })
                    .map_err(|e| format!("{done}{e}"))
            }
            None => result,
        };
        match resumed {
            true => result.map(|mut o| {
                o.text.insert_str(0, "resumed after the user's stop; ");
                o
            }),
            false => result,
        }
    }
}

/// What the on-screen indicator says while a tool runs; None for tools that
/// only read.
pub(crate) fn indicator_label(tool: &str, a: &Json) -> Option<String> {
    Some(match tool {
        "act" => match semantic::Verb::parse(&arg_s(a, "action", "")) {
            Some(v) => v.label().into(),
            None if a.get("option").is_some_and(Json::is_string) => "selecting".into(),
            None => "clicking".into(),
        },
        "click" => "clicking".into(),
        "focus" => "focusing".into(),
        "key" => format!("pressing {}", arg_s(a, "combo", "a key")),
        "type_text" | "set_text" => "typing".into(),
        "mouse" => "using the mouse".into(),
        "drag" => "dragging".into(),
        "scroll" => "scrolling".into(),
        "activate_window" => "switching windows".into(),
        "move_window" => "arranging windows".into(),
        "close_window" => "closing a window".into(),
        "menu" => "using a menu".into(),
        "clipboard_set" => "copying".into(),
        "launch" => format!("launching {}", arg_s(a, "app", "an app")),
        "file_dialog" => "choosing a file".into(),
        _ => return None,
    })
}
