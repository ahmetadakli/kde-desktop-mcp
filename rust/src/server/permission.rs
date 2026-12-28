//! Who may be read or get input: the allowlist and its tiers, password fields,
//! and asking the user to confirm.

use std::time::Duration;

use serde_json::{Value as Json, json};

use crate::backend::{Backend, R};
use crate::policy::Policy;
use crate::server::Server;
use crate::server::args::arg_b;
use crate::server::call::refusal;
use crate::server::gate::GATE;
use crate::{backend, policy};

/// How long a confirmation waits for the user's answer.
const CONFIRM_WAIT: Duration = Duration::from_secs(300);

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ allowlist

    /// The allowlist file, parsed (see `policy`); created with the
    /// backend's default list when missing.
    pub(crate) fn policy(&self) -> Policy {
        let mut p = self.policy_file();
        p.add_aliases(&self.b.app_aliases());
        p
    }

    /// The allowlist file as written, without the apps allowed through an
    /// alias.
    pub(crate) fn policy_file(&self) -> Policy {
        if !self.allow_file.exists() {
            if let Some(dir) = self.allow_file.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&self.allow_file, self.b.default_allow());
        }
        Policy::parse(&std::fs::read_to_string(&self.allow_file).unwrap_or_default())
    }

    /// Allowed app names (any tier), sorted.
    pub(crate) fn allowed(&self) -> Vec<String> {
        self.policy().names()
    }

    pub(crate) fn is_allowed(&self, app: &str) -> bool {
        self.policy().tier(app).is_some()
    }

    /// Check that the running tool call may use `app`: the app is allowed
    /// with the tier the tool needs (`policy::needed_tier`), and, when the
    /// allowlist's `confirm` list names the tool (for every app or this
    /// one), the user confirmed it (`confirm`). Every tool that reads from or
    /// sends input to an app comes through here, with the app it reaches:
    /// the target element's app, or the active window's
    /// (`require_active_allowed`). A new tool that acts on an app (e.g.
    /// close_window) only needs to call `self.permit(&app).await?` before
    /// acting; its tier comes from `policy::needed_tier` (unknown tools need
    /// full). One confirmation covers the whole call.
    pub(crate) async fn permit(&self, app: &str) -> R<()> {
        let (tool, args, confirmed) = GATE
            .try_with(|g| {
                let g = g.borrow();
                (g.tool.clone(), g.args.clone(), g.confirmed)
            })
            .unwrap_or_else(|_| (String::new(), Json::Null, false));
        let policy = self.policy();
        let app = app.trim().to_lowercase();
        let tier = policy.tier(&app).ok_or_else(|| self.not_allowed(&app))?;
        let need = policy::needed_tier(&tool, &args);
        if tier < need {
            return Err(refusal(format!(
                "{tool} needs the {need} tier, but '{app}' is allowed with the {tier} tier \
                 ('{app}:{tier}' in {}), which allows {}; changing it is the user's decision",
                self.allow_file.display(),
                tier.allows()
            )));
        }
        if !confirmed && policy.needs_confirm(&tool, Some(&app)) {
            self.confirm(&tool, Some(&app), &args).await?;
        }
        Ok(())
    }

    /// Ask the user to confirm `tool` (on `app`): through MCP elicitation
    /// when the client declared it, else the call must carry `confirm: true`
    /// (the agent asked the user itself). Notes the confirmation in `GATE`.
    pub(crate) async fn confirm(&self, tool: &str, app: Option<&str>, a: &Json) -> R<()> {
        let what = describe_call(tool, app, a);
        if self.link.borrow().elicitation {
            let message = format!("The agent wants to run: {what}\nAllow it?");
            let params = json!({
                "message": message,
                "requestedSchema": {
                    "type": "object",
                    "properties": {
                        "confirm": {
                            "type": "boolean",
                            "title": "Allow",
                            "description": "Allow this action once",
                            "default": true,
                        }
                    },
                },
            });
            let answer = self
                .request("elicitation/create", params, CONFIRM_WAIT)
                .await
                .map_err(|e| {
                    refusal(format!(
                        "{what} needs the user's confirmation, but asking failed: {e}"
                    ))
                })?;
            let accepted = answer["action"] == "accept"
                && answer.pointer("/content/confirm") != Some(&json!(false));
            if !accepted {
                let how = match answer["action"].as_str() {
                    Some("accept" | "decline") => "declined",
                    _ => "dismissed",
                };
                return Err(refusal(format!("the user {how} {what}; nothing was done")));
            }
        } else if !arg_b(a, "confirm", false) {
            let why = match self.policy().needs_confirm(tool, app) {
                true => format!("confirm list in {}", self.allow_file.display()),
                false => "it may lose unsaved work".into(),
            };
            return Err(refusal(format!(
                "{what} needs the user's confirmation ({why}), and this client cannot ask \
                 (no elicitation): ask the user, and only if they agree call again with \
                 confirm: true"
            )));
        }
        let _ = GATE.try_with(|g| g.borrow_mut().confirmed = true);
        Ok(())
    }

    /// Whether set_text and type_text may fill in a password field of `app`.
    pub(crate) fn passwords_allowed(&self, app: &str) -> bool {
        self.policy()
            .passwords_allowed(app, std::env::var(policy::PASSWORDS_ENV).ok().as_deref())
    }

    pub(crate) fn not_allowed(&self, app: &str) -> String {
        refusal(format!(
            "app '{app}' is not in {}",
            self.allow_file.display()
        ))
    }

    pub(crate) async fn require_active_allowed(&self) -> R<String> {
        let name = self.b.active_app().await;
        if !self.is_allowed(&name) {
            // An app without an accessibility name: its window's caption
            // and class tell the user what to allowlist.
            let target = match name.is_empty() {
                true => self.b.shot_target().await.ok(),
                false => None,
            };
            return Err(self.active_refusal(&name, target.as_ref()).await);
        }
        self.permit(&name).await?;
        Ok(name)
    }

    /// The allowlist name of a screenshot's window: its app, or for a
    /// window named by its class (no accessibility name), the entry the
    /// class contains ("konsole" for org.kde.konsole), as the window tools
    /// match it.
    pub(crate) fn shot_app(&self, t: &backend::ShotTarget) -> String {
        if !t.by_class || self.is_allowed(&t.app) {
            return t.app.clone();
        }
        let class = t.class.to_lowercase();
        self.allowed()
            .into_iter()
            .find(|a| !a.is_empty() && class.contains(a.as_str()))
            .unwrap_or_else(|| t.app.clone())
    }

    /// The refusal for an active window of `app`, not allowed; `target`
    /// (its window) names its caption and class.
    pub(crate) async fn active_refusal(
        &self,
        app: &str,
        target: Option<&backend::ShotTarget>,
    ) -> String {
        // Name the window this server last brought forward, so the retry
        // (with `window`) fixes it.
        let hint = match self.last_active.lock().await.as_deref() {
            Some(t) if !t.is_empty() => format!(" (last used: '{t}')"),
            _ => String::new(),
        };
        let what = match (app.is_empty(), target) {
            (true, Some(t)) => format!("active window {} of an unknown app", t.describe()),
            (true, None) => "active window app 'unknown'".to_string(),
            (false, Some(t)) => format!("active window {} of app '{app}'", t.describe()),
            (false, None) => format!("active window app '{app}'"),
        };
        refusal(format!(
            "{what} is not in {}; pass window=<title or app> to activate an allowed window \
             first{hint}",
            self.allow_file.display()
        ))
    }

    /// `require_active_allowed` for a tool about to send input to the
    /// window in front, which must not be the agent's own client
    /// (`guard_front`).
    pub(crate) async fn require_input_front(&self) -> R<String> {
        let app = self.require_active_allowed().await?;
        self.guard_front().await?;
        Ok(app)
    }
}

/// `tool` and its arguments, briefly, for a confirmation question: long
/// texts cut, `confirm` and `window` left out.
fn describe_call(tool: &str, app: Option<&str>, a: &Json) -> String {
    let mut args = a.clone();
    if let Some(map) = args.as_object_mut() {
        map.remove("confirm");
        for v in map.values_mut() {
            if let Some(t) = v.as_str()
                && t.chars().count() > 200
            {
                let cut: String = t.chars().take(200).collect();
                *v = Json::String(format!("{cut}… ({} chars)", t.chars().count()));
            }
        }
    }
    let on = app.map(|a| format!(" on {a}")).unwrap_or_default();
    match args.as_object() {
        Some(m) if !m.is_empty() => format!("{tool}{on} {args}"),
        _ => format!("{tool}{on}"),
    }
}
