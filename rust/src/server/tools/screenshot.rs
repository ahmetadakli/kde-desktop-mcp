//! `screenshot`: the capture, its numbered marks, and pixels to screen points.

use serde_json::Value as Json;

use crate::backend::{Backend, Cache, Fetch, Info, R, Shot};
use crate::server::Server;
use crate::server::args::{arg_b, arg_i};
use crate::server::call::{Out, refusal};
use crate::server::paths::{expand_path, home_dir};
use crate::server::reads::{PREFETCH_MORE, TREE_TEXT_LIMIT};
use crate::server::tools::activate_window::terminal_query;
use crate::{backend, delivery, render, shot, spill, trace};

/// Screen point of a screenshot pixel: origin plus pixel times scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ShotMap {
    pub(crate) x: f64,
    pub(crate) y: f64,
    sx: f64,
    sy: f64,
}

impl ShotMap {
    /// From the image size in pixels and the screen area it shows.
    pub(crate) fn new((iw, ih): (u32, u32), (x, y, w, h): (f64, f64, f64, f64)) -> Option<Self> {
        (iw > 0 && ih > 0 && w > 0.0 && h > 0.0).then_some(ShotMap {
            x,
            y,
            sx: w / iw as f64,
            sy: h / ih as f64,
        })
    }

    pub(crate) fn to_screen(self, px: i64, py: i64) -> (i64, i64) {
        (
            (self.x + (px as f64 + 0.5) * self.sx).floor() as i64,
            (self.y + (py as f64 + 0.5) * self.sy).floor() as i64,
        )
    }

    /// The screen area of the image pixels (x, y, w, h).
    pub(crate) fn area_of(self, (x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
        (
            self.x + x * self.sx,
            self.y + y * self.sy,
            w * self.sx,
            h * self.sy,
        )
    }
}

/// The part of a capture showing screen area `area` that screen area `want`
/// covers, as fractions of the capture; None when they do not overlap.
pub(crate) fn region_frac(
    (ax, ay, aw, ah): (f64, f64, f64, f64),
    (x, y, w, h): (f64, f64, f64, f64),
) -> Option<shot::Frac> {
    let (x0, y0) = (x.max(ax), y.max(ay));
    let (x1, y1) = ((x + w).min(ax + aw), (y + h).min(ay + ah));
    (aw > 0.0 && ah > 0.0 && x1 > x0 && y1 > y0).then_some(shot::Frac {
        x: (x0 - ax) / aw,
        y: (y0 - ay) / ah,
        w: (x1 - x0) / aw,
        h: (y1 - y0) / ah,
    })
}

/// The screen area `screenshot(id=…)` shows of an element's box `b`.
fn around((x, y, w, h): (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    let m = SHOT_ID_MARGIN;
    (x - m, y - m, w + 2.0 * m, h + 2.0 * m)
}

/// The screenshot's `region` argument: [x, y, w, h], None when absent.
fn region_arg(a: &Json) -> R<Option<(f64, f64, f64, f64)>> {
    let bad =
        || "region must be [x, y, width, height] in pixels of the last screenshot".to_string();
    match a.get("region") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Array(v)) if v.len() == 4 => {
            let n: Vec<f64> = v
                .iter()
                .map(Json::as_f64)
                .collect::<Option<_>>()
                .ok_or_else(bad)?;
            if n[2] <= 0.0 || n[3] <= 0.0 {
                return Err(bad());
            }
            Ok(Some((n[0], n[1], n[2], n[3])))
        }
        Some(_) => Err(bad()),
    }
}

/// Longest side of a screenshot sent back, unless `max_size` says otherwise.
/// Image tokens grow with the area: 1024 costs about 0.64 of 1280 and
/// still shows a 1536 px wide window's text legibly.
const SHOT_MAX_SIZE: i64 = 1024;

/// Screen pixels around an element `screenshot(id=…)` shows: enough to see
/// its label and neighbours, not the whole window.
const SHOT_ID_MARGIN: f64 = 12.0;

/// Elements `screenshot(marks=true)` marks at most: enough for a page's
/// controls in view, few enough to keep the image and legend readable.
const MARKS_MAX: usize = 40;

/// Nodes the marks' tree read looks through at most.
const MARKS_SEEN: usize = 4000;

/// Interactive elements whose boxes are read at most (one call each).
const MARKS_BOXES: usize = 300;

/// Characters of an element's name the marks' legend shows.
const MARKS_NAME_CHARS: usize = 40;

/// An element `screenshot(marks=true)` may mark: what it is, its app (lower
/// case) and its screen box.
struct MarkCandidate<Id> {
    pub(crate) id: Id,
    pub(crate) info: Info<Id>,
    pub(crate) app: String,
    pub(crate) area: (f64, f64, f64, f64),
}

impl<B: Backend> Server<B> {
    /// The window a screenshot's `window` names, to capture without
    /// activating it, and whether it is the active one (see
    /// `Backend::background_target`); None: activate it first.
    pub(crate) async fn background_shot(&self, query: &str) -> Option<(backend::ShotTarget, bool)> {
        if terminal_query(query).is_some() {
            return None;
        }
        let query = self.prefer_other(query).await;
        let allowed = self.allowed();
        let found = self.b.background_target(&query, &allowed);
        match trace::time("background_target", found).await {
            Ok(t) => t,
            Err(e) => {
                trace::note(&format!("no background capture: {e}"));
                None
            }
        }
    }

    /// The map of the last screenshot's pixels, for `need` ("image_x/image_y
    /// need"). One of a window captured in the background only while that
    /// window is in front: its pixels would land on whatever covers it.
    pub(crate) async fn shot_map(&self, need: &str) -> R<ShotMap> {
        let map =
            (*self.last_shot.lock().await).ok_or(format!("{need} a screenshot taken first"))?;
        let behind = self.shot_behind.lock().await.clone();
        if let Some((handle, caption)) = behind {
            let front = self.b.shot_target().await.ok().map(|t| t.handle);
            if front.as_deref() != Some(handle.as_str()) {
                return Err(delivery::nothing_sent(format!(
                    "the last screenshot was of {} in the background; pass window=… to \
                     bring it to the front first",
                    render::short_title(&caption)
                )));
            }
        }
        Ok(map)
    }

    /// Whether the capture `target` (`front`: of the window in front)
    /// shows the window `frame` of `app`, the one an element is in (None:
    /// not known; then only a capture in front of its app does).
    async fn shows_window(
        &self,
        target: &backend::ShotTarget,
        front: bool,
        app: &str,
        frame: Option<&B::Id>,
    ) -> bool {
        if !self.shot_app(target).eq_ignore_ascii_case(app) {
            return false;
        }
        let Some(frame) = frame else {
            return front;
        };
        let Some(windows) = self.b.app_windows(&app.to_lowercase()).await else {
            return false;
        };
        let infos = futures_util::future::join_all(windows.iter().map(|w| self.b.info(w, 0))).await;
        let shown: Vec<(&B::Id, &Info<B::Id>)> = windows
            .iter()
            .zip(infos.iter())
            .filter(|(_, i)| i.showing)
            .collect();
        render::pick_window(&shown, &target.caption, front).as_ref() == Some(frame)
    }

    /// The visible interactive elements of the window `target` names (of
    /// `app`, allowed; `front`: the window in front), with their screen
    /// boxes, those of its web page or document first: one tree read, then
    /// one box read each.
    async fn mark_candidates(
        &self,
        target: &backend::ShotTarget,
        app: &str,
        front: bool,
    ) -> R<Vec<MarkCandidate<B::Id>>> {
        self.b.enable().await;
        let app = app.to_lowercase();
        let windows = self.app_windows(&app).await?;
        let fetch = |limit| Fetch {
            only_showing: true,
            text_limit: TREE_TEXT_LIMIT,
            limit,
            actions: true,
            stop_roles: &[],
            offscreen: false,
        };
        let (found, cache, _) = self
            .read_app(
                Some(&app),
                &windows,
                Cache::new(),
                fetch(1000),
                fetch(PREFETCH_MORE),
                |c| match render::window_titled(c, &windows, &target.caption, front) {
                    Some(w) => render::mark_candidates(c, &w, MARKS_SEEN).map(Some),
                    None => Ok(None),
                },
            )
            .await;
        let mut found = found.ok_or_else(|| {
            format!(
                "no single window of '{app}' titled {} in the accessibility tree",
                render::py_repr(&render::short_title(&target.caption))
            )
        })?;
        // Stable: document order within each part.
        found.sort_by_key(|(_, in_doc)| !in_doc);
        found.truncate(MARKS_BOXES);
        let ids: Vec<B::Id> = found.into_iter().map(|(id, _)| id).collect();
        let boxes = trace::time("element_boxes", self.b.element_boxes(target, &ids)).await;
        Ok(ids
            .into_iter()
            .zip(boxes)
            .filter_map(|(id, area)| {
                let area = area.filter(|b| b.2 >= 2.0 && b.3 >= 2.0)?;
                let mut info = cache.get(&id)?.clone();
                info.children.clear();
                Some(MarkCandidate {
                    id,
                    info,
                    app: app.clone(),
                    area,
                })
            })
            .collect())
    }

    /// The marks to draw on a capture of screen area `area` whose part
    /// `kept` is sent, from `found` (`mark_candidates`), their ids
    /// registered; and the reply's line about them.
    async fn choose_marks(
        &self,
        found: R<Vec<MarkCandidate<B::Id>>>,
        area: Option<(f64, f64, f64, f64)>,
        kept: shot::Frac,
    ) -> (Vec<shot::Mark>, String) {
        let found = match (found, area) {
            (Err(e), _) => return (Vec::new(), format!("no marks: {e}")),
            (Ok(_), None) => {
                return (
                    Vec::new(),
                    "no marks: the screen area of the capture is unknown here".into(),
                );
            }
            (Ok(f), Some((ax, ay, aw, ah))) => f
                .into_iter()
                .map(|c| {
                    let (x, y, w, h) = c.area;
                    let rect = shot::Frac {
                        x: (x - ax) / aw,
                        y: (y - ay) / ah,
                        w: w / aw,
                        h: h / ah,
                    };
                    (c, rect)
                })
                .collect::<Vec<_>>(),
        };
        let rects: Vec<shot::Frac> = found.iter().map(|(_, r)| *r).collect();
        let picked = shot::choose_marks(&rects, kept, MARKS_MAX);
        if picked.is_empty() {
            let line = "no marks: no interactive element with a known box in view";
            return (Vec::new(), line.into());
        }
        let mut marks = Vec::with_capacity(picked.len());
        let mut legend = Vec::with_capacity(picked.len());
        for i in picked {
            let (c, rect) = &found[i];
            let rid = self.add_ref(&c.id, &c.info, &c.app).await;
            marks.push(shot::Mark {
                id: rid,
                rect: *rect,
            });
            legend.push(mark_legend(rid, &c.info));
        }
        (marks, format!("marks: {}", legend.join(", ")))
    }

    /// Capture the active window, or `background` (from `background_shot`)
    /// where it is. With `region` (pixels of the last screenshot): capture
    /// again and keep only that part, at up to full resolution, mapped so
    /// image_x/image_y refer to the zoomed image.
    pub(crate) async fn screenshot(
        &self,
        a: &Json,
        background: Option<(backend::ShotTarget, bool)>,
    ) -> R<Out> {
        let region = region_arg(a)?;
        let rid = match a.get("id") {
            None | Some(Json::Null) => None,
            Some(v) => Some(
                v.as_i64()
                    .ok_or("id must be an element id from tree/find")?,
            ),
        };
        if rid.is_some() && region.is_some() {
            return Err("pass `region` or `id`, not both".into());
        }
        // A path to save at is checked before anything is captured.
        let save_to = match a.get("save_to").and_then(Json::as_str) {
            Some(raw) => {
                let home = home_dir();
                let path =
                    expand_path(raw, home.as_deref()).map_err(|e| format!("save_to: {e}"))?;
                Some(spill::check_save_path(&path, home.as_deref())?)
            }
            None => None,
        };
        // The window captured is the one checked: read once, its app by
        // its process.
        let named = background.is_some();
        let (mut target, mut behind) = match background {
            Some((t, active)) => (t, !active),
            None => (
                trace::time("shot_target", self.b.shot_target())
                    .await
                    .map_err(|e| format!("screenshot failed: {e}"))?,
                false,
            ),
        };
        // `id`: the element's window, captured where it is when it is
        // not the one in front (KDE) and no `window` named another.
        let element = match rid {
            Some(rid) => {
                let r = self.resolve_ref(rid).await?;
                // Its window by the element's own frame, not by a title
                // another window may share.
                let (frame, title) = match self.b.window_of(&r.id).await {
                    Some((f, t)) => (Some(f), t),
                    None => (None, String::new()),
                };
                if !self
                    .shows_window(&target, !behind, &r.app, frame.as_ref())
                    .await
                {
                    let found = match (named, title.is_empty()) {
                        (false, false) => self.background_shot(&title).await,
                        _ => None,
                    };
                    let mut shown = None;
                    if let Some((t, active)) = found
                        && self.shows_window(&t, active, &r.app, frame.as_ref()).await
                    {
                        shown = Some((t, !active));
                    }
                    let Some(shown) = shown else {
                        let how = match named {
                            true => "",
                            false => "; pass window=… to bring it to the front",
                        };
                        let title = render::short_title(&title);
                        let caption = render::short_title(&target.caption);
                        return Err(match title == caption {
                            true => format!(
                                "id {rid} is in another window titled {title}, not in the \
                                 one captured; bring it to the front (act on it) first"
                            ),
                            false => {
                                format!("id {rid} is in window {title}, not in {caption}{how}")
                            }
                        });
                    };
                    (target, behind) = shown;
                }
                Some((rid, r.id))
            }
            None => None,
        };
        // The zoom's screen area, from the map of the image it was read
        // in: of the window that image showed, captured again where it is
        // when another one is in front now.
        let zoom = match region {
            Some(r) => {
                let map = (*self.last_shot.lock().await)
                    .ok_or("region needs a screenshot taken first (its pixels)")?;
                let shown = self.shot_window.lock().await.clone();
                if let Some((handle, caption)) =
                    shown.filter(|(h, _)| !h.is_empty() && *h != target.handle)
                {
                    let again = match named {
                        true => None,
                        false => self.background_shot(&caption).await,
                    };
                    let Some((t, active)) = again.filter(|(t, _)| t.handle == handle) else {
                        return Err(format!(
                            "region is of the screenshot of {}, not of {}; take a new \
                             screenshot",
                            render::short_title(&caption),
                            render::short_title(&target.caption)
                        ));
                    };
                    (target, behind) = (t, !active);
                }
                Some((r, map.area_of(r)))
            }
            None => None,
        };
        let app = self.shot_app(&target);
        if !self.is_allowed(&app) {
            if behind {
                return Err(refusal(format!(
                    "window {} of app '{}' is not in {}",
                    target.describe(),
                    target.app,
                    self.allow_file.display()
                )));
            }
            return Err(self.active_refusal(&target.app, Some(&target)).await);
        }
        self.permit(&app).await?;
        *self.last_shot.lock().await = None;
        *self.shot_window.lock().await = None;
        *self.shot_behind.lock().await =
            behind.then(|| (target.handle.clone(), target.caption.clone()));
        // The marks' tree read runs while the window is captured.
        // So does the element's box read.
        let capture = trace::time("capture", self.b.screenshot(&target));
        let boxed = async {
            match &element {
                Some((_, id)) => {
                    let ids = std::slice::from_ref(id);
                    trace::time("element_boxes", self.b.element_boxes(&target, ids))
                        .await
                        .pop()
                        .flatten()
                }
                None => None,
            }
        };
        let (shot, found, boxed) = if arg_b(a, "marks", false) {
            let marks = trace::time(
                "mark_candidates",
                self.mark_candidates(&target, &app, !behind),
            );
            let (shot, found, boxed) = tokio::join!(capture, marks, boxed);
            (shot, Some(found), boxed)
        } else {
            let (shot, boxed) = tokio::join!(capture, boxed);
            (shot, None, boxed)
        };
        let Shot { path, pixels, area } = shot.map_err(|e| format!("screenshot failed: {e}"))?;
        let erid = element.as_ref().map(|(rid, _)| *rid);
        let frac = match (zoom, erid, area) {
            (None, Some(rid), Some(area)) => {
                let shown = boxed.and_then(|b| region_frac(area, around(b)));
                shown.ok_or_else(|| {
                    let _ = std::fs::remove_file(&path);
                    match boxed {
                        None => format!("id {rid}: its screen box is unknown here"),
                        Some(_) => format!(
                            "id {rid} is outside the window's visible area; \
                             act scroll_to brings it into view"
                        ),
                    }
                })?
            }
            (None, Some(rid), None) => {
                let _ = std::fs::remove_file(&path);
                return Err(format!(
                    "id {rid}: the screen area of the capture is unknown here"
                ));
            }
            (None, None, _) => shot::Frac::ALL,
            (Some((_, want)), _, Some(area)) => region_frac(area, want).ok_or_else(|| {
                let _ = std::fs::remove_file(&path);
                "region is outside the active window now; take a new screenshot".to_string()
            })?,
            (Some(_), _, None) => {
                let _ = std::fs::remove_file(&path);
                return Err("region: the screen area of the capture is unknown here".into());
            }
        };
        // Claude refuses larger images (shot::MAX_PIXELS is kept too).
        let max = arg_i(a, "max_size", SHOT_MAX_SIZE).clamp(64, i64::from(shot::MAX_SIDE)) as u32;
        let inline = arg_b(a, "inline", true) && save_to.is_none();
        let (marks, marks_line) = match found {
            Some(found) => {
                let (m, line) = self.choose_marks(found, area, frac).await;
                (m, Some(line))
            }
            None => (Vec::new(), None),
        };
        // Converting, shrinking and encoding take milliseconds: keep other
        // calls moving.
        let file = path.clone();
        let done = trace::time(
            "convert+encode",
            tokio::task::spawn_blocking(move || {
                shot::finish(&file, pixels, max, frac, inline, &marks)
            }),
        )
        .await
        .map_err(|e| e.to_string())??;
        // The screen area the image shows: the part of the capture kept.
        let area = area.map(|(x, y, w, h)| {
            let k = done.kept;
            (x + k.x * w, y + k.y * h, k.w * w, k.h * h)
        });
        let map = area.and_then(|a| ShotMap::new(done.size, a));
        *self.last_shot.lock().await = map;
        *self.shot_window.lock().await = Some((target.handle.clone(), target.caption.clone()));
        let (iw, ih) = done.size;
        // The image inline is all the agent sees (it is told not to read
        // the file): no path to read, no file left behind. Only
        // inline=false keeps the file and names it.
        let mut text = if inline {
            let _ = std::fs::remove_file(&path);
            format!("{iw}x{ih} px")
        } else if let Some(dest) = save_to {
            // The caller's copy is all that is left: the private file goes.
            let _ = std::fs::remove_file(&path);
            let shown = dest.display().to_string();
            let png = done.png.clone();
            tokio::task::spawn_blocking(move || spill::save(&dest, &png))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| format!("save_to: cannot write {shown}: {e}"))?;
            format!("{shown}\n{iw}x{ih} px")
        } else {
            format!("{path}\n{iw}x{ih} px")
        };
        if let (Some((x, y, w, h)), Some(_)) = (area, map) {
            // How to click a point in it is in the server instructions.
            let r = |v: f64| (v * 100.0).round() / 100.0;
            text.push_str(&format!(
                " of screen area at ({},{}), {}x{}",
                r(x),
                r(y),
                r(w),
                r(h)
            ));
        }
        if behind {
            text.push_str(&format!(
                "; captured in background: {} is not in front",
                render::short_title(&target.caption)
            ));
        }
        if let Some(((x, y, w, h), _)) = zoom {
            text.push_str(&format!(
                " (zoom of region [{x}, {y}, {w}, {h}] of the previous screenshot; \
                 image_x/image_y now refer to this image)"
            ));
        }
        if let Some(rid) = erid {
            text.push_str(&format!(
                " (element {rid} and {SHOT_ID_MARGIN} px around it; image_x/image_y refer to \
                 this image)"
            ));
        }
        if let Some(line) = marks_line {
            text.push('\n');
            text.push_str(&line);
        }
        Ok(Out {
            text,
            images: if inline {
                let (bytes, mime) = done.inline();
                vec![(shot::base64(bytes), mime)]
            } else {
                Vec::new()
            },
            structured: None,
        })
    }
}

/// One entry of the marks' legend: `[id] role 'name'`.
fn mark_legend<Id>(rid: u64, info: &Info<Id>) -> String {
    let name = info.name.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut short: String = name.chars().take(MARKS_NAME_CHARS).collect();
    if short.len() < name.len() {
        short.push('…');
    }
    match short.is_empty() {
        true => format!("[{rid}] {}", info.role),
        false => format!("[{rid}] {} {}", info.role, render::py_repr(&short)),
    }
}
