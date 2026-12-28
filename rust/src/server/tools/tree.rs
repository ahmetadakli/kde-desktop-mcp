//! `tree`: the elements as an indented list.

use serde_json::{Value as Json, json};

use crate::backend::{Backend, Cache, Fetch, R};
use crate::render::{Line, Printed, WalkOpts};
use crate::server::Server;
use crate::server::args::{arg_b, arg_i, arg_s};
use crate::server::call::Out;
use crate::server::reads::{PREFETCH_MORE, TREE_TEXT_LIMIT, search_fetch};
use crate::{render, spill};

/// Longest `tree` reply by default, in characters (about 5k tokens).
const TREE_MAX_CHARS: i64 = 20_000;

/// Characters kept free in a capped tree for the line saying how to go on.
const CONTINUATION_CHARS: usize = 150;

/// Default `max_nodes` of a tree written to a file.
const TREE_FILE_MAX_NODES: i64 = 3000;

/// Lines of a tree file the reply shows.
pub(crate) const TREE_FILE_HEAD: usize = 15;

impl<B: Backend> Server<B> {
    /// The lines as text, and the id of the first element printed.
    pub(crate) async fn print(
        &self,
        lines: Vec<Line<B::Id>>,
        cache: &Cache<B::Id>,
        app: &str,
    ) -> (String, Option<u64>) {
        let printed = self.printed(lines, cache, app).await;
        let first = printed.iter().find_map(|p| match p {
            Printed::Node { rid, .. } => Some(*rid),
            Printed::Raw(_) => None,
        });
        (render::format(&printed), first)
    }

    /// The lines with their ids issued.
    async fn printed<'c>(
        &self,
        lines: Vec<Line<B::Id>>,
        cache: &'c Cache<B::Id>,
        app: &str,
    ) -> Vec<Printed<'c, B::Id>> {
        let mut out = Vec::with_capacity(lines.len());
        for line in lines {
            out.push(match line {
                Line::Raw(s) => Printed::Raw(s),
                Line::Chrome { depth, bars } => {
                    let mut named = Vec::with_capacity(bars.len());
                    for (id, counts) in &bars {
                        let rid = self.add_ref(id, &cache[id], app).await;
                        named.push((rid, &cache[id], counts.as_str()));
                    }
                    Printed::Raw(render::chrome_line(depth, &named))
                }
                Line::Node { depth, id } => {
                    let rid = self.add_ref(&id, &cache[&id], app).await;
                    Printed::Node {
                        depth,
                        rid,
                        info: &cache[&id],
                    }
                }
            });
        }
        out
    }

    pub(crate) async fn tree(&self, a: &Json) -> R<Out> {
        self.b.enable().await;
        let root_id = arg_i(a, "root_id", 0);
        let interactive = arg_b(a, "interactive", false);
        let opts = WalkOpts {
            max_depth: arg_i(a, "max_depth", 12).max(0) as usize,
            budget: arg_i(a, "max_nodes", tree_max_nodes(a)).max(0) as usize,
            only_showing: !arg_b(a, "include_hidden", false),
            boring_roles: self.b.boring_roles(),
            interactive,
        };
        let max_chars = arg_i(a, "max_chars", TREE_MAX_CHARS).max(0) as usize;
        let mut cache = Cache::new();
        // Only a tree of the app's windows reuses and keeps reads.
        let whole_app = root_id == 0 && !arg_b(a, "document", false);
        let (header, roots, app) = if root_id != 0 {
            let (id, app) = self.resolve_with_app(root_id).await?;
            let info = self.b.info(&id, TREE_TEXT_LIMIT).await;
            let rid = self.add_ref(&id, &info, &app).await;
            let header = render::describe(&info, rid);
            let kids = info.children.clone();
            cache.insert(id, info);
            (header, kids, app)
        } else if arg_b(a, "document", false) {
            let app = arg_s(a, "app", "");
            let windows = self.app_windows(&app).await?;
            let doc = self.active_document(&app, windows, &mut cache).await?;
            let rid = self.add_ref(&doc, &cache[&doc], &app.to_lowercase()).await;
            let header = render::describe(&cache[&doc], rid);
            let kids = cache[&doc].children.clone();
            (header, kids, app.to_lowercase())
        } else {
            let app = arg_s(a, "app", "");
            let windows = self.app_windows(&app).await?;
            (app.clone(), windows, app.to_lowercase())
        };
        // The element the previous page ended with.
        let after_rid = arg_i(a, "after", 0);
        let after = if after_rid != 0 {
            let (id, of) = self.resolve_with_app(after_rid).await?;
            if of != app {
                return Err(format!(
                    "`after` id {after_rid} belongs to '{of}', not '{app}'"
                ));
            }
            Some(id)
        } else {
            None
        };
        let fetch = |limit| Fetch {
            only_showing: opts.only_showing,
            text_limit: TREE_TEXT_LIMIT,
            limit,
            actions: true,
            stop_roles: &[],
            offscreen: false,
        };
        let header = match after_rid {
            0 => header,
            rid => format!("{header} (continued after [{rid}])"),
        };
        let ((lines, walked), cache, _) = self
            .read_app(
                whole_app.then_some(app.as_str()),
                &roots,
                cache,
                fetch((opts.budget * 4).max(1000)),
                fetch(PREFETCH_MORE),
                |c| {
                    let mut lines = vec![Line::Raw(header.clone())];
                    render::walk(c, &roots, 1, &opts, after.as_ref(), &mut lines)
                        .map(|walked| (lines, walked))
                },
            )
            .await;
        if !walked.after_found {
            return Err(format!(
                "`after` id {after_rid} is not in this tree (any more); call tree without `after`"
            ));
        }
        let printed = self.printed(lines, &cache, &app).await;
        // To a file: the whole text, `max_chars` aside.
        let to_file = arg_b(a, "to_file", false);
        // Room for the continuation line.
        let room = match max_chars {
            _ if to_file => 0,
            0 => 0,
            n => n.saturating_sub(CONTINUATION_CHARS).max(1),
        };
        let capped = render::format_capped(&printed, room);
        let mut text = capped.text;
        let cut = (capped.left > 0 || walked.truncated)
            .then(|| continuation(a, &app, capped.last, capped.left, walked.truncated));
        if let Some(cut) = &cut {
            text.push('\n');
            text.push_str(cut);
        }
        if to_file {
            text = tree_to_file(text, cut).await?;
        }
        if !arg_b(a, "screenshot", false) {
            return Ok(Out::from(text));
        }
        // The image of the window the tree shows: only while it is in front,
        // as screenshots capture the active window.
        let active = self.b.active_app().await.to_lowercase();
        if active != app {
            text.push_str(&format!(
                "\nno screenshot: the active window is not {app}'s (screenshot with \
                 window=… brings it to the front)"
            ));
            return Ok(Out::from(text));
        }
        match self.screenshot(&json!({}), None).await {
            Ok(shot) => Ok(Out {
                text: format!("{text}\nscreenshot: {}", shot.text),
                images: shot.images,
                structured: None,
            }),
            Err(e) => Ok(Out::from(format!("{text}\nno screenshot: {e}"))),
        }
    }

    /// The page or document of `app`'s active window (else its first visible
    /// window): in a browser, the current tab's web page without the tabs and
    /// toolbars around it. Fills `cache` on the way, which the tree reuses.
    pub(crate) async fn active_document(
        &self,
        app: &str,
        windows: Vec<B::Id>,
        cache: &mut Cache<B::Id>,
    ) -> R<B::Id> {
        // The window around the document only: the tree fetches the
        // document's content itself, with what it needs.
        let fetch = |limit| Fetch {
            stop_roles: &render::DOCUMENT_ROLES,
            ..search_fetch(TREE_TEXT_LIMIT, limit)
        };
        // The windows themselves (limit 1 stops after their level), and the
        // document each says it shows, at once.
        let level = fetch(1);
        let (_, embedded) = tokio::join!(
            self.b.prefetch_with(cache, windows.clone(), &level),
            futures_util::future::join_all(windows.iter().map(|w| self.b.embedded_document(w)))
        );
        let (window, embedded) = windows
            .iter()
            .zip(embedded)
            .filter(|(w, _)| cache.get(*w).is_some_and(|i| i.showing))
            .max_by_key(|(w, _)| cache[*w].states.contains(&"active"))
            .map(|(w, d)| (w.clone(), d))
            .ok_or_else(|| format!("'{app}' has no visible window"))?;
        if let Some(doc) = embedded {
            let info = self.b.info(&doc, TREE_TEXT_LIMIT).await;
            if info.showing && render::DOCUMENT_ROLES.contains(&info.role.as_str()) {
                cache.insert(doc.clone(), info);
                return Ok(doc);
            }
        }
        // Otherwise search the window for it.
        let below = cache[&window].children.clone();
        self.b
            .prefetch_with(cache, below, &fetch(render::FIND_MAX_SEEN))
            .await;
        loop {
            match render::first_with_role(
                cache,
                std::slice::from_ref(&window),
                &render::DOCUMENT_ROLES,
            ) {
                Ok(Some(doc)) => {
                    self.b.fill_actions(cache, std::slice::from_ref(&doc)).await;
                    return Ok(doc);
                }
                Ok(None) => {
                    return Err(format!(
                        "no document in the active window of '{app}'; call tree without `document`"
                    ));
                }
                Err(missing) => {
                    self.b
                        .prefetch_with(cache, missing, &fetch(PREFETCH_MORE))
                        .await;
                }
            }
        }
    }
}

/// Write a tree's text to a new private file; the reply names it, with
/// its size and first lines.
pub(crate) async fn tree_to_file(text: String, cut: Option<String>) -> R<String> {
    let dir = spill::dir(&spill::TREES).ok_or("no directory for tree files (HOME is not set)")?;
    let head: Vec<&str> = text.lines().take(TREE_FILE_HEAD).collect();
    let head = head.join("\n");
    let shown = dir.display().to_string();
    let spilled = tokio::task::spawn_blocking(move || spill::write(&dir, &text))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot write the tree to {shown}: {e}"))?;
    let more = spilled.lines.saturating_sub(TREE_FILE_HEAD);
    let mut reply = format!(
        "tree written to {} ({} bytes, {} lines; its ids work as usual){}\n{head}",
        spilled.path.display(),
        spilled.bytes,
        spilled.lines,
        if more > 0 { "; first lines:" } else { ":" },
    );
    if more > 0 {
        reply.push_str(&format!("\n… {more} more lines in the file"));
    }
    // A cut tree says so here too, not only in the file's last line.
    if let Some(cut) = cut.filter(|_| more > 0) {
        reply.push_str(&format!("; the file is cut:\n{cut}"));
    }
    Ok(reply)
}

/// The last line of a cut tree: how much is left and the call that lists
/// it, `after` the last element printed. Ids are stable, so the next page
/// starts right after that element while it is still there.
pub(crate) fn continuation(
    a: &Json,
    app: &str,
    last: Option<u64>,
    left: usize,
    truncated: bool,
) -> String {
    let Some(last) = last else {
        return render::TRUNCATED.to_string();
    };
    let left = match (left, truncated) {
        (0, _) => "more nodes".to_string(),
        (n, true) => format!("{n}+ more nodes"),
        (n, false) => format!("{n} more nodes"),
    };
    let mut call = Vec::new();
    match arg_i(a, "root_id", 0) {
        0 => {
            call.push(format!("app={}", render::json_str(app)));
            if arg_b(a, "document", false) {
                call.push("document=true".into());
            }
        }
        root => call.push(format!("root_id={root}")),
    }
    for flag in ["interactive", "include_hidden", "to_file"] {
        if arg_b(a, flag, false) {
            call.push(format!("{flag}=true"));
        }
    }
    for (k, d) in [("max_depth", 12), ("max_nodes", tree_max_nodes(a))] {
        let v = arg_i(a, k, d);
        if v != d {
            call.push(format!("{k}={v}"));
        }
    }
    if a.get("max_chars").is_some() {
        call.push(format!(
            "max_chars={}",
            arg_i(a, "max_chars", TREE_MAX_CHARS)
        ));
    }
    call.push(format!("after={last}"));
    format!("… {left}; continue with tree({})", call.join(", "))
}

/// Default `max_nodes` of a tree call: larger when it goes to a file.
fn tree_max_nodes(a: &Json) -> i64 {
    if arg_b(a, "to_file", false) {
        TREE_FILE_MAX_NODES
    } else {
        300
    }
}
