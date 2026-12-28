//! `find`.

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, R};
use crate::render::Line;
use crate::server::Server;
use crate::server::args::{arg_i, arg_s, req_s};
use crate::server::call::note_step_element;
use crate::server::reads::{PREFETCH_MORE, search_fetch};
use crate::{render, trace};

impl<B: Backend> Server<B> {
    pub(crate) async fn find(&self, a: &Json) -> R<String> {
        self.b.enable().await;
        // `role` alone lists the elements of that role (query "" matches
        // every name).
        let has_role = !arg_s(a, "role", "").trim().is_empty();
        let query = match a.get("query").and_then(Json::as_str) {
            Some(q) => q.to_string(),
            None if has_role => String::new(),
            None => return Err("missing string argument 'query' (or pass `role`)".into()),
        };
        let app = req_s(a, "app")?;
        let role = arg_s(a, "role", "");
        let max_results = arg_i(a, "max_results", 30).max(0) as usize;
        let windows = trace::time("app_windows", self.app_windows(&app)).await?;
        let ((hits, by_synonym), mut cache, _) = self
            .read_app(
                Some(&app.to_lowercase()),
                &windows,
                Cache::new(),
                search_fetch(render::FIND_TEXT_LIMIT, render::FIND_MAX_SEEN),
                search_fetch(render::FIND_TEXT_LIMIT, PREFETCH_MORE),
                |c| {
                    render::with_role_synonyms(
                        &role,
                        |h: &Vec<B::Id>| !h.is_empty(),
                        |r| render::find(c, &windows, &query, r, max_results),
                    )
                },
            )
            .await;
        if hits.is_empty() {
            let report = self
                .miss_report(&windows, &mut cache, &app.to_lowercase(), &query, &role)
                .await;
            let head = if report.starts_with("\noff-screen") {
                "no visible matches"
            } else {
                "no matches"
            };
            let with_role = if role.trim().is_empty() {
                String::new()
            } else {
                format!(" with role '{}'", role.trim())
            };
            return Ok(format!("{head}{with_role}{report}"));
        }
        self.b.fill_actions(&mut cache, &hits).await;
        let roles: Vec<&str> = hits.iter().map(|id| cache[id].role.as_str()).collect();
        let synonym = render::synonym_note(&role, by_synonym, &roles);
        let lines = hits
            .into_iter()
            .map(|id| Line::Node { depth: 0, id })
            .collect();
        let (text, first) = self.print(lines, &cache, &app.to_lowercase()).await;
        if let Some(rid) = first {
            note_step_element(rid, true);
        }
        Ok(if synonym.is_empty() {
            text
        } else {
            format!("{synonym}:\n{text}")
        })
    }
}
