//! `apps`: the running applications.

use crate::backend::{Backend, R};
use crate::policy::{Policy, Tier};
use crate::server::Server;
use crate::{backend, render};

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ tools

    pub(crate) async fn apps(&self) -> R<String> {
        self.b.enable().await;
        let list = self.b.list_apps().await;
        Ok(apps_text(
            list,
            &self.policy(),
            &self.allow_file,
            self.b.apps_note(),
        ))
    }
}

/// `apps` output. Allowed apps list their windows (untitled ones only when
/// active: plasmashell alone has a dozen); blocked apps share one line,
/// since nothing can be done with their windows. The allowlist path and the
/// accessibility note (both in `doctor`) only come when no app is allowed.
pub(crate) fn apps_text(
    list: Vec<backend::AppEntry>,
    allow: &Policy,
    allow_file: &std::path::Path,
    note: &str,
) -> String {
    let mut lines = Vec::new();
    // Name, and whether one of its windows is the active one.
    let mut blocked: Vec<(String, bool)> = Vec::new();
    for app in list {
        if app.windows.is_empty() {
            continue;
        }
        let Some(tier) = allow.tier(&app.name) else {
            let active = app.windows.iter().any(|w| w.active);
            match blocked.iter_mut().find(|(n, _)| *n == app.name) {
                Some((_, a)) => *a |= active,
                None => blocked.push((app.name, active)),
            }
            continue;
        };
        lines.push(match tier {
            Tier::Full => format!("{} (allowed)", app.name),
            t => format!("{} (allowed: {t} tier)", app.name),
        });
        for w in app.windows {
            if w.title.is_empty() && !w.active {
                continue;
            }
            let act = if w.active { " [active]" } else { "" };
            lines.push(format!(
                "  - {}: {}{act}",
                w.kind,
                render::py_repr(&w.title)
            ));
        }
    }
    let none_allowed = lines.is_empty();
    if !blocked.is_empty() {
        let names: Vec<String> = blocked
            .into_iter()
            .map(|(n, active)| if active { format!("{n} [active]") } else { n })
            .collect();
        lines.push(format!("blocked: {}", names.join(", ")));
    }
    if none_allowed {
        lines.push(format!(
            "no allowed app has a window; allowlist file: {}",
            allow_file.display()
        ));
        if !note.is_empty() {
            lines.push(note.into());
        }
    }
    lines.join("\n")
}
