//! Linux backend: AT-SPI for reading and acting, uinput for keyboard and
//! buttons, and the compositor (KWin or Hyprland) for windows and the cursor.

mod apps;
mod atspi;
mod backend_impl;
mod clipboard;
mod file_dialog;
mod focus;
mod geometry;
mod hit_test;
mod hypr_windows;
mod hyprland;
mod image;
pub mod indicator;
mod indicator_draw;
mod indicator_proc;
mod input;
mod konsole;
mod kwin;
mod launch;
mod paste;
mod process;
mod roles;
mod shot;
mod takeover;
mod terminals;
mod window_list;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use crate::backend::R;
use crate::linux::atspi::A11y;
use crate::linux::focus::FocusRecord;
use crate::linux::hyprland::Hypr;
use crate::linux::indicator_proc::IndicatorProc;
use crate::linux::input::Input;
use crate::linux::kwin::KWin;

enum Compositor {
    Kde(KWin),
    Hyprland(Hypr),
}

pub struct LinuxBackend {
    session: zbus::Connection,
    a11y: Arc<A11y>,
    comp: Compositor,
    input: Arc<Input>,
    /// Process id per AT-SPI bus name (stable for a connection's lifetime).
    pids: Mutex<HashMap<String, Option<u32>>>,
    /// Toolkit name per AT-SPI bus name.
    toolkits: Mutex<HashMap<String, String>>,
    /// What each `try_focus` method did so far, per AT-SPI bus and role.
    focus_record: Mutex<FocusRecord>,
    /// KWin refused ScreenShot2; use spectacle from now on.
    shot_unauthorized: AtomicBool,
    indicator: tokio::sync::Mutex<IndicatorProc>,
    /// The user's input and the stop shortcut (watched from `warm_up`).
    takeover: Arc<crate::takeover::Takeover>,
}

impl LinuxBackend {
    /// Hyprland when HYPRLAND_INSTANCE_SIGNATURE is set, otherwise KDE;
    /// DESKTOP_MCP_BACKEND=kde|hyprland overrides.
    pub async fn new() -> R<Self> {
        let session = zbus::Connection::session()
            .await
            .map_err(|e| format!("session bus: {e}"))?;
        let a11y = Arc::new(A11y::connect(&session).await?);
        let forced = std::env::var("DESKTOP_MCP_BACKEND")
            .unwrap_or_default()
            .to_lowercase();
        let hypr = match forced.as_str() {
            "hyprland" => Some(Hypr::from_env().ok_or("HYPRLAND_INSTANCE_SIGNATURE is not set")?),
            "kde" => None,
            "" => Hypr::from_env(),
            other => {
                return Err(format!(
                    "unknown DESKTOP_MCP_BACKEND '{other}' (kde, hyprland)"
                ));
            }
        };
        let comp = match hypr {
            Some(h) => Compositor::Hyprland(h),
            None => Compositor::Kde(KWin::new(session.clone()).await?),
        };
        let absolute = matches!(comp, Compositor::Kde(_));
        // Focus events keep the hint `focused` reports current (on KDE,
        // without it `type_text` also falls back to pasting more often).
        // The others let `act` return as soon as a menu or dialog opened,
        // and `wait_for` wait for the app to change rather than poll it.
        // With all but focus (state changes cover it) listened to, a read
        // of an app's tree is reused while the app sends none.
        let (_, actions, changes, reads) = tokio::join!(
            a11y.track_focus(),
            a11y.track_actions(),
            a11y.track_changes(),
            a11y.track_reads()
        );
        if actions.is_ok() && changes.is_ok() && reads.is_ok() {
            a11y.set_reads_live();
        }
        Ok(LinuxBackend {
            session,
            a11y,
            comp,
            input: Arc::new(Input::new(absolute)),
            pids: Mutex::new(HashMap::new()),
            toolkits: Mutex::new(HashMap::new()),
            focus_record: Mutex::new(FocusRecord::default()),
            shot_unauthorized: AtomicBool::new(false),
            indicator: tokio::sync::Mutex::new(IndicatorProc::default()),
            takeover: Arc::new(crate::takeover::Takeover::from_env()),
        })
    }
}
