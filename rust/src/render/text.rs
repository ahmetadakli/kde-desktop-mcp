//! Text helpers: folding for comparisons, quoting, cutting.

use serde_json::Value as Json;

pub(super) fn first_chars(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// Python-compatible `json.dumps(s, ensure_ascii=False)`.
pub fn json_str(s: &str) -> String {
    Json::String(s.to_string()).to_string()
}

/// Web pages put U+FFFC (OBJECT REPLACEMENT CHARACTER) in a container's
/// text for each child element; it says nothing the tree does not.
pub(super) const EMBEDDED_OBJECT: char = '\u{FFFC}';

/// Name compared for `echoes_only_child`: trimmed, whitespace runs as one
/// space, lower case.
pub(super) fn norm_name(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Text as searches compare it: lower case (Turkish İ and ı as i),
/// whitespace runs (no-break spaces, newlines, the U+FFFC a web container
/// has for each child) as one space, trimmed, invisible characters (soft
/// hyphens, zero-width spaces) dropped, curly quotes as straight ones.
pub fn fold(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() || c == EMBEDDED_OBJECT {
            space = true;
            continue;
        }
        if matches!(
            c,
            '\u{AD}' | '\u{200B}'..='\u{200D}' | '\u{2060}' | '\u{FEFF}' | '\u{307}'
        ) {
            continue;
        }
        if space && !out.is_empty() {
            out.push(' ');
        }
        space = false;
        let c = match c {
            '\u{2018}' | '\u{2019}' | '\u{02BC}' => '\'',
            '\u{201C}' | '\u{201D}' => '"',
            c => c,
        };
        for l in c.to_lowercase() {
            match l {
                '\u{307}' => {}
                'ı' => out.push('i'),
                l => out.push(l),
            }
        }
    }
    out
}

/// `fold`ed text without accents: "çözüm" reads "cozum".
pub(super) fn unaccent(folded: &str) -> String {
    const MAP: [(&str, char); 20] = [
        ("àáâãäåāăą", 'a'),
        ("çćĉċč", 'c'),
        ("ďđ", 'd'),
        ("èéêëēĕėęě", 'e'),
        ("ĝğġģ", 'g'),
        ("ĥħ", 'h'),
        ("ìíîïĩīĭį", 'i'),
        ("ĵ", 'j'),
        ("ķ", 'k'),
        ("ĺļľŀł", 'l'),
        ("ñńņň", 'n'),
        ("òóôõöøōŏő", 'o'),
        ("ŕŗř", 'r'),
        ("śŝşšș", 's'),
        ("ţťŧț", 't'),
        ("ùúûüũūŭůűų", 'u'),
        ("ŵ", 'w'),
        ("ýÿŷ", 'y'),
        ("źżž", 'z'),
        ("ß", 's'),
    ];
    folded
        .chars()
        .map(|c| {
            if c.is_ascii() {
                return c;
            }
            MAP.iter()
                .find(|(from, _)| from.contains(c))
                .map_or(c, |(_, to)| *to)
        })
        .collect()
}

/// Python `repr()` of a str, for window titles in `apps`.
pub fn py_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::from(quote);
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (0x7f..0xa0).contains(&(c as u32)) => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}
