//! Rectangles, frames, monitors and pixels.

/// Top-down 32-bit BGRA rows (GetDIBits) to packed RGB.
pub fn bgra_to_rgb(bgra: &[u8]) -> Vec<u8> {
    bgra.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|p| [p[2], p[1], p[0]])
        .collect()
}

/// Python's `rect.xcenter()`/`ycenter()`: left + width // 2.
pub fn center(left: i32, top: i32, right: i32, bottom: i32) -> Option<(i32, i32)> {
    let (w, h) = (right - left, bottom - top);
    (w > 0 && h > 0).then(|| (left + w.div_euclid(2), top + h.div_euclid(2)))
}

/// A rectangle as Win32 has it: left, top, right, bottom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn width(&self) -> i32 {
        self.right - self.left
    }
    pub fn height(&self) -> i32 {
        self.bottom - self.top
    }
}

/// The invisible resize borders around a window's visible frame: how far
/// its window rectangle reaches past the frame on each side.
pub fn borders(window: Rect, frame: Rect) -> Rect {
    Rect {
        left: frame.left - window.left,
        top: frame.top - window.top,
        right: window.right - frame.right,
        bottom: window.bottom - frame.bottom,
    }
}

/// The visible frame a change asks for (x, y, width, height), the values
/// not given kept from `frame`.
pub fn wanted_frame(
    frame: Rect,
    x: Option<f64>,
    y: Option<f64>,
    width: Option<f64>,
    height: Option<f64>,
) -> (i32, i32, i32, i32) {
    let px = |v: Option<f64>, keep: i32| v.map_or(keep, |v| v.round() as i32);
    (
        px(x, frame.left),
        px(y, frame.top),
        px(width, frame.width()).max(1),
        px(height, frame.height()).max(1),
    )
}

/// `window` without its invisible `borders`: its visible frame.
pub fn inset(window: Rect, borders: Rect) -> Rect {
    Rect {
        left: window.left + borders.left,
        top: window.top + borders.top,
        right: window.right - borders.right,
        bottom: window.bottom - borders.bottom,
    }
}

/// SetWindowPos arguments (x, y, cx, cy) that give the window the visible
/// frame `(x, y, w, h)`, its invisible borders added around it.
pub fn window_pos(frame: (i32, i32, i32, i32), borders: Rect) -> (i32, i32, i32, i32) {
    let (x, y, w, h) = frame;
    (
        x - borders.left,
        y - borders.top,
        w + borders.left + borders.right,
        h + borders.top + borders.bottom,
    )
}

/// A restored-position rectangle (WINDOWPLACEMENT, workspace coordinates:
/// relative to the work area) in screen coordinates.
pub fn workspace_to_screen(r: Rect, work: Rect, monitor: Rect) -> Rect {
    let (dx, dy) = (work.left - monitor.left, work.top - monitor.top);
    Rect {
        left: r.left + dx,
        top: r.top + dy,
        right: r.right + dx,
        bottom: r.bottom + dy,
    }
}

/// A monitor's name without the device prefix: "DISPLAY1" for `\\.\DISPLAY1`.
pub fn display_name(device: &str) -> String {
    device.trim_start_matches("\\\\.\\").to_string()
}

/// Scale factor of a monitor's effective DPI (96 is 100 %).
pub fn dpi_scale(dpi: u32) -> f64 {
    if dpi == 0 {
        return 1.0;
    }
    (dpi as f64 / 96.0 * 100.0).round() / 100.0
}
