//! Clipboard formats: which are contents, which are kept and put back.

use super::text::unix_newlines;

// ------------------------------------------------------------ clipboard

pub const CF_TEXT: u32 = 1;

pub const CF_OEMTEXT: u32 = 7;

pub const CF_UNICODETEXT: u32 = 13;

pub const CF_HDROP: u32 = 15;

/// Registered formats that only mark the contents: the password hint of
/// password managers (KeePass, Bitwarden) and the opt-outs of the clipboard
/// history (Win+V) and the cloud clipboard.
pub const HINT_EXCLUDE: &str = "ExcludeClipboardContentFromMonitorProcessing";

pub const HINT_VIEWER_IGNORE: &str = "Clipboard Viewer Ignore";

pub const HINT_HISTORY: &str = "CanIncludeInClipboardHistory";

pub const HINT_CLOUD: &str = "CanUploadToCloudClipboard";

/// Formats that hold no content of their own: those hints, and what OLE
/// adds to everything it puts on the clipboard (alone after
/// `Set-Clipboard -Value $null`).
const NOT_CONTENT: [&str; 6] = [
    HINT_EXCLUDE,
    HINT_VIEWER_IGNORE,
    HINT_HISTORY,
    HINT_CLOUD,
    "DataObject",
    "Ole Private Data",
];

/// Names of the predefined clipboard formats (registered ones have their
/// own name).
const STANDARD_FORMATS: &[(u32, &str)] = &[
    (1, "CF_TEXT"),
    (2, "CF_BITMAP"),
    (3, "CF_METAFILEPICT"),
    (4, "CF_SYLK"),
    (5, "CF_DIF"),
    (6, "CF_TIFF"),
    (7, "CF_OEMTEXT"),
    (8, "CF_DIB"),
    (9, "CF_PALETTE"),
    (10, "CF_PENDATA"),
    (11, "CF_RIFF"),
    (12, "CF_WAVE"),
    (13, "CF_UNICODETEXT"),
    (14, "CF_ENHMETAFILE"),
    (15, "CF_HDROP"),
    (16, "CF_LOCALE"),
    (17, "CF_DIBV5"),
    (0x80, "CF_OWNERDISPLAY"),
    (0x81, "CF_DSPTEXT"),
    (0x82, "CF_DSPBITMAP"),
    (0x83, "CF_DSPMETAFILEPICT"),
    (0x8E, "CF_DSPENHMETAFILE"),
];

/// The name of a predefined format; None for a registered one.
pub fn standard_format(id: u32) -> Option<&'static str> {
    STANDARD_FORMATS
        .iter()
        .find(|(i, _)| *i == id)
        .map(|(_, n)| *n)
}

/// What the clipboard holds, from its formats (ids with their names).
#[derive(Debug, PartialEq)]
pub enum ClipKind {
    Empty,
    /// Text; `secret` when marked as a password.
    Text {
        secret: bool,
    },
    /// Copied files (Explorer's copy).
    Files,
    /// Something else (an image...): the formats offered, hints left out.
    Other(Vec<String>),
}

/// The names of the formats that hold content.
pub fn content_names(formats: &[(u32, String)]) -> Vec<String> {
    formats
        .iter()
        .filter(|(_, n)| !NOT_CONTENT.contains(&n.as_str()))
        .map(|(_, n)| n.clone())
        .collect()
}

pub fn classify(formats: &[(u32, String)]) -> ClipKind {
    let has = |id: u32| formats.iter().any(|(i, _)| *i == id);
    let named = |n: &str| formats.iter().any(|(_, x)| x == n);
    let real = content_names(formats);
    if real.is_empty() {
        ClipKind::Empty
    } else if has(CF_HDROP) {
        ClipKind::Files
    } else if has(CF_UNICODETEXT) || has(CF_TEXT) || has(CF_OEMTEXT) {
        ClipKind::Text {
            secret: named(HINT_EXCLUDE) || named(HINT_VIEWER_IGNORE),
        }
    } else {
        ClipKind::Other(real)
    }
}

/// What saving the clipboard before a paste does with one format.
#[derive(Debug, PartialEq, Eq)]
pub enum Keep {
    /// Its data is a memory block: copied, and put back after the paste.
    Copy,
    /// Windows makes it again from a format that is kept (CF_TEXT from
    /// CF_UNICODETEXT, CF_BITMAP from CF_DIB), or it is OLE's own
    /// bookkeeping, which points at the app's data object: left out.
    Derived,
    /// A handle that is not a memory block (a metafile, a palette, an
    /// owner-drawn or private format): cannot be put back.
    Lost,
}

/// How the format `id` named `name` is saved, with `present` the ids of
/// every format on the clipboard.
pub fn keep_format(id: u32, name: &str, present: &[u32]) -> Keep {
    const CF_BITMAP: u32 = 2;
    const CF_METAFILEPICT: u32 = 3;
    const CF_DIB: u32 = 8;
    const CF_PALETTE: u32 = 9;
    const CF_PENDATA: u32 = 10;
    const CF_ENHMETAFILE: u32 = 14;
    const CF_DIBV5: u32 = 17;
    let has = |f: u32| present.contains(&f);
    match id {
        CF_TEXT | CF_OEMTEXT if has(CF_UNICODETEXT) => Keep::Derived,
        CF_BITMAP | CF_PALETTE if has(CF_DIB) || has(CF_DIBV5) => Keep::Derived,
        CF_METAFILEPICT if has(CF_ENHMETAFILE) => Keep::Derived,
        CF_BITMAP | CF_METAFILEPICT | CF_PALETTE | CF_PENDATA | CF_ENHMETAFILE => Keep::Lost,
        // CF_OWNERDISPLAY and the display formats but CF_DSPTEXT, the
        // private and the GDI object ranges.
        0x80 | 0x82 | 0x83 | 0x8E | 0x200..=0x3FF => Keep::Lost,
        _ if name == "DataObject" || name == "Ole Private Data" => Keep::Derived,
        _ => Keep::Copy,
    }
}

/// `text` as CF_UNICODETEXT: CRLF line ends, NUL-terminated UTF-16.
pub fn clipboard_units(text: &str) -> Vec<u16> {
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let mut units: Vec<u16> = text.encode_utf16().collect();
    units.push(0);
    units
}

/// The UTF-16 units of CF_UNICODETEXT data, up to its NUL.
pub fn until_nul(units: &[u16]) -> &[u16] {
    let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
    &units[..end]
}

/// At most `limit` characters of clipboard text with "\n" line ends, and
/// whether any were cut.
pub fn clipboard_text(units: &[u16], limit: usize) -> (String, bool) {
    let text = unix_newlines(&String::from_utf16_lossy(until_nul(units)));
    match text.char_indices().nth(limit) {
        Some((i, _)) => (text[..i].to_string(), true),
        None => (text, false),
    }
}
