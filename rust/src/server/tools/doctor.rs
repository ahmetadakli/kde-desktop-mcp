//! `doctor`: checks the setup (the report itself: `crate::doctor`).

use crate::backend::{Backend, R};
use crate::policy::Tier;
use crate::server::Server;
use crate::server::call::Out;
use crate::{doctor, policy, selfguard, update};

impl<B: Backend> Server<B> {
    pub(crate) async fn doctor(&self) -> R<Out> {
        self.b.enable().await;
        let policy = self.policy();
        let allow = policy.names();
        let mut lines = vec![format!(
            "desktop-mcp {} ({} {})",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH
        )];
        let update = update::line(env!("CARGO_PKG_VERSION")).await;
        let mut rows = Vec::new();
        let mut row = |ok: bool, name: &str, detail: &str| {
            lines.push(format!(
                "[{}] {name}: {detail}",
                if ok { "ok" } else { "FAIL" }
            ));
            rows.push(doctor::Row {
                name: name.into(),
                ok,
                detail: detail.into(),
            });
        };
        row(true, "update", &update);
        let listed = self.policy_file();
        let aliased: Vec<String> = allow
            .iter()
            .filter(|a| listed.tier(a).is_none())
            .cloned()
            .collect();
        let aliased = match aliased.is_empty() {
            true => String::new(),
            false => format!("; allowed through an alias: {}", aliased.join(", ")),
        };
        row(
            !allow.is_empty(),
            "allowlist",
            &format!(
                "{} ({} apps: {}){aliased}",
                self.allow_file.display(),
                listed.apps.len(),
                listed.apps_line()
            ),
        );
        for w in &policy.warnings {
            row(false, "allowlist line", w);
        }
        let asks = if self.link.borrow().elicitation {
            "the client asks the user (elicitation)"
        } else {
            "this client cannot ask the user (no elicitation): calls need confirm: true"
        };
        row(
            true,
            "confirm",
            &if policy.confirm.is_empty() {
                format!(
                    "none (add e.g. 'confirm: {}' to the allowlist)",
                    self.b.confirm_example()
                )
            } else {
                let list: Vec<String> = policy.confirm.iter().map(|r| r.to_string()).collect();
                format!("{}; {asks}", list.join(", "))
            },
        );
        let env_on = std::env::var(policy::PASSWORDS_ENV).is_ok_and(|v| v.trim() == "1");
        row(
            true,
            "password fields",
            &match (env_on, policy.passwords.is_empty()) {
                (true, _) => format!(
                    "may be filled in every allowed app ({}=1)",
                    policy::PASSWORDS_ENV
                ),
                (false, true) => "never read or filled in".to_string(),
                (false, false) => format!(
                    "never read; filled in only in: {}",
                    policy.passwords.join(", ")
                ),
            },
        );
        let me = self
            .self_client
            .get_or_init(|| async { self.b.self_client().await })
            .await;
        row(
            policy.self_client || me.multiplexer().is_none(),
            "self-client guard",
            &match (policy.self_client, me.is_empty()) {
                (true, _) => format!(
                    "off ('{}' in the allowlist): input may reach the agent's own client, {}",
                    selfguard::OPT_OUT,
                    me.describe()
                ),
                (false, true) => {
                    "no client process found above this server: nothing to guard".into()
                }
                (false, false) => format!(
                    "input never goes to the agent's own terminal tab or client window; \
                     client: {}{}",
                    me.describe(),
                    if me.daemon {
                        let name = me.client_names.first().map_or("client", String::as_str);
                        format!(
                            "; client tabs: {}",
                            selfguard::describe_tabs(name, &self.b.client_tabs(me).await)
                        )
                    } else {
                        String::new()
                    }
                ),
            },
        );
        let (mut allowed, mut blocked) = (Vec::new(), Vec::new());
        for app in self.b.list_apps().await {
            if app.windows.is_empty() {
                continue;
            }
            if let Some(tier) = policy.tier(&app.name) {
                allowed.push(match tier {
                    Tier::Full => app.name,
                    t => format!("{} ({t})", app.name),
                });
            } else {
                blocked.push(app.name);
            }
        }
        row(
            true,
            "running apps with windows",
            &format!(
                "allowed: {}; blocked: {}",
                if allowed.is_empty() {
                    "none".into()
                } else {
                    allowed.join(", ")
                },
                if blocked.is_empty() {
                    "none".into()
                } else {
                    blocked.join(", ")
                }
            ),
        );
        for c in self.b.doctor().await {
            row(c.ok, c.name, &c.detail);
        }
        if let Some(t) = &self.takeover {
            let (ok, detail) = t.report();
            row(ok, "takeover detection", &detail);
        }
        if !self.b.apps_note().is_empty() {
            lines.push(format!("note: {}", self.b.apps_note()));
        }
        let summary = doctor::summary(
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            self.b.session(),
            &rows,
        );
        lines.push(doctor::line(&summary));
        Ok(Out {
            text: lines.join("\n"),
            images: Vec::new(),
            structured: Some(summary),
        })
    }
}
