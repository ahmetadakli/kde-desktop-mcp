//! Keys, buttons and modifiers held down, and letting go of them in every case.

use std::future::Future;

use serde_json::Value as Json;

use crate::backend::{Backend, R};
use crate::server::Server;

/// A key or mouse button the server pressed and has not released.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Held {
    /// Canonical key name (`canon_key`).
    Key(String),
    Button(String),
}

impl Held {
    pub(crate) fn name(&self) -> &str {
        match self {
            Held::Key(k) | Held::Button(k) => k,
        }
    }
}

/// Modifiers click, mouse and scroll take.
const MODIFIERS: [&str; 4] = ["ctrl", "shift", "alt", "meta"];

impl<B: Backend> Server<B> {
    // ------------------------------------------------------------ held input

    pub(crate) fn held_names(&self) -> Vec<String> {
        let held = self.held.lock().unwrap();
        held.iter().map(|h| h.name().to_string()).collect()
    }

    pub(crate) fn is_held(&self, h: &Held) -> bool {
        self.held.lock().unwrap().contains(h)
    }

    /// "; held: ctrl, left" while anything is held, for input replies.
    pub(crate) fn held_note(&self) -> String {
        let names = self.held_names();
        if names.is_empty() {
            String::new()
        } else {
            format!("; held: {}", names.join(", "))
        }
    }

    /// Press and record `h`. It is recorded first: a call cancelled during
    /// the press still leaves it for `release_all`.
    pub(crate) async fn press_held(&self, h: &Held) -> R<()> {
        self.held.lock().unwrap().push(h.clone());
        let pressed = match h {
            Held::Key(k) => self.b.key(k, true).await,
            Held::Button(b) => self.b.button(b, true).await,
        };
        if pressed.is_err() {
            self.forget(h);
        }
        pressed
    }

    /// Release `h` (even when not recorded: harmless, and it frees a key
    /// stuck some other way). Forgotten only once the release was sent, so
    /// a cancelled release is retried by `release_all`; a failed one is
    /// forgotten too, or every later reply would list it.
    pub(crate) async fn release_held(&self, h: &Held) -> R<()> {
        let released = match h {
            Held::Key(k) => self.b.key(k, false).await,
            Held::Button(b) => self.b.button(b, false).await,
        };
        self.forget(h);
        released
    }

    fn forget(&self, h: &Held) {
        let mut held = self.held.lock().unwrap();
        if let Some(i) = held.iter().rposition(|x| x == h) {
            held.remove(i);
        }
    }

    /// Release everything held, last pressed first, under the input lock
    /// (wait for the input running now). Called after a failed call, a
    /// cancelled one and at exit; returns the names released and the first
    /// error.
    pub(crate) async fn release_all(&self) -> (Vec<String>, R<()>) {
        let _input = self.input.lock().await;
        self.release_all_held().await
    }

    /// `release_all` for a caller holding the input lock.
    pub(crate) async fn release_all_held(&self) -> (Vec<String>, R<()>) {
        let mut names = Vec::new();
        let mut result = Ok(());
        loop {
            let last = self.held.lock().unwrap().last().cloned();
            let Some(h) = last else { break };
            let r = self.release_held(&h).await;
            names.push(h.name().to_string());
            if result.is_ok() {
                result = r;
            }
        }
        (names, result)
    }

    /// Run `action` with `mods` pressed: modifiers go down in order, the
    /// action runs, they come up in reverse order, whatever the action
    /// returned. Modifiers already held (by `hold`) are left as they are.
    pub(crate) async fn with_modifiers<T>(
        &self,
        mods: &[String],
        action: impl Future<Output = R<T>>,
    ) -> R<T> {
        let mut pressed: Vec<Held> = Vec::new();
        let mut ready = Ok(());
        for m in mods {
            let h = Held::Key(m.clone());
            if self.is_held(&h) {
                continue;
            }
            if let Err(e) = self.press_held(&h).await {
                ready = Err(e);
                break;
            }
            pressed.push(h);
        }
        let out = match ready {
            Ok(()) => action.await,
            Err(e) => Err(e),
        };
        let mut released = Ok(());
        for h in pressed.iter().rev() {
            let r = self.release_held(h).await;
            if released.is_ok() {
                released = r;
            }
        }
        let out = out?;
        released?;
        Ok(out)
    }

    /// Err when `button` is held: a click would release it.
    pub(crate) fn check_button_free(&self, button: &str) -> R<()> {
        if self.is_held(&Held::Button(button.to_string())) {
            return Err(format!(
                "the {button} button is held; release it with hold (down=false) first"
            ));
        }
        Ok(())
    }
}

/// One name per key, so "control" held and "ctrl" asked are the same key:
/// lower case, without '_' and '-' in a longer name ("Page_Up").
pub(crate) fn canon_key(name: &str) -> String {
    let n = name.trim().to_lowercase();
    let n = match n.chars().count() > 1 {
        true => n.replace(['_', '-'], ""),
        false => n,
    };
    match n.as_str() {
        "control" => "ctrl".into(),
        "super" | "win" => "meta".into(),
        "return" => "enter".into(),
        "escape" => "esc".into(),
        "pgup" | "prior" => "pageup".into(),
        "pgdn" | "pgdown" | "pagedn" | "next" => "pagedown".into(),
        "contextmenu" | "apps" => "menu".into(),
        _ => n,
    }
}

/// The keys of a chord ("ctrl+shift"), canonical, without repeats.
pub(crate) fn chord_keys(chord: &str) -> Vec<String> {
    let mut keys: Vec<String> = Vec::new();
    for k in chord.split('+').map(canon_key).filter(|k| !k.is_empty()) {
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    keys
}

/// The `modifiers` argument: a list (["ctrl", "shift"]) or a chord
/// ("ctrl+shift"); only ctrl, shift, alt and meta.
pub(crate) fn modifiers_arg(a: &Json) -> R<Vec<String>> {
    let names: Vec<String> = match a.get("modifiers") {
        None | Some(Json::Null) => return Ok(Vec::new()),
        Some(Json::String(s)) => chord_keys(s),
        Some(Json::Array(list)) => {
            let mut keys: Vec<String> = Vec::new();
            for v in list {
                let s = v
                    .as_str()
                    .ok_or("'modifiers' must be a list of strings, e.g. [\"ctrl\"]")?;
                for k in chord_keys(s) {
                    if !keys.contains(&k) {
                        keys.push(k);
                    }
                }
            }
            keys
        }
        Some(_) => return Err("'modifiers' must be a list of strings, e.g. [\"ctrl\"]".into()),
    };
    match names.iter().find(|k| !MODIFIERS.contains(&k.as_str())) {
        Some(k) => Err(format!("unknown modifier '{k}' (ctrl, shift, alt, meta)")),
        None => Ok(names),
    }
}

/// " with ctrl+shift" for modifiers ["ctrl", "shift"], "" for none: the
/// end of a pointer tool's reply.
pub(crate) fn with_modifiers_note(mods: &[String]) -> String {
    if mods.is_empty() {
        String::new()
    } else {
        format!(" with {}", mods.join("+"))
    }
}
