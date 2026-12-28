//! Reading an app's windows, and keeping a read for the next call while nothing
//! changed.

use std::time::{Duration, Instant};

use crate::backend::{Backend, Cache, Fetch, R};
use crate::server::Server;
use crate::{render, trace};

/// Text read per element for tree lines: one more character than they
/// show, so a cut is visible.
pub(crate) const TREE_TEXT_LIMIT: usize = render::PREVIEW_CHARS + 1;

/// Nodes fetched ahead when rendering reaches an unfetched part of the tree.
pub(crate) const PREFETCH_MORE: usize = 500;

/// How searches (find, locate, the active document) fetch: showing nodes,
/// without action names, which only the nodes they return need.
pub(crate) fn search_fetch(text_limit: usize, limit: usize) -> Fetch {
    Fetch {
        only_showing: true,
        text_limit,
        limit,
        actions: false,
        stop_roles: &[],
        offscreen: false,
    }
}

/// How long a read of an app's tree is reused at most, even when the app
/// reported no change: a safety net for changes no event announces.
pub(crate) const READ_MAX_AGE: Duration = Duration::from_secs(2);

/// The same for an app heard sending change events (`Backend::heard_changes`)
/// while the user's scrolling is watched (`Takeover::watches_view`): its
/// changes and the user's view input drop the read, so only changes no
/// event announces are left, and agents think longer than READ_MAX_AGE
/// between calls.
const READ_MAX_AGE_HEARD: Duration = Duration::from_secs(15);

/// How long what our input started may still move the view after the
/// input ended (a smooth scroll, an animation): a read begun meanwhile is
/// reused only until then.
pub(crate) const INPUT_TAIL: Duration = Duration::from_millis(500);

/// Reads kept at once (one per app and `ReadKey`).
const READS_KEPT: usize = 4;

/// How a read of an app's tree fetched: kept reads are reused only by
/// reads that fetch the same way. Reads with `stop_roles` are not kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ReadKey {
    pub(crate) only_showing: bool,
    pub(crate) text_limit: usize,
    pub(crate) limit: usize,
    pub(crate) actions: bool,
}

impl ReadKey {
    pub(crate) fn of(f: &Fetch) -> Option<Self> {
        f.stop_roles.is_empty().then_some(ReadKey {
            only_showing: f.only_showing,
            text_limit: f.text_limit,
            limit: f.limit,
            actions: f.actions,
        })
    }
}

/// Taken before a read that may be kept: the backend's change mark, the
/// input generation (`Reads::generation`) and the time.
#[derive(Clone, Copy, Debug)]
struct ReadStart {
    pub(crate) mark: u64,
    generation: u64,
    pub(crate) at: Instant,
    /// Begun within INPUT_TAIL of our last input: reused only until this.
    pub(crate) until: Option<Instant>,
}

/// A read of an app's windows kept for reuse (`Server::kept_read`).
pub(crate) struct KeptRead<Id> {
    pub(crate) app: String,
    key: ReadKey,
    pub(crate) windows: Vec<Id>,
    pub(crate) cache: Cache<Id>,
    start: ReadStart,
}

/// Reads of apps' trees kept for the next calls, and what invalidates them.
pub(crate) struct Reads<Id> {
    /// Bumped when a call that may change what apps show (input) starts
    /// and when it ends: reads that began before are never reused.
    generation: u64,
    /// Such calls running now: meanwhile no read is kept or reused.
    inputs: u32,
    /// When the last of them ended.
    input_end: Option<Instant>,
    pub(crate) kept: Vec<KeptRead<Id>>,
}

impl<Id> Reads<Id> {
    pub(crate) fn new() -> Self {
        Reads {
            generation: 0,
            inputs: 0,
            input_end: None,
            kept: Vec::new(),
        }
    }

    fn invalidate(&mut self) {
        self.generation += 1;
        self.kept.clear();
    }
}

/// Marks a call that may change what apps show as running, for as long as
/// it lives: kept reads are dropped when it starts and when it ends.
pub(crate) struct InputRun<'a, Id>(&'a std::sync::Mutex<Reads<Id>>);

impl<'a, Id> InputRun<'a, Id> {
    pub(crate) fn start(reads: &'a std::sync::Mutex<Reads<Id>>) -> Self {
        let mut r = reads.lock().unwrap_or_else(|e| e.into_inner());
        r.inputs += 1;
        r.invalidate();
        InputRun(reads)
    }
}

impl<Id> Drop for InputRun<'_, Id> {
    fn drop(&mut self) {
        let mut r = self.0.lock().unwrap_or_else(|e| e.into_inner());
        r.inputs = r.inputs.saturating_sub(1);
        r.input_end = Some(Instant::now());
        r.invalidate();
    }
}

impl<B: Backend> Server<B> {
    pub(crate) async fn app_windows(&self, name: &str) -> R<Vec<B::Id>> {
        if !self.is_allowed(name) {
            return Err(self.not_allowed(name));
        }
        self.b
            .app_windows(&name.to_lowercase())
            .await
            .ok_or_else(|| format!("app '{name}' not found in the accessibility tree"))
    }

    // ------------------------------------------------------------ kept reads

    pub(crate) fn reads(&self) -> std::sync::MutexGuard<'_, Reads<B::Id>> {
        self.reads.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Taken before a read that may be kept; None when it may not be: the
    /// backend cannot tell that an app did not change, or input runs.
    fn read_start(&self) -> Option<ReadStart> {
        let mark = self.b.read_mark()?;
        let r = self.reads();
        let at = Instant::now();
        (r.inputs == 0).then(|| ReadStart {
            mark,
            generation: r.generation,
            at,
            until: r.input_end.map(|e| e + INPUT_TAIL).filter(|u| *u > at),
        })
    }

    /// Whether a read of `windows` that began at `start` still shows them
    /// as they are: no input of ours since, the app provably sent no change
    /// (`Backend::unchanged_since`), the user used no key, button or wheel
    /// (scrolling shows other elements without an event; plain pointer
    /// motion does not count), and it is younger than `read_max_age`.
    fn read_current(&self, r: &Reads<B::Id>, windows: &[B::Id], start: &ReadStart) -> bool {
        r.inputs == 0
            && r.generation == start.generation
            && start.at.elapsed() < self.read_max_age(windows)
            && start.until.is_none_or(|u| Instant::now() < u)
            && self.b.unchanged_since(windows, start.mark)
            && !self
                .takeover
                .as_ref()
                .is_some_and(|t| t.view_input_since(start.at))
    }

    /// How long a read of `windows` is reused at most.
    fn read_max_age(&self, windows: &[B::Id]) -> Duration {
        let watched = self.takeover.as_ref().is_some_and(|t| t.watches_view());
        match watched && self.b.heard_changes(windows) {
            true => READ_MAX_AGE_HEARD,
            false => READ_MAX_AGE,
        }
    }

    /// The kept read of `app`'s `windows` fetched as `key`, while it is
    /// current (`read_current`), and when it began; else it is dropped.
    fn kept_read(
        &self,
        app: &str,
        key: ReadKey,
        windows: &[B::Id],
    ) -> Option<(Cache<B::Id>, ReadStart)> {
        let mut r = self.reads();
        let i = r.kept.iter().position(|k| k.app == app && k.key == key)?;
        let k = &r.kept[i];
        if k.windows == windows && self.read_current(&r, windows, &k.start) {
            return Some((k.cache.clone(), k.start));
        }
        if trace::on() {
            let why = if k.windows != windows {
                "windows differ"
            } else if r.inputs > 0 || r.generation != k.start.generation {
                "input since"
            } else if k.start.at.elapsed() >= self.read_max_age(windows)
                || k.start.until.is_some_and(|u| Instant::now() >= u)
            {
                "too old"
            } else if !self.b.unchanged_since(windows, k.start.mark) {
                "app changed"
            } else {
                "user input"
            };
            eprintln!("trace          kept read dropped: {why}");
        }
        r.kept.remove(i);
        None
    }

    /// Keep a read of `app`'s `windows` that began at `start`, unless
    /// something changed meanwhile.
    fn keep_read(
        &self,
        app: &str,
        key: ReadKey,
        windows: &[B::Id],
        cache: &Cache<B::Id>,
        start: ReadStart,
    ) {
        let mut r = self.reads();
        r.kept.retain(|k| !(k.app == app && k.key == key));
        if !self.read_current(&r, windows, &start) {
            return;
        }
        if r.kept.len() >= READS_KEPT {
            r.kept.remove(0);
        }
        r.kept.push(KeptRead {
            app: app.to_string(),
            key,
            windows: windows.to_vec(),
            cache: cache.clone(),
            start,
        });
    }

    /// Drop the kept reads of `app`.
    pub(crate) fn forget_reads(&self, app: &str) {
        self.reads().kept.retain(|k| k.app != app);
    }

    /// Fetch below `roots` into `cache` with `first`, then with `more`
    /// until `pick` has all it needs; `pick`'s result and the nodes read.
    /// With `app` (lower case; `roots` are its windows, `cache` empty), a
    /// read of the same windows kept from an earlier call is used instead
    /// while it is current (`read_current`), and this read is kept for the
    /// next calls. The flag tells whether the nodes came from a kept read.
    pub(crate) async fn read_app<T>(
        &self,
        app: Option<&str>,
        roots: &[B::Id],
        mut cache: Cache<B::Id>,
        first: Fetch,
        more: Fetch,
        mut pick: impl FnMut(&Cache<B::Id>) -> Result<T, Vec<B::Id>>,
    ) -> (T, Cache<B::Id>, bool) {
        let keep = match (app.filter(|_| cache.is_empty()), ReadKey::of(&first)) {
            (Some(app), Some(key)) => Some((app, key)),
            _ => None,
        };
        let kept = keep.and_then(|(app, key)| self.kept_read(app, key, roots));
        let cached = kept.is_some();
        let start = match kept {
            Some((nodes, start)) => {
                if trace::on() {
                    eprintln!("trace          kept read of {} nodes", nodes.len());
                }
                cache = nodes;
                Some(start)
            }
            None => {
                let start = keep.and_then(|_| self.read_start());
                let (_, may_keep) = trace::time("prefetch", async {
                    tokio::join!(
                        self.b.prefetch_with(&mut cache, roots.to_vec(), &first),
                        async { start.is_some() && self.b.may_keep(roots).await }
                    )
                })
                .await;
                if trace::on() {
                    eprintln!("trace          prefetched {} nodes", cache.len());
                }
                start.filter(|_| may_keep)
            }
        };
        let read = cache.len();
        let out = loop {
            match pick(&cache) {
                Ok(out) => break out,
                Err(missing) => {
                    trace::time(
                        "prefetch more",
                        self.b.prefetch_with(&mut cache, missing, &more),
                    )
                    .await;
                }
            }
        };
        if let (Some((app, key)), Some(start)) = (keep, start)
            && (!cached || cache.len() > read)
        {
            self.keep_read(app, key, roots, &cache, start);
        }
        (out, cache, cached)
    }
}
