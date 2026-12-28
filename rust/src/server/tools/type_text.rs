//! `type_text`, and which elements take typed text.

use serde_json::Value as Json;

use crate::backend::{Backend, Info, R};
use crate::render;
use crate::server::Server;
use crate::server::args::req_s;

/// Roles that take typed text without the editable state.
pub(crate) const TEXT_SINKS: [&str; 2] = ["terminal", "console"];

/// Roles that take no typed text unless the platform marks them editable:
/// type_text refuses them before sending anything. Not lists, tables,
/// trees and their items (typing selects an entry, fills a spreadsheet's
/// cell), panels and fillers (an app's own widget), documents and windows
/// (an app whose focus the platform does not tell).
const NOT_TEXT_ROLES: [&str; 23] = [
    "push button",
    "button",
    "toggle button",
    "check box",
    "radio button",
    "link",
    "hyperlink",
    "menu item",
    "check menu item",
    "radio menu item",
    "page tab",
    "tab item",
    "section",
    "paragraph",
    "heading",
    "label",
    "static",
    "image",
    "separator",
    "tool bar",
    "status bar",
    "landmark",
    "article",
];

impl<B: Backend> Server<B> {
    pub(crate) async fn type_text(&self, a: &Json) -> R<String> {
        let text = req_s(a, "text")?;
        let app = self.require_input_front().await?;
        // A trailing newline is pressed as Enter: inserted or pasted, it
        // does not submit a single-line field (a browser's address bar, a
        // search box). Newlines inside the text stay text.
        let body = text.trim_end_matches('\n');
        let enters = text.len() - body.len();
        if let Some(f) = self.b.focused().await {
            if render::is_protected_role(&f.info.role) && !self.passwords_allowed(&f.app) {
                return Err(self.password_refusal("type_text", &f.app.to_lowercase()));
            }
            // Text for an element that takes none would go nowhere, or
            // (pasted) stay on the clipboard: a 662-char message went to a
            // chat app's search results this way. Only when the focus is
            // the app's in front (not one left from before a switch).
            if !body.is_empty()
                && f.app.eq_ignore_ascii_case(&app)
                && self.is_allowed(&f.app)
                && !takes_text(&f.info)
            {
                let rid = self.add_ref(&f.id, &f.info, &f.app.to_lowercase()).await;
                return Err(format!(
                    "the focus is on {}, which takes no text; nothing sent. Focus the text \
                     field first (click or focus it, or key tab), then type; key sends \
                     shortcuts",
                    render::describe_focused(&f.info, rid)
                ));
            }
        }
        let note = match body.is_empty() {
            true => String::new(),
            false => self.b.type_text(body).await?,
        };
        for i in 0..enters {
            if i > 0 || !body.is_empty() {
                self.gate(true).await?;
            }
            self.b.press_combo("enter").await?;
        }
        let pressed = match enters {
            0 => String::new(),
            1 => ", then pressed Enter".into(),
            n => format!(", then pressed Enter x{n}"),
        };
        let focus = self.focus_note(true).await;
        Ok(format!(
            "typed {} chars into {app}{pressed}{focus}{note}",
            body.chars().count()
        ))
    }
}

/// Whether typed text may go into `info`: marked editable, a terminal
/// (TEXT_SINKS), or of a role not known to take no text (NOT_TEXT_ROLES).
fn takes_text<Id>(info: &Info<Id>) -> bool {
    let role = info.role.as_str();
    info.states.contains(&"editable")
        || TEXT_SINKS.contains(&role)
        || !NOT_TEXT_ROLES.contains(&role)
}
