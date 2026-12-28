//! The parts of KDE's file dialog.

use crate::linux::atspi::Obj;
use crate::linux::{LinuxBackend, atspi};

pub(super) const NOT_A_FILE_DIALOG: &str = "the active window is not a KDE file dialog";

/// Roles holding rows of data (files, places) or tool buttons, never the
/// dialog's form fields: not walked when looking for them.
const DIALOG_SKIP: [&str; 6] = ["list", "tree", "table", "tree table", "tool bar", "menu"];

/// Nodes looked at when searching a dialog for its fields (KFileWidget's
/// form has about 60 outside the skipped lists).
const DIALOG_MAX_NODES: usize = 400;

impl LinuxBackend {
    /// The file name field and default button of a KDE file dialog window,
    /// read level by level below `window` (showing nodes only).
    pub(super) async fn file_dialog_parts(&self, window: &Obj) -> (Option<Obj>, Option<Obj>) {
        let a11y = &self.a11y;
        let (mut field, mut accept) = (None, None);
        let mut level = vec![window.clone()];
        let mut seen = 0;
        while !level.is_empty() && seen < DIALOG_MAX_NODES && (field.is_none() || accept.is_none())
        {
            seen += level.len();
            let nodes = futures_util::future::join_all(level.iter().map(|o| async move {
                let (role, states, id, kids) = tokio::join!(
                    a11y.role(o),
                    a11y.states(o),
                    a11y.accessible_id(o),
                    a11y.children(o)
                );
                (o.clone(), role, states.unwrap_or(0), id, kids)
            }))
            .await;
            level = Vec::new();
            for (o, role, st, id, kids) in nodes {
                if !atspi::has(st, atspi::SHOWING) {
                    continue;
                }
                if field.is_none() && atspi::has(st, atspi::EDITABLE) && is_file_name_field(&id) {
                    field = Some(o.clone());
                }
                if accept.is_none()
                    && atspi::has(st, atspi::IS_DEFAULT)
                    && is_file_dialog_button(&id)
                {
                    accept = Some(o.clone());
                }
                if !DIALOG_SKIP.contains(&role.as_str()) {
                    level.extend(kids);
                }
            }
        }
        (field, accept)
    }
}

/// KFileWidget's file name field: the line edit of its location combo box
/// (the "Name:" row at the bottom), not the one of the URL navigator at the
/// top. Qt builds accessible ids from object and class names, so this does
/// not depend on the language.
pub(super) fn is_file_name_field(id: &str) -> bool {
    // Qt 5 exposes the combo box's line edit; Qt 6 only the editable combo
    // box itself (no text interface: it is typed into).
    id.contains("KFileWidget")
        && (id.ends_with("KUrlComboBox.KLineEdit") || id.ends_with("KUrlComboBox"))
        && !id.contains("KUrlNavigator")
}

/// One of KFileWidget's dialog buttons (Open/Save, Cancel).
pub(super) fn is_file_dialog_button(id: &str) -> bool {
    id.contains("KFileWidget") && id.ends_with(".QPushButton")
}
