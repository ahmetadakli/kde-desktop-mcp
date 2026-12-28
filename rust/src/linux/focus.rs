//! Which ways to focus an element work in an app, remembered per app and role.

use std::collections::HashMap;
use std::hash::Hash;
use std::time::Duration;

use crate::linux::LinuxBackend;
use crate::linux::atspi::Obj;

/// How long a focus request may take to show in the element's state.
/// Qt reports focus about 3 ms after a GrabFocus that works.
pub(super) const FOCUS_POLL: Duration = Duration::from_millis(20);

/// The same for Gecko, which applies focus in the page's own process: a
/// grab that works may show only after tens of ms there.
pub(super) const FOCUS_POLL_GECKO: Duration = Duration::from_millis(150);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum FocusMethod {
    GrabFocus,
    SetFocusAction,
}

/// Failures in a row of a focus method, on elements of one role in one app,
/// after which `try_focus` skips it there (Qt widgets mostly ignore both
/// methods, and each try costs a poll).
const FOCUS_FAILS_TO_SKIP: u32 = 2;

/// Skips after which a skipped method is tried once more, so an app or
/// role where it works again gets it back.
pub(super) const FOCUS_RETRY_AFTER: u32 = 8;

/// What each `try_focus` method did so far, per (app bus, role). Keyed by
/// role, so one element that cannot take focus (a label, a disabled row)
/// does not turn a method off for the whole app.
#[derive(Default)]
pub(super) struct FocusRecord {
    map: HashMap<(String, String, FocusMethod), Tried>,
}

impl FocusRecord {
    /// Whether to try `m` on an element of `role` in the app on `bus`;
    /// counts a skip when not.
    pub(super) fn should_try(&mut self, bus: &str, role: &str, m: FocusMethod) -> bool {
        let Some(t) = self.map.get_mut(&(bus.to_string(), role.to_string(), m)) else {
            return true;
        };
        if t.fails < FOCUS_FAILS_TO_SKIP || t.skipped >= FOCUS_RETRY_AFTER {
            t.skipped = 0;
            return true;
        }
        t.skipped += 1;
        false
    }

    pub(super) fn note(&mut self, bus: &str, role: &str, m: FocusMethod, worked: bool) {
        let t = self
            .map
            .entry((bus.to_string(), role.to_string(), m))
            .or_default();
        t.fails = if worked { 0 } else { t.fails.saturating_add(1) };
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Tried {
    /// Failures since the last success.
    fails: u32,
    /// Tries skipped since the last one made.
    skipped: u32,
}

impl LinuxBackend {
    // ------------------------------------------------------------ focus

    pub(super) fn focus_should_try(&self, id: &Obj, role: &str, m: FocusMethod) -> bool {
        self.focus_record
            .lock()
            .unwrap()
            .should_try(&id.bus, role, m)
    }

    pub(super) fn focus_note(&self, id: &Obj, role: &str, m: FocusMethod, worked: bool) {
        self.focus_record
            .lock()
            .unwrap()
            .note(&id.bus, role, m, worked);
    }
}
