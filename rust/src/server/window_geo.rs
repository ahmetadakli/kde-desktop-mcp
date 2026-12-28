//! Windows in arguments and replies: position, size, state, virtual desktop.

use serde_json::Value as Json;

use crate::backend::{R, WindowChange, WindowGeo};
use crate::{backend, render};

/// `desktops: 1 "Main" (current), 2 "Web"`; Hyprland: `workspaces: …`
/// with the monitor each is on.
pub(crate) fn desktops_line(list: &[backend::Desktop]) -> String {
    let hypr = list.iter().any(|d| !d.output.is_empty());
    let items: Vec<String> = list
        .iter()
        .map(|d| {
            // Hyprland's named workspaces have no number (0).
            let mut s = if d.number == 0 {
                render::py_repr(&d.name)
            } else {
                d.number.to_string()
            };
            if d.number != 0 && d.name != s {
                s.push_str(&format!(" {}", render::py_repr(&d.name)));
            }
            match (d.current, d.output.is_empty()) {
                (true, true) => s.push_str(" (current)"),
                (true, false) => s.push_str(&format!(" (shown on {})", d.output)),
                (false, false) => s.push_str(&format!(" (on {})", d.output)),
                (false, true) => {}
            }
            s
        })
        .collect();
    format!(
        "{}: {}",
        if hypr { "workspaces" } else { "desktops" },
        items.join(", ")
    )
}

/// move_window's `desktop`: a number or a name; None when absent.
pub(crate) fn desktop_arg(a: &Json) -> R<Option<String>> {
    match a.get("desktop") {
        None | Some(Json::Null) => Ok(None),
        Some(Json::Number(n)) => Ok(Some(n.to_string())),
        Some(Json::String(s)) if !s.trim().is_empty() => Ok(Some(s.trim().to_string())),
        Some(_) => Err("desktop must be a desktop number or name".into()),
    }
}

/// Whether a window shows what `change` asked for (within a pixel, as
/// fractional scaling rounds sizes).
pub(crate) fn window_reached(w: &WindowGeo, c: &WindowChange) -> bool {
    let near = |want: Option<f64>, got: f64| want.is_none_or(|v| (v - got).abs() <= 1.0);
    let state = match c.state.as_deref() {
        Some("maximize") => w.maximized && !w.minimized,
        Some("minimize") => w.minimized,
        Some("restore") => !w.maximized && !w.minimized,
        _ => true,
    };
    state && near(c.x, w.x) && near(c.y, w.y) && near(c.width, w.width) && near(c.height, w.height)
}

/// Whether two reads of windows can be the same window by their handles
/// (`id`, 0 where the backend has none): two windows of a process can
/// share a title.
pub(crate) fn same_id(a: &WindowGeo, b: &WindowGeo) -> bool {
    a.id == 0 || b.id == 0 || a.id == b.id
}

/// `"title" [app] at (x,y) WxH {active,maximized} on OUTPUT, desktop 2`.
pub(crate) fn describe_window(w: &WindowGeo) -> String {
    let states: Vec<&str> = [
        (w.active, "active"),
        (w.maximized, "maximized"),
        (w.minimized, "minimized"),
    ]
    .iter()
    .filter(|(on, _)| *on)
    .map(|(_, s)| *s)
    .collect();
    let mut line = format!(
        "{} [{}] at ({},{}) {}x{}",
        render::py_repr(&w.title),
        w.app,
        w.x,
        w.y,
        w.width,
        w.height
    );
    if !states.is_empty() {
        line.push_str(&format!(" {{{}}}", states.join(",")));
    }
    if !w.output.is_empty() {
        line.push_str(&format!(" on {}", w.output));
    }
    match w.desktops.as_slice() {
        [] => {}
        [all] if all == "all" => line.push_str(", all desktops"),
        [one] => line.push_str(&format!(", desktop {one}")),
        many => line.push_str(&format!(", desktops {}", many.join(","))),
    }
    for t in &w.terminals {
        line.push_str(&format!(
            "\n  {}: {} (in {})",
            t.tty,
            render::py_repr(&t.command),
            t.cwd
        ));
    }
    line
}
