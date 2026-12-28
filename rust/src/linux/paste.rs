//! Typing through the clipboard, and putting back what it held; inserting at
//! the caret.

use std::time::Duration;

use tokio::io::AsyncWriteExt;

use crate::backend::R;
use crate::linux::{LinuxBackend, atspi, clipboard};

/// How old the active-app check before `type_text` may be for the
/// accessibility insert to trust it.
const INSERT_ACTIVE_AGE: Duration = Duration::from_secs(1);

/// How long the app in front may take to read a paste after ctrl+v before
/// the clipboard is left holding the pasted text instead of being put back.
/// Apps read it while handling the key, within a few ms when idle; one that
/// reads later would get the restored clipboard and paste the user's text.
const PASTE_READ_WAIT: Duration = Duration::from_secs(1);

/// Make `text` the clipboard again after a paste; a note when that failed.
async fn put_back(text: Vec<u8>, secret: bool) -> String {
    match clipboard::own(&text, secret).await {
        Ok(()) => String::new(),
        Err(e) => format!("; the clipboard could not be put back ({e})"),
    }
}

/// Puts back the text the clipboard held before a paste when the paste is
/// dropped before it did (its call cancelled between the offer and the
/// read): else the clipboard keeps the typed text. `restore` makes text the
/// clipboard without awaiting (`clipboard::own_now`).
pub(super) struct PutBack {
    pub(super) saved: Option<(Vec<u8>, bool)>,
    pub(super) restore: fn(&[u8], bool) -> bool,
}

impl PutBack {
    /// What is left to put back; the guard then does nothing.
    pub(super) fn take(&mut self) -> Option<(Vec<u8>, bool)> {
        self.saved.take()
    }
}

impl Drop for PutBack {
    fn drop(&mut self) {
        if let Some((bytes, secret)) = self.saved.take() {
            (self.restore)(&bytes, secret);
        }
    }
}

impl LinuxBackend {
    /// Paste `text` with ctrl+v through the clipboard, then put back the
    /// text the clipboard held, once the app in front has read the paste
    /// (restoring earlier would let it paste the old text), or at once
    /// when the call is cancelled half-way (`PutBack`). Images, files
    /// and other non-text contents are not put back; the note says so.
    pub(super) async fn paste(&self, text: &str) -> R<String> {
        // The text to put back moves into the guard, which puts it back if
        // the call is cancelled half-way.
        let mut back = PutBack {
            saved: None,
            restore: clipboard::own_now,
        };
        let saved = match clipboard::save().await {
            clipboard::Saved::Text { bytes, secret } => {
                back.saved = Some((bytes, secret));
                None
            }
            other => Some(other),
        };
        let Ok(mut source) = clipboard::PasteSource::start(text).await else {
            // No data-control: wl-copy, and no way to see the paste read
            // or put the clipboard back.
            back.take();
            set_clipboard(text).await?;
            self.input.press_combo("ctrl+v").await?;
            return Ok("; the clipboard now holds the typed text".into());
        };
        let since = std::time::Instant::now();
        if let Err(e) = self.input.press_combo("ctrl+v").await {
            // Nothing was pasted: safe to put the clipboard back now.
            if let Some((bytes, secret)) = back.take() {
                put_back(bytes, secret).await;
            }
            return Err(e);
        }
        let read = source.wait_read(since, PASTE_READ_WAIT).await;
        Ok(match (saved, back.take()) {
            (Some(clipboard::Saved::Nothing(why)), _) => {
                format!("; the clipboard now holds the typed text (not put back: {why})")
            }
            (_, Some(_)) if !read => "; the paste was not read within 1 s, so the clipboard \
                 was not put back"
                .into(),
            (_, Some((bytes, secret))) => put_back(bytes, secret).await,
            // Empty before.
            (_, None) => String::new(),
        })
    }

    /// Type by inserting at the caret of the focused element through
    /// AT-SPI, like a paste but without the clipboard or key events: a
    /// selection is replaced, newlines and any Unicode go in as they are,
    /// and calls arrive in order because each insert is synchronous. As with
    /// a paste, no auto-indent, auto-brackets or completion run; unlike a
    /// paste, replacing a selection takes two undo steps, only the primary
    /// cursor of a multi-cursor edit gets the text, overwrite mode and
    /// Kate's vi normal mode are bypassed.
    ///
    /// Only for Qt multi-line editors (Kate's view, QTextEdit,
    /// QPlainTextEdit), whose InsertText edits through a text cursor; Qt
    /// line edits implement it with setText, which drops their undo history
    /// and skips textEdited, so they get the paste. The focused element is
    /// known from focus events and from reads that found it focused.
    /// Ok(false) when it does not apply and nothing was changed.
    pub(super) async fn insert_at_caret(&self, text: &str) -> R<bool> {
        let a11y = &self.a11y;
        let Some(target) = a11y.focus_hint() else {
            return Ok(false);
        };
        // `type_text` runs right after the caller checked the active app.
        if a11y.recent_active_bus(INSERT_ACTIVE_AGE).as_deref() != Some(&*target.bus) {
            return Ok(false);
        }
        // Qt's offsets and lengths count UTF-16 units.
        let len = text.encode_utf16().count();
        let Ok(len) = i32::try_from(len) else {
            return Ok(false);
        };
        let (toolkit, states, ifaces, count, selection, caret) = tokio::join!(
            self.toolkit(&target.bus),
            a11y.states(&target),
            a11y.interfaces(&target),
            a11y.char_count(&target),
            a11y.selection(&target),
            a11y.caret(&target)
        );
        let st = states.unwrap_or(0);
        let bit = |b: u32| st & (1u64 << b) != 0;
        if toolkit != "Qt"
            || !bit(atspi::FOCUSED)
            || !bit(atspi::EDITABLE)
            || !bit(atspi::MULTI_LINE)
            || !ifaces.iter().any(|i| i == "org.a11y.atspi.EditableText")
        {
            return Ok(false);
        }
        let (Ok(count), Ok(selection), Ok(caret)) = (count, selection, caret) else {
            return Ok(false);
        };
        // Typing replaces the selection.
        let (at, removed) = match selection {
            Some((start, end)) => {
                if !a11y.delete_text(&target, start, end).await.unwrap_or(false) {
                    return Ok(false);
                }
                (start, end - start)
            }
            None => (caret, 0),
        };
        let inserted = a11y
            .insert_text(&target, at, text, len)
            .await
            .unwrap_or(false);
        // Normally `len`; an editor may normalise text (line endings).
        let grown = a11y.char_count(&target).await? - (count - removed);
        if grown <= 0 {
            if grown == 0 && !inserted {
                // Nothing went in (read-only document?): let the paste try.
                return Ok(false);
            }
            return Err("inserting text through accessibility gave an unexpected result".into());
        }
        // Later calls continue at the caret, so it must follow the text.
        if a11y.caret(&target).await.ok() != Some(at + grown) {
            a11y.set_caret(&target, at + grown).await?;
        }
        Ok(true)
    }
}

/// Paste instead of typing key by key: works with any layout and Unicode.
/// In-process when the compositor offers data-control, else through wl-copy.
pub(super) async fn set_clipboard(text: &str) -> R<()> {
    if clipboard::own(text.as_bytes(), false).await.is_ok() {
        return Ok(());
    }
    wl_copy(text).await
}

async fn wl_copy(text: &str) -> R<()> {
    let mut child = tokio::process::Command::new("wl-copy")
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|e| format!("wl-copy: {e}"))?;
    let mut stdin = child.stdin.take().ok_or("wl-copy: no stdin")?;
    stdin
        .write_all(text.as_bytes())
        .await
        .map_err(|e| format!("wl-copy: {e}"))?;
    drop(stdin);
    // wl-copy's parent exits only once the compositor has the selection.
    let status = child.wait().await.map_err(|e| format!("wl-copy: {e}"))?;
    if !status.success() {
        return Err(format!("wl-copy failed: {status}"));
    }
    Ok(())
}
