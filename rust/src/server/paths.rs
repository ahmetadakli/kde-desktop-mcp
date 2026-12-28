//! Paths in arguments: `~` and what counts as absolute.

use std::path::PathBuf;

use crate::backend::R;

/// What separates `~` from the rest of a path: also `\\` on Windows.
const HOME_SEPS: &[char] = if cfg!(windows) { &['/', '\\'] } else { &['/'] };

/// The home folder `~` stands for: HOME, else (Windows, where it is
/// usually unset) USERPROFILE.
pub(crate) fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| {
            cfg!(windows)
                .then(|| std::env::var_os("USERPROFILE"))
                .flatten()
        })
        .filter(|h| !h.is_empty())
        .map(PathBuf::from)
}

/// `raw` with a leading `~` expanded to `home`; Err unless the result is an
/// absolute path on one line.
pub(crate) fn expand_path(raw: &str, home: Option<&std::path::Path>) -> R<PathBuf> {
    expand_path_with(raw, home, HOME_SEPS)
}

/// `expand_path` with `seps` as the separators after `~`.
pub(crate) fn expand_path_with(
    raw: &str,
    home: Option<&std::path::Path>,
    seps: &[char],
) -> R<PathBuf> {
    let raw = raw.trim();
    if raw.is_empty() || raw.contains(['\n', '\r']) {
        return Err("path must be one non-empty line".into());
    }
    let path = match raw.strip_prefix('~') {
        Some(rest) if rest.is_empty() || rest.starts_with(seps) => home
            .ok_or("cannot expand ~: the home folder is not set")?
            .join(rest.trim_start_matches(seps)),
        Some(_) => return Err("only ~ and ~/… are expanded, not ~user".into()),
        None => PathBuf::from(raw),
    };
    if !path.is_absolute() {
        return Err(format!(
            "'{raw}' is not absolute; give a full path or one starting with ~/"
        ));
    }
    Ok(path)
}
