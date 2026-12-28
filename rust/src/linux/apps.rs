//! Apps, their processes and names.

use std::collections::HashMap;
use std::time::Duration;

use serde_json::Value as Json;
use zbus::zvariant::OwnedObjectPath;

use crate::linux::atspi::Obj;
use crate::linux::{LinuxBackend, kwin};

pub(super) const APP_ROOT: &str = "/org/a11y/atspi/accessible/root";

/// The app of a window as the allowlist names it: the AT-SPI name of its
/// process, so one allowlist works everywhere; else its class, for apps
/// without accessibility.
pub(super) fn app_by_pid_or_class(
    names: &HashMap<i64, String>,
    pid: Option<i64>,
    class: &str,
) -> String {
    pid.and_then(|p| names.get(&p))
        .filter(|n| !n.is_empty())
        .map(String::as_str)
        .unwrap_or(class)
        .to_lowercase()
}

/// Whether `app_by_pid_or_class` fell back to the class.
pub(super) fn named_by_class(names: &HashMap<i64, String>, pid: Option<i64>) -> bool {
    !pid.and_then(|p| names.get(&p))
        .is_some_and(|n| !n.is_empty())
}

/// How recent `active_app`'s look at the app in front must be for
/// `active_pid` to take its answer (it runs right after one).
pub(super) const ACTIVE_PID_AGE: Duration = Duration::from_millis(1000);

impl LinuxBackend {
    pub(super) fn app_of(o: &Obj) -> Obj {
        Obj::new(&o.bus, OwnedObjectPath::try_from(APP_ROOT).unwrap())
    }

    pub(super) async fn pid(&self, bus: &str) -> Option<u32> {
        if let Some(p) = self.pids.lock().unwrap().get(bus) {
            return *p;
        }
        let p = self.a11y.pid(bus).await;
        self.pids.lock().unwrap().insert(bus.to_string(), p);
        p
    }

    /// AT-SPI apps with their process id (None when unknown), name and
    /// top-level windows, from one registry scan.
    pub(super) async fn apps_with_pids(&self) -> Vec<(Option<u32>, Obj, String, Vec<Obj>)> {
        let apps = self.a11y.apps_with_windows().await;
        let pids =
            futures_util::future::join_all(apps.iter().map(|(app, _, _)| self.pid(&app.bus))).await;
        pids.into_iter()
            .zip(apps)
            .map(|(pid, (app, name, windows))| (pid, app, name, windows))
            .collect()
    }

    /// The allowlist plus pids of AT-SPI apps sorted against it, for the
    /// KWin window scripts.
    pub(super) fn allow_of(
        allowed: &[String],
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
    ) -> kwin::Allow {
        let named: Vec<(u32, String)> = apps
            .iter()
            .filter_map(|(pid, _, name, _)| Some(((*pid)?, name.clone())))
            .collect();
        kwin::Allow::new(allowed, &named)
    }

    pub(super) async fn kwin_allow(&self, allowed: &[String]) -> kwin::Allow {
        Self::allow_of(allowed, &self.apps_with_pids().await)
    }

    // ------------------------------------------------------------ Hyprland

    /// AT-SPI app name per process id, from one registry scan; the first
    /// app wins when a process registered several.
    pub(super) async fn app_names_by_pid(&self) -> HashMap<i64, String> {
        Self::names_by_pid(&self.apps_with_pids().await)
    }

    pub(super) fn names_by_pid(
        apps: &[(Option<u32>, Obj, String, Vec<Obj>)],
    ) -> HashMap<i64, String> {
        let mut out = HashMap::new();
        for (pid, _, name, _) in apps {
            if let Some(pid) = pid {
                out.entry(i64::from(*pid)).or_insert_with(|| name.clone());
            }
        }
        out
    }

    /// Prefer the AT-SPI name so one allowlist works for every Linux
    /// backend; fall back to the window class for apps without accessibility.
    pub(super) fn client_app_name(names: &HashMap<i64, String>, client: &Json) -> String {
        app_by_pid_or_class(
            names,
            client["pid"].as_i64(),
            client["class"].as_str().unwrap_or(""),
        )
    }

    // ------------------------------------------------------------ KDE

    pub(super) async fn toolkit(&self, bus: &str) -> String {
        if let Some(t) = self.toolkits.lock().unwrap().get(bus) {
            return t.clone();
        }
        let t = self.a11y.toolkit(bus).await;
        self.toolkits
            .lock()
            .unwrap()
            .insert(bus.to_string(), t.clone());
        t
    }
}
