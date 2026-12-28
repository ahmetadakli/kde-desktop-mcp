//! Notes a reply ends with: the active window, the focus, a window change.

use crate::backend::{Backend, Focused};
use crate::render;
use crate::server::Server;
use crate::server::call::note_step_element;
use crate::server::tools::type_text::TEXT_SINKS;

tokio::task_local! {
    /// The focus a step of the running batch reported last, so later steps
    /// with the same focus say "(unchanged)" instead of describing it again.
    pub(crate) static BATCH_FOCUS: std::cell::RefCell<Option<String>>;
}

impl<B: Backend> Server<B> {
    /// What is on screen, for a reply that found nothing or failed: the
    /// active window and the focused element, so the next call can be
    /// planned without a screenshot. Windows of apps not allowed are not
    /// named.
    pub(crate) async fn where_note(&self) -> String {
        let (print, focus) = tokio::join!(self.fingerprint(), self.focus_note(false));
        let window = match print.window {
            Some((app, title)) if self.is_allowed(&app) => {
                format!("active window {} [{app}]", render::short_title(&title))
            }
            Some((app, _)) => format!("active window of '{app}' (not allowed)"),
            None => "no active window".into(),
        };
        format!("\nnow: {window}{focus}")
    }

    /// "; active window now '…'" when the window in front is not the one
    /// last seen (after an input that was not asked to `observe`): the
    /// cheap part of the effect line, without waiting.
    pub(crate) async fn window_change_note(&self) -> String {
        let Some(now) = self.active_title().await else {
            return String::new();
        };
        let mut last = self.seen_active.lock().await;
        let first = last.is_none();
        if last.as_deref() == Some(now.as_str()) {
            return String::new();
        }
        *last = Some(now.clone());
        // Nothing seen before to compare with: no change to report.
        if first {
            return String::new();
        }
        format!("; active window now {}", render::short_title(&now))
    }

    /// Title of the active window, if any.
    pub(crate) async fn active_title(&self) -> Option<String> {
        self.b
            .list_apps()
            .await
            .into_iter()
            .flat_map(|a| a.windows)
            .find(|w| w.active)
            .map(|w| w.title)
    }

    /// "; focus: [id] role "name"" for the element now holding focus, so a
    /// key or typed text that went somewhere unexpected shows at once. With
    /// `typing`, warns when that element does not take text. The backend
    /// names the app the element belongs to (it may differ from the one the
    /// input was sent to, when the input moved focus); nothing is reported,
    /// and no id issued, unless that app is allowed.
    pub(crate) async fn focus_note(&self, typing: bool) -> String {
        let mut focused = self.b.focused().await;
        // Focus events arrive after the input: read it once they did.
        let near: Vec<B::Id> = focused.iter().map(|f| f.id.clone()).collect();
        if self.settle(&near).await {
            focused = self.b.focused().await;
        }
        let Some(Focused { id, info, app }) = focused else {
            return String::new();
        };
        if !self.is_allowed(&app) {
            return String::new();
        }
        let rid = self.add_ref(&id, &info, &app.to_lowercase()).await;
        note_step_element(rid, false);
        let desc = render::describe_focused(&info, rid);
        // In a batch, focus that stayed put is not described again.
        let same = BATCH_FOCUS
            .try_with(|last| last.replace(Some(desc.clone())).as_deref() == Some(desc.as_str()))
            .unwrap_or(false);
        let mut note = if same {
            format!("; focus: [{rid}] (unchanged)")
        } else {
            format!("; focus: {desc}")
        };
        if typing && !info.states.contains(&"editable") && !TEXT_SINKS.contains(&info.role.as_str())
        {
            // A role NOT_TEXT_ROLES does not name: it may or may not.
            note.push_str(" (not an editable field: check where the text went)");
        }
        note
    }
}
