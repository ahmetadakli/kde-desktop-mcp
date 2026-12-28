//! Key names, virtual keys and SendInput events.

use crate::backend::R;

pub const KEYEVENTF_EXTENDEDKEY: u32 = 0x1;

pub const KEYEVENTF_KEYUP: u32 = 0x2;

pub const KEYEVENTF_UNICODE: u32 = 0x4;

pub const VK_TAB: u16 = 0x09;

pub const VK_RETURN: u16 = 0x0D;

pub const VK_MENU: u16 = 0x12;

/// One KEYBDINPUT: virtual key, scan code (UTF-16 unit for KEYEVENTF_UNICODE)
/// and flags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyEv {
    pub vk: u16,
    pub scan: u16,
    pub flags: u32,
}

const VK: &[(&str, u16)] = &[
    ("ctrl", 0x11),
    ("control", 0x11),
    ("shift", 0x10),
    ("alt", 0x12),
    ("altgr", 0xA5),
    ("win", 0x5B),
    ("super", 0x5B),
    ("meta", 0x5B),
    ("enter", 0x0D),
    ("return", 0x0D),
    ("esc", 0x1B),
    ("escape", 0x1B),
    ("tab", 0x09),
    ("space", 0x20),
    ("backspace", 0x08),
    ("delete", 0x2E),
    ("del", 0x2E),
    ("insert", 0x2D),
    ("home", 0x24),
    ("end", 0x23),
    ("pageup", 0x21),
    ("pgup", 0x21),
    ("prior", 0x21),
    ("pagedown", 0x22),
    ("pgdn", 0x22),
    ("pgdown", 0x22),
    ("pagedn", 0x22),
    ("next", 0x22),
    ("left", 0x25),
    ("up", 0x26),
    ("right", 0x27),
    ("down", 0x28),
    ("capslock", 0x14),
    ("printscreen", 0x2C),
    ("sysrq", 0x2C),
    ("menu", 0x5D),
    ("contextmenu", 0x5D),
    ("apps", 0x5D),
    ("compose", 0x5D),
];

/// Keys that need KEYEVENTF_EXTENDEDKEY (navigation block, Win, Menu,
/// AltGr, PrintScreen).
const EXTENDED: &[u16] = &[
    0x2E, 0x2D, 0x24, 0x23, 0x21, 0x22, 0x25, 0x26, 0x27, 0x28, 0x5B, 0x5D, 0xA5, 0x2C,
];

/// Python `_vk`: alias table, single ASCII letter or digit, or F1-F24.
/// Case, '_' and '-' aside ("Page_Up", "page-up" and "pageup" alike).
pub fn vk(name: &str) -> R<u16> {
    let n = name.trim().to_lowercase();
    let n = match n.chars().count() > 1 {
        true => n.replace(['_', '-'], ""),
        false => n,
    };
    if let Some((_, code)) = VK.iter().find(|(k, _)| *k == n) {
        return Ok(*code);
    }
    let mut chars = n.chars();
    if let (Some(c), None) = (chars.next(), chars.next())
        && c.is_ascii_alphanumeric()
    {
        return Ok(c.to_ascii_uppercase() as u16);
    }
    if let Some(num) = n.strip_prefix('f')
        && !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
        && let Ok(i) = num.parse::<u16>()
        && (1..=24).contains(&i)
    {
        return Ok(0x70 + i - 1);
    }
    Err(format!("unknown key '{name}'"))
}

pub fn parse_combo(combo: &str) -> R<Vec<u16>> {
    combo
        .replace(' ', "")
        .split('+')
        .filter(|k| !k.is_empty())
        .map(vk)
        .collect()
}

fn key_flags(vk: u16, up: bool) -> u32 {
    (if EXTENDED.contains(&vk) {
        KEYEVENTF_EXTENDEDKEY
    } else {
        0
    }) | (if up { KEYEVENTF_KEYUP } else { 0 })
}

/// One key's down (or, with `up`, up) event.
pub fn key_event(vk: u16, up: bool) -> KeyEv {
    KeyEv {
        vk,
        scan: 0,
        flags: key_flags(vk, up),
    }
}

/// Key-down events in order, then key-up events in reverse order.
pub fn combo_events(vks: &[u16]) -> (Vec<KeyEv>, Vec<KeyEv>) {
    let downs = vks
        .iter()
        .map(|&vk| KeyEv {
            vk,
            scan: 0,
            flags: key_flags(vk, false),
        })
        .collect();
    let ups = vks
        .iter()
        .rev()
        .map(|&vk| KeyEv {
            vk,
            scan: 0,
            flags: key_flags(vk, true),
        })
        .collect();
    (downs, ups)
}

/// The keystroke fallback of `type_text`: one SendInput batch per
/// character, each UTF-16 unit a KEYEVENTF_UNICODE down/up pair (independent
/// of the keyboard layout; a surrogate pair stays in one batch), newline and
/// tab as real keys. Sent one at a time with a pause in between: Win11
/// Notepad drops and repeats characters of a burst.
pub fn unicode_per_char(text: &str) -> Vec<Vec<KeyEv>> {
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out = Vec::new();
    for ch in text.chars() {
        let mut batch = Vec::new();
        if ch == '\n' || ch == '\t' {
            let vk = if ch == '\n' { VK_RETURN } else { VK_TAB };
            batch.push(KeyEv {
                vk,
                scan: 0,
                flags: 0,
            });
            batch.push(KeyEv {
                vk,
                scan: 0,
                flags: KEYEVENTF_KEYUP,
            });
        } else {
            let mut units = [0u16; 2];
            let units = ch.encode_utf16(&mut units);
            for &unit in units.iter() {
                batch.push(KeyEv {
                    vk: 0,
                    scan: unit,
                    flags: KEYEVENTF_UNICODE,
                });
            }
            for &unit in units.iter() {
                batch.push(KeyEv {
                    vk: 0,
                    scan: unit,
                    flags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                });
            }
        }
        out.push(batch);
    }
    out
}
