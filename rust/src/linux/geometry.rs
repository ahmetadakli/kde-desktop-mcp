//! Boxes and points: what is scrolled away, covers another, or can be clicked.

use crate::backend::{NO_AREA, NOT_ACTIVE, R};

/// Levels `scroll_container` walks up looking for a scrollable ancestor.
pub(super) const SCROLL_CONTAINER_LEVELS: usize = 40;

/// Roles of what scrolls under the wheel.
pub(super) const SCROLL_ROLES: [&str; 8] = [
    "scroll pane",
    "viewport",
    "list",
    "list box",
    "tree",
    "tree table",
    "table",
    "document web",
];

/// Item views: in Qt they scroll themselves, and the rows scrolled out of
/// them read neither SHOWING nor VISIBLE. In a web page they are plain
/// <ul> and <table> elements that do not scroll.
pub(super) const ITEM_VIEW_ROLES: [&str; 5] = ["list", "list box", "tree", "tree table", "table"];

/// Of the ancestors `chain` (role, showing), nearest first, which one the
/// wheel scrolls the element in: the nearest showing one of SCROLL_ROLES,
/// except that an item view inside a web page gives way to the page (or
/// a scroll pane between them).
pub(super) fn pick_scroll_container(chain: &[(String, bool)]) -> Option<usize> {
    let first = chain
        .iter()
        .position(|(role, showing)| *showing && SCROLL_ROLES.contains(&role.as_str()))?;
    if !ITEM_VIEW_ROLES.contains(&chain[first].0.as_str()) {
        return Some(first);
    }
    let web = chain.iter().position(|(role, _)| role == "document web");
    match web {
        Some(web) if web > first => chain[first + 1..=web]
            .iter()
            .position(|(role, showing)| {
                *showing && matches!(role.as_str(), "scroll pane" | "viewport" | "document web")
            })
            .map(|i| first + 1 + i),
        _ => Some(first),
    }
}

/// Whether an element that is not SHOWING is scrolled out of view rather
/// than hidden: still VISIBLE, or (Qt marks rows scrolled out of an item
/// view invisible) a row of an item view that is showing (`parent`: its
/// parent's role and SHOWING). A closed combo box's list is not showing.
pub(super) fn scrolled_away(visible: bool, parent: Option<(&str, bool)>) -> bool {
    visible || parent.is_some_and(|(role, showing)| showing && ITEM_VIEW_ROLES.contains(&role))
}

/// The centre of the part of `pane` that lies inside `window` (both in
/// the same coordinates), moved from `pane`'s own centre: what to add to
/// that centre on screen. None when no part of it is inside.
pub(super) fn clip_offset(
    pane: (i32, i32, i32, i32),
    window: (i32, i32, i32, i32),
) -> Option<(i32, i32)> {
    let (px, py, pw, ph) = pane;
    let (wx, wy, ww, wh) = window;
    let (x0, y0) = (px.max(wx), py.max(wy));
    let (x1, y1) = ((px + pw).min(wx + ww), (py + ph).min(wy + wh));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let mid = |a: i32, b: i32| (a as i64 + b as i64) / 2;
    Some((
        (mid(x0, x1) - mid(px, px + pw)) as i32,
        (mid(y0, y1) - mid(py, py + ph)) as i32,
    ))
}

/// Whether extents (x, y, w, h) have no on-screen area: zero width or
/// height.
pub(super) fn zero_size(ext: &R<(i32, i32, i32, i32)>) -> bool {
    matches!(ext, Ok((_, _, w, h)) if *w <= 0 || *h <= 0)
}

/// Whether a box (x, y, w, h) with area holds the point (`px`, `py`).
pub(super) fn box_holds((x, y, w, h): (i32, i32, i32, i32), px: i32, py: i32) -> bool {
    w > 0 && h > 0 && (x..x + w).contains(&px) && (y..y + h).contains(&py)
}

/// Whether a showing top-level of the app in front that is not its
/// active window may cover a point of it: anything but another frame or
/// dialog (behind the active one) and a tool tip (a popup menu or a
/// combo box's list is its own window, placed where AT-SPI does not say).
pub(super) fn may_cover(role: &str) -> bool {
    // Plain top-levels (a Qt widget window is a "filler") are windows,
    // which KWin's stacking order answers for; only popups need this.
    !matches!(role, "frame" | "dialog" | "tool tip" | "filler")
}

/// Screen centre of an element from its extents in window coordinates
/// and the active window's origin, once its window is known to be active.
/// An element without an area says so whether its window is active or not.
pub(super) fn screen_center(
    frame_active: bool,
    ext: R<(i32, i32, i32, i32)>,
    origin: &R<(f64, f64)>,
) -> R<(i32, i32)> {
    if zero_size(&ext) {
        return Err(NO_AREA.into());
    }
    if !frame_active {
        return Err(NOT_ACTIVE.into());
    }
    let (x, y, w, h) = ext?;
    let (gx, gy) = origin.clone()?;
    Ok((
        (gx + x as f64 + w as f64 / 2.0) as i32,
        (gy + y as f64 + h as f64 / 2.0) as i32,
    ))
}
