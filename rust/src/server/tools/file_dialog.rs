//! `file_dialog`: fills in an Open or Save dialog.

use std::time::{Duration, Instant};

use serde_json::Value as Json;

use crate::backend::{Backend, FileDialog, R};
use crate::render;
use crate::server::Server;
use crate::server::args::{arg_s, req_s};
use crate::server::call::refusal;
use crate::server::paths::{expand_path, home_dir};
use crate::server::tools::set_text::Written;
use crate::server::waits::{SET_TEXT_VERIFY, wait_for, wait_ms};

/// Apps whose file dialogs serve other apps (the desktop portal): one of
/// theirs is only filled in for the allowed app it belongs to.
const PORTAL_APPS: [&str; 1] = ["xdg-desktop-portal-kde"];

/// How long file_dialog waits for the default button to become enabled
/// after the path was written.
const ACCEPT_ENABLE_WAIT: Duration = Duration::from_millis(1000);

impl<B: Backend> Server<B> {
    /// Fill in the active file Open/Save dialog of an allowed app: write the
    /// path into its file name field, press its default button and wait for
    /// it to close. Nothing else in the dialog (or the portal) is exposed.
    pub(crate) async fn file_dialog(&self, a: &Json) -> R<String> {
        let action = arg_s(a, "action", "open").to_lowercase();
        let path = expand_path(&req_s(a, "path")?, home_dir().as_deref())?;
        check_dialog_path(&path, &action)?;
        let (limit_ms, note) = wait_ms(a, "timeout_ms", 5000);
        self.b.enable().await;
        let d = self.b.active_file_dialog().await?;
        let allowed = self.allowed();
        let owner = file_dialog_owner(&d, &allowed)
            .map_err(|e| refusal(format!("{e} (allowlist: {})", self.allow_file.display())))?;
        self.permit(&owner).await?;
        self.guard_front().await?;
        let mut text = path.display().to_string();
        if cfg!(windows) {
            // `~/x` joined to the profile folder; the dialog's own form.
            text = text.replace('/', "\\");
        }
        // file_dialog found the dialog in front and checked whose it is.
        if matches!(
            self.write_text(&d.field, &text, true).await?,
            Written::Refused
        ) {
            return Err("the file name field refused the path".into());
        }
        if let Some(now) = self.read_back(&d.field, &text, SET_TEXT_VERIFY).await? {
            return Err(format!(
                "the file name field holds {now:?} instead of the path; nothing was chosen"
            ));
        }
        // The default button (Open/Save) gets its Press action once the
        // dialog accepts the name; pressing it sends no keyboard input.
        let mut how = "pressed the default button";
        let press = match &d.accept {
            Some(btn) => {
                let start = Instant::now();
                let mut names = self.b.actions(btn).await;
                while names.is_empty() && start.elapsed() < ACCEPT_ENABLE_WAIT {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    names = self.b.actions(btn).await;
                }
                names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case("press"))
                    .or((!names.is_empty()).then_some(0))
            }
            None => None,
        };
        match (press, &d.accept) {
            (Some(i), Some(btn)) => {
                self.b.do_action(btn, i).await?;
            }
            _ => {
                // Enter in the field accepts too; only while that same
                // dialog is still in front, and the field holds the focus.
                let now = self.b.active_file_dialog().await?;
                if now.window != d.window {
                    return Err("the file dialog is no longer the active window".into());
                }
                if !matches!(self.b.try_focus(&d.field).await, Ok(Some(_)))
                    && !self.b.is_focused(&d.field).await
                {
                    return Err("could not focus the file name field to press Enter".into());
                }
                self.b.press_combo("enter").await?;
                how = "pressed Enter in the file name field";
            }
        }
        let start = Instant::now();
        let closed = wait_for(Duration::from_millis(limit_ms), || async {
            !self.b.info(&d.window, 0).await.showing
        })
        .await;
        let ms = start.elapsed().as_millis();
        if !closed {
            let shows = match self.b.file_dialog_prompt(&d.window).await {
                Some(t) => format!(
                    "it shows {} in front (an overwrite confirmation or an error), \
                     left unanswered",
                    render::py_repr(&t)
                ),
                None => "it may ask to confirm overwriting a file, or show an error".into(),
            };
            return Err(format!(
                "wrote {text} and {how}, but the dialog is still open after {ms} ms{note}: {shows}"
            ));
        }
        *self.last_active.lock().await = self.active_title().await;
        Ok(format!(
            "chose {text} in {owner}'s {action} dialog ({how}); dialog closed after {ms} ms{note}"
        ))
    }
}

/// The allowed app a file dialog belongs to, or why it may not be filled
/// in. An allowed app's own (in-process) dialog is that app's. A portal
/// dialog belongs to the transient parent KWin reports for it (the window
/// the requesting app exported); without one it is refused, as its title
/// alone could be made to name any window.
pub(crate) fn file_dialog_owner<Id>(d: &FileDialog<Id>, allowed: &[String]) -> R<String> {
    let app = d.app.to_lowercase();
    if allowed.contains(&app) {
        return Ok(app);
    }
    if !PORTAL_APPS.contains(&app.as_str()) {
        return Err(format!(
            "the active file dialog belongs to '{}', which is not allowed",
            d.app
        ));
    }
    if let Some(parent) = &d.parent {
        let parent = parent.to_lowercase();
        return if allowed.contains(&parent) {
            Ok(parent)
        } else {
            Err(format!(
                "the active file dialog was opened by '{}', which is not allowed",
                if parent.is_empty() {
                    "unknown"
                } else {
                    &parent
                }
            ))
        };
    }
    Err(format!(
        "the active file dialog ({}) names no parent window, so it cannot be tied to an allowed app",
        render::py_repr(d.titles.first().map(String::as_str).unwrap_or(""))
    ))
}

/// Check `path` can be what an Open or Save dialog returns: an existing
/// file (or folder) to open, a name in an existing folder to save.
pub(crate) fn check_dialog_path(path: &std::path::Path, action: &str) -> R<()> {
    match action {
        "open" if !path.exists() => Err(format!("{} does not exist", path.display())),
        "save" if path.is_dir() => Err(format!("{} is a folder", path.display())),
        "save" if !path.parent().is_some_and(|p| p.is_dir()) => {
            Err(format!("the folder of {} does not exist", path.display()))
        }
        "open" | "save" => Ok(()),
        other => Err(format!("action must be open or save, not '{other}'")),
    }
}
