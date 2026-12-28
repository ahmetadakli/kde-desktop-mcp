//! `get_text`.

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Fetch, Info, R};
use crate::server::Server;
use crate::server::args::arg_i;
use crate::server::reads::{PREFETCH_MORE, search_fetch};
use crate::{render, trace};

/// Characters `get_text` returns unless `limit` says otherwise. A whole
/// web page read 20,000 (5,000 tokens, re-read on every later turn) where
/// the part wanted was near the top; a cut reply says where to go on.
const GET_TEXT_LIMIT: i64 = 10000;

impl<B: Backend> Server<B> {
    pub(crate) async fn get_text(&self, a: &Json) -> R<String> {
        let t = self.read_target(a).await?;
        if t.protected() {
            return Err(t.reply("a password field: its text is never read"));
        }
        let limit = arg_i(a, "limit", GET_TEXT_LIMIT).max(0) as usize;
        let offset = arg_i(a, "offset", 0).max(0) as usize;
        // One character more than asked for tells whether there is more.
        let want = offset.saturating_add(limit).saturating_add(1);
        let mut text = trace::time("full_text", self.b.full_text(&t.id, want)).await?;
        if render::has_embedded_objects(&text) {
            text = self.container_text(&t.id, want).await;
        }
        let more = text.chars().count() > offset + limit;
        let mut text: String = text.chars().skip(offset).take(limit).collect();
        if more {
            let next = offset + limit;
            text.push_str(&format!(
                "\n… cut at character {next}; get_text with offset={next} reads on"
            ));
        }
        // An empty reply reads as "no output" to a client: say it.
        if text.is_empty() && offset == 0 {
            text = "(empty: the element has no text)".into();
        }
        Ok(match t.found {
            Some(d) => format!("{d}:\n{text}"),
            None => text,
        })
    }

    /// A web container's text with its descendants' text in place of the
    /// U+FFFC placeholders (see `render::container_text`). Hidden nodes are
    /// read too: text scrolled out of view is part of the page.
    async fn container_text(&self, id: &B::Id, limit: usize) -> String {
        let fetch = |nodes| Fetch {
            only_showing: false,
            ..search_fetch(limit, nodes)
        };
        let mut cache = Cache::new();
        self.b
            .prefetch_with(&mut cache, vec![id.clone()], &fetch(render::FIND_MAX_SEEN))
            .await;
        loop {
            match render::container_text(&cache, id, limit) {
                Ok(text) => return text,
                Err(missing) => {
                    let before = cache.len();
                    self.b
                        .prefetch_with(&mut cache, missing.clone(), &fetch(PREFETCH_MORE))
                        .await;
                    if cache.len() == before {
                        // Nodes that cannot be read (gone meanwhile) read
                        // as nothing.
                        for m in missing {
                            cache.entry(m).or_insert_with(|| Info {
                                role: String::new(),
                                name: String::new(),
                                states: Vec::new(),
                                showing: false,
                                actions: Vec::new(),
                                text: None,
                                children: Vec::new(),
                                operable: false,
                            });
                        }
                    }
                }
            }
        }
    }
}
