//! What a screenshot captures, and the capture tools' results.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde_json::Value as Json;

use crate::backend::{Backend, R, ShotTarget};
use crate::linux::apps::{app_by_pid_or_class, named_by_class};
use crate::linux::{Compositor, LinuxBackend, kwin};

impl LinuxBackend {
    /// The compositor's caption of the active window.
    /// `Backend::shot_target` by the pid of the window in front alone.
    pub(super) async fn shot_target_by_pid(&self) -> R<ShotTarget> {
        match &self.comp {
            Compositor::Kde(kwin) => {
                let frame = kwin.active_frame().await?.ok_or("no active window")?;
                let Some(pid) = frame.pid else {
                    return kde_target(&HashMap::new(), frame);
                };
                // The AT-SPI app in front, when it is this window's
                // process, spares a scan of every app.
                let name = self.a11y.active_app().await;
                let names = match !name.is_empty() && self.active_pid().await == Some(pid) {
                    true => HashMap::from([(i64::from(pid), name)]),
                    false => self.app_names_by_pid().await,
                };
                kde_target(&names, frame)
            }
            Compositor::Hyprland(h) => {
                let c = h.active_window().await?.ok_or("no active window")?;
                Ok(hypr_target(&self.app_names_by_pid().await, &c))
            }
        }
    }
}

/// A new, empty file only this user can read, for a screenshot, in the
/// private screenshot directory (`spill`). Creating it exclusively means a
/// planted file or symlink makes this fail instead of being written
/// through.
pub(super) fn temp_png() -> R<(PathBuf, std::fs::File)> {
    let dir = crate::spill::dir(&crate::spill::SHOTS)
        .ok_or("screenshot: no directory for the image (HOME is not set)")?;
    crate::spill::create(&dir, &crate::spill::SHOTS)
        .map_err(|e| format!("screenshot: cannot create a file in {}: {e}", dir.display()))
}

/// Whether an external capture tool (`tool`) wrote the image: Err with
/// the real cause (not installed, its exit status and stderr, an empty
/// file). The file goes on failure.
pub(super) fn tool_wrote(
    tool: &str,
    out: std::io::Result<std::process::Output>,
    path: &Path,
) -> R<()> {
    let failed = match out {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Some(format!("{tool} is not installed"))
        }
        Err(e) => Some(format!("{tool} could not run: {e}")),
        Ok(o) if !o.status.success() => {
            let err = String::from_utf8_lossy(&o.stderr);
            let err = err.trim();
            Some(match err.is_empty() {
                true => format!("{tool} failed ({})", o.status),
                false => format!("{tool} failed ({}): {err}", o.status),
            })
        }
        Ok(_) if !std::fs::metadata(path).is_ok_and(|m| m.len() > 0) => {
            Some(format!("{tool} wrote no image"))
        }
        Ok(_) => None,
    };
    match failed {
        Some(e) => {
            let _ = std::fs::remove_file(path);
            Err(e)
        }
        None => Ok(()),
    }
}

/// A screenshot's target from KWin's active frame.
pub(super) fn kde_target(names: &HashMap<i64, String>, f: kwin::Frame) -> R<ShotTarget> {
    let handle = f.handle.ok_or_else(|| {
        format!(
            "KWin gave no capture handle for the active window '{}'",
            f.caption
        )
    })?;
    let pid = f.pid.map(i64::from);
    Ok(ShotTarget {
        app: app_by_pid_or_class(names, pid, &f.class),
        by_class: named_by_class(names, pid),
        caption: f.caption,
        class: f.class,
        area: Some(f.area),
        client: f.client,
        handle,
    })
}

/// A screenshot's target from Hyprland's active client.
pub(super) fn hypr_target(names: &HashMap<i64, String>, c: &Json) -> ShotTarget {
    let class = c["class"].as_str().unwrap_or_default().to_string();
    ShotTarget {
        app: app_by_pid_or_class(names, c["pid"].as_i64(), &class),
        by_class: named_by_class(names, c["pid"].as_i64()),
        caption: c["title"].as_str().unwrap_or_default().to_string(),
        class,
        area: hypr_area(c),
        client: None,
        handle: c["address"].as_str().unwrap_or_default().to_string(),
    }
}

/// A Hyprland client's (x, y, width, height).
pub(super) fn hypr_area(c: &Json) -> Option<(f64, f64, f64, f64)> {
    Some((
        c["at"][0].as_f64()?,
        c["at"][1].as_f64()?,
        c["size"][0].as_f64()?,
        c["size"][1].as_f64()?,
    ))
}

/// Err unless the window in front now (`now`, its handle) is the one the
/// screenshot was checked for: a capture of whatever is in front would
/// otherwise show a window nobody checked.
pub(super) fn still_target(target: &ShotTarget, now: Option<&str>) -> R<()> {
    match now {
        Some(h) if h == target.handle => Ok(()),
        _ => Err(format!(
            "the active window changed from {} during the screenshot; nothing captured, \
             take a new one",
            target.describe()
        )),
    }
}
