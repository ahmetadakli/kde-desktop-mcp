//! Text cuts and line ends.

/// Text preview: the first `limit` characters, Windows line ends as "\n"
/// (tree/find print it JSON-escaped, so the lines stay visible).
pub fn preview(text: &str, limit: usize) -> String {
    unix_newlines(
        &text
            .chars()
            .take(limit.saturating_add(1))
            .collect::<String>(),
    )
    .chars()
    .take(limit)
    .collect()
}

/// TextPattern text with Windows line ends turned into "\n".
pub fn unix_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}
