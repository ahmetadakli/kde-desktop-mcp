//! `set_text`: writes a field and reads it back.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;
use crate::server::args::req_s;
use crate::server::call::refusal;
use crate::server::locate::Target;
use crate::server::waits::{SET_TEXT_VERIFY, wait_for};
use crate::{delivery, policy};

/// How long a focus request (or a click) may take to show before
/// `take_focus` tries the next way: Gecko reports focus from the page's
/// process, at times well after the backend's own short wait.
const FOCUS_LATE: Duration = Duration::from_millis(300);

/// Whether a field's contents equal what was written, ignoring CRLF vs LF
/// and a trailing newline the widget may add.
pub(crate) fn written_matches(written: &str, now: &str) -> bool {
    let norm = |t: &str| t.replace("\r\n", "\n").trim_end_matches('\n').to_string();
    norm(written) == norm(now)
}

/// How `Server::write_text` got the text in.
pub(crate) enum Written {
    /// Through the text interface.
    Set,
    /// Typed: the element had no text interface.
    Typed,
    /// The text interface refused it.
    Refused,
}

/// The reply when a written field holds something else than `text`:
/// `not_typed` why it was not typed instead. The write went out and
/// changed the field (`delivery::SENT_CHANGED`): no "maybe sent".
fn written_mismatch(now: &str, text: &str, how: &str, not_typed: Option<&str>) -> String {
    let why = match text.trim_end_matches('\n').contains('\n') && !now.contains('\n') {
        true => "it holds no line break: a single-line field takes none",
        false => "it may limit or reformat input",
    };
    let not_typed = match not_typed {
        Some(n) => format!("; not typed instead: {n}"),
        None => String::new(),
    };
    format!(
        "written, but the field now holds {} ({} chars, {} asked{how}); {why}{not_typed}; {}",
        shown_value(now),
        now.chars().count(),
        text.chars().count(),
        delivery::SENT_CHANGED
    )
}

/// How a field's value differs from the text written into it, when
/// `written_matches` says it does (see `text_fit`).
#[derive(Debug, PartialEq)]
pub(crate) enum Fit {
    /// The same letters and digits, in the same order: the field only
    /// spaced, punctuated or cased them ("0555 123 45 67").
    Formatted,
    /// A mask: it left out characters of a kind it holds none of (the
    /// letters typed into a phone number); with them.
    Filtered(String),
    /// Anything else: empty, cut short, other characters.
    Wrong,
}

impl<B: Backend> Server<B> {
    pub(crate) async fn set_text(&self, a: &Json) -> R<String> {
        let text = req_s(a, "text")?;
        let t = self.target(a).await?;
        if t.protected() && !self.passwords_allowed(&t.app) {
            return Err(t.reply(&self.password_refusal("set_text", &t.app)));
        }
        if t.protected() {
            return match self.write_text(&t.id, &text, false).await? {
                Written::Refused => Ok(t.reply("failed")),
                _ => Ok(t.reply("ok (password field: contents cannot be read back)")),
            };
        }
        // What the field held, to tell a write that changed nothing.
        let limit = text.chars().count() + 64;
        let before = self.b.full_text(&t.id, limit).await.ok();
        // Firefox reports success for accessibility writes and changes
        // nothing. Retype through the keyboard when the element takes focus;
        // never with a newline, which Enter would turn into a submit.
        let retypable = !text.contains('\n');
        let key = self.b.app_key(&t.id);
        // Gecko on Linux: every set_text into it had to be typed, so its
        // write is not tried at all. Elsewhere: once a write did nothing.
        let gecko =
            retypable && cfg!(target_os = "linux") && self.b.toolkit_of(&t.id).await == "gecko";
        let inert = gecko
            || match &key {
                Some(k) if retypable => self.inert_writes.lock().await.contains(k),
                _ => false,
            };
        let mut how = "";
        // Why the keyboard could not be used, and whether it was.
        let mut not_typed: Option<String> = None;
        let mut keyboard = false;
        let pre = delivery::so_far();
        if inert {
            let (r, wrote) = delivery::track(self.retype(&t.id, &text, false)).await;
            keyboard = wrote;
            match r {
                Ok(()) => {
                    how = if gecko {
                        "; typed: accessibility writes have no effect in Gecko apps"
                    } else {
                        "; typed, the accessibility write had no effect"
                    };
                    let seen = self.read_back(&t.id, &text, SET_TEXT_VERIFY).await;
                    return self.set_outcome(&t, &text, seen, &before, how, None, keyboard, pre);
                }
                Err(why) if gecko => {
                    let seen = self.read_back(&t.id, &text, Duration::ZERO).await;
                    return self.set_outcome(
                        &t,
                        &text,
                        seen,
                        &before,
                        "",
                        Some(why),
                        keyboard,
                        pre,
                    );
                }
                // Could not retype: try the write after all, with its usual
                // time to show.
                Err(why) => not_typed = Some(why),
            }
        }
        let typed = match self.write_text(&t.id, &text, false).await? {
            Written::Refused => return Ok(t.reply("failed")),
            Written::Set => false,
            Written::Typed => true,
        };
        if typed {
            let how = "; typed: the element has no text interface";
            let seen = self.read_back(&t.id, &text, SET_TEXT_VERIFY).await;
            return self.set_outcome(&t, &text, seen, &before, how, None, true, pre);
        }
        let mut seen = self.read_back(&t.id, &text, SET_TEXT_VERIFY).await;
        if matches!(&seen, Ok(Some(_))) && retypable && not_typed.is_none() {
            let (r, wrote) = delivery::track(self.retype(&t.id, &text, false)).await;
            keyboard |= wrote;
            match r {
                Ok(()) => {
                    how = "; typed, the accessibility write had no effect";
                    seen = self.read_back(&t.id, &text, SET_TEXT_VERIFY).await;
                    if let (Ok(None), Some(k)) = (&seen, key) {
                        self.inert_writes.lock().await.insert(k);
                    }
                }
                Err(why) => not_typed = Some(why),
            }
        } else if !retypable {
            not_typed =
                Some("text with a line break is never typed (Enter could submit it)".into());
        }
        self.set_outcome(&t, &text, seen, &before, how, not_typed, keyboard, pre)
    }

    /// set_text's reply once the field was read back (`seen`, see
    /// `read_back`): `before` what it held first, `how` it was written,
    /// `not_typed` why typing it was not possible, `keyboard` whether keys
    /// (or focus) went out, `pre` whether the call had written anything
    /// before set_text's own write. A field left as it was says "nothing
    /// changed", and when only an accessibility write it ignored went out,
    /// the reply says nothing was sent: a retry is safe.
    #[allow(clippy::too_many_arguments)]
    fn set_outcome(
        &self,
        t: &Target<B::Id>,
        text: &str,
        seen: R<Option<String>>,
        before: &Option<String>,
        how: &str,
        not_typed: Option<String>,
        keyboard: bool,
        pre: bool,
    ) -> R<String> {
        let now = match seen {
            Ok(None) => return Ok(t.reply(&format!("ok (verified{how})"))),
            Err(e) => return Ok(t.reply(&format!("ok (not verified: {e}{how})"))),
            Ok(Some(now)) => now,
        };
        let counts = format!(
            "{} chars, {} asked{how}",
            now.chars().count(),
            text.chars().count()
        );
        match text_fit(text, &now) {
            Fit::Formatted => {
                let shown = shown_value(&now);
                return Ok(t.reply(&format!(
                    "ok (verified; the field formatted it as {shown}: {counts})"
                )));
            }
            // Only when the write changed the field: one that still holds
            // what it held ignored the write, whatever it would drop.
            Fit::Filtered(dropped) if before.as_deref() != Some(now.as_str()) => {
                let shown = shown_value(&now);
                return Ok(t.reply(&format!(
                    "ok with a warning: the field dropped {dropped:?}, which it does not \
                     accept; it holds {shown} ({counts})"
                )));
            }
            Fit::Filtered(_) | Fit::Wrong => {}
        }
        if before.as_deref() != Some(now.as_str()) {
            return Err(t.reply(&written_mismatch(&now, text, how, not_typed.as_deref())));
        }
        let shown = shown_value(&now);
        let what = match (not_typed, keyboard) {
            (Some(why), _) => format!("it could not be typed: {why}"),
            (None, true) => format!("typing it changed nothing{how}"),
            (None, false) => "the accessibility write had no effect".into(),
        };
        if !keyboard {
            delivery::ignored(pre);
        }
        Err(t.reply(&format!(
            "{what}; the field still holds {shown}: nothing changed"
        )))
    }

    /// Write `text` into an element: through its text interface, else, for an
    /// editable element without one (Qt's editable combo boxes, e.g. a KDE
    /// file dialog's name field), by focusing it, selecting all and typing.
    /// Text with a newline is never typed: Enter would submit. Err when it
    /// is neither, or typing could not start (nothing typed then).
    /// `front_checked`: the caller made sure the window in front is the
    /// one to type into (file_dialog: a portal dialog an allowed app
    /// opened, itself not on the allowlist), so typing skips the check that
    /// the active window's app is allowed.
    pub(crate) async fn write_text(
        &self,
        id: &B::Id,
        text: &str,
        front_checked: bool,
    ) -> R<Written> {
        match self.b.set_text(id, text).await {
            Ok(true) => Ok(Written::Set),
            Ok(false) => Ok(Written::Refused),
            Err(e) => {
                let editable = self.b.info(id, 0).await.states.contains(&"editable");
                if text.contains('\n') || !editable {
                    return Err(e);
                }
                match self.retype(id, text, front_checked).await {
                    Ok(()) => Ok(Written::Typed),
                    Err(why) => Err(format!("{e}, and it could not be typed: {why}")),
                }
            }
        }
    }

    /// Ok(None) once the element holds `text` (polled for up to `patience`,
    /// as some toolkits apply a change a moment later), else Ok(Some(what
    /// it holds)).
    pub(crate) async fn read_back(
        &self,
        id: &B::Id,
        text: &str,
        patience: Duration,
    ) -> R<Option<String>> {
        let limit = text.chars().count() + 64;
        let start = Instant::now();
        loop {
            let now = self.b.full_text(id, limit).await?;
            if written_matches(text, &now) {
                return Ok(None);
            }
            if start.elapsed() >= patience {
                return Ok(Some(now));
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    /// Focus the element, select all and type `text` (empty: delete the
    /// selection); Err(why) when the window in front is not one to type
    /// into or the element would not take focus (nothing typed then), or
    /// a key failed. Runs under the input lock `set_text` (an INPUT_TOOLS
    /// entry) holds.
    async fn retype(&self, id: &B::Id, text: &str, front_checked: bool) -> R<()> {
        if !front_checked && let Err(e) = self.require_input_front().await {
            return Err(e);
        }
        if !self.take_focus(id).await {
            return Err(
                "it would not take the keyboard focus (not the field itself? find it \
                 by role, e.g. role \"text\")"
                    .into(),
            );
        }
        self.b.press_combo("ctrl+a").await?;
        if text.is_empty() {
            // Typing nothing leaves the selection: delete it.
            self.b.press_combo("backspace").await
        } else {
            self.b.type_text(text).await.map(|_| ())
        }
    }

    /// Give `id` the keyboard focus for typing into it: the backend's
    /// focus request (`try_focus`); then, as Gecko moves focus in the page's
    /// own process and may report it later than the backend waits (or a
    /// request lands while the document takes focus back), a while for it
    /// to show and a second request; last, for an editable element, a
    /// click on its centre, when its window is in front and the point is
    /// not the agent's own. Whether it holds the focus in the end.
    async fn take_focus(&self, id: &B::Id) -> bool {
        if matches!(self.b.try_focus(id).await, Ok(Some(_))) || self.b.is_focused(id).await {
            return true;
        }
        if wait_for(FOCUS_LATE, || self.b.is_focused(id)).await {
            return true;
        }
        if matches!(self.b.try_focus(id).await, Ok(Some(_)))
            || wait_for(FOCUS_LATE, || self.b.is_focused(id)).await
        {
            return true;
        }
        // Only a field is clicked: a click on a button would press it.
        if !self.b.info(id, 0).await.states.contains(&"editable") {
            return false;
        }
        let Ok((x, y)) = self.b.element_center(id).await else {
            return false;
        };
        if self.guard_point(x as i64, y as i64).await.is_err()
            || self
                .b
                .pointer(x as i64, y as i64, "left", 1, 0)
                .await
                .is_err()
        {
            return false;
        }
        wait_for(FOCUS_LATE, || self.b.is_focused(id)).await
    }

    /// Why a password field is not filled in, and how the user can allow it.
    pub(crate) fn password_refusal(&self, tool: &str, app: &str) -> String {
        refusal(format!(
            "{tool} refused: the target is a password field. Ask the user to type it \
             themselves; only they can allow agents to fill in passwords ('passwords: {app}' \
             in {}, or {}=1)",
            self.allow_file.display(),
            policy::PASSWORDS_ENV
        ))
    }
}

/// `Fit` of the field value `now` for the text `asked`. Spaces, '(', ')',
/// '/' and a '-' between two letters or digits are formatting; '.', ',',
/// a leading '-' and every other character count (1.5 is not 15, -5 not
/// 5). Characters are compared ignoring case. A value holding the asked
/// characters minus some is a mask only when every one left out is of a
/// kind (digit, letter, other) the value holds none of, and none is a '.',
/// ',' or '-', which change a number, and not all of them come after the
/// last one kept: a field that dropped "abc" from "0555abc12" takes digits
/// only, while "abc" for "abcdef" or "username" for "username2024" was cut
/// short (a length limit), which stays an error.
pub(crate) fn text_fit(asked: &str, now: &str) -> Fit {
    fn core(s: &str) -> Vec<char> {
        let chars: Vec<char> = s.chars().collect();
        let mut out = Vec::new();
        for (i, &c) in chars.iter().enumerate() {
            let between = i > 0
                && chars[i - 1].is_alphanumeric()
                && chars.get(i + 1).is_some_and(|n| n.is_alphanumeric());
            let format = c.is_whitespace() || matches!(c, '(' | ')' | '/') || (c == '-' && between);
            if !format {
                out.push(c);
            }
        }
        out
    }
    fn same(a: char, b: char) -> bool {
        a == b || a.to_lowercase().eq(b.to_lowercase())
    }
    fn kind(c: char) -> u8 {
        if c.is_numeric() {
            0
        } else if c.is_alphabetic() {
            1
        } else {
            2
        }
    }
    let (a, n) = (core(asked), core(now));
    if n.is_empty() {
        return Fit::Wrong;
    }
    if a.len() == n.len() && a.iter().zip(&n).all(|(x, y)| same(*x, *y)) {
        return Fit::Formatted;
    }
    let mut kept = n.iter().peekable();
    let mut dropped = String::new();
    for &c in &a {
        match kept.peek() {
            Some(&&k) if same(c, k) => {
                kept.next();
            }
            _ => dropped.push(c),
        }
    }
    let cut_short = n.len() < a.len() && n.iter().zip(&a).all(|(k, c)| same(*k, *c));
    let mask = kept.peek().is_none()
        && !cut_short
        && !dropped.is_empty()
        && !dropped.contains(['.', ',', '-'])
        && !dropped
            .chars()
            .any(|d| n.iter().any(|k| kind(*k) == kind(d)));
    if mask {
        Fit::Filtered(dropped)
    } else {
        Fit::Wrong
    }
}

/// A field's value as a reply quotes it: its first 120 characters.
fn shown_value(now: &str) -> String {
    let shown: String = now.chars().take(120).collect();
    let more = if now.chars().count() > 120 { "…" } else { "" };
    format!("{shown:?}{more}")
}
