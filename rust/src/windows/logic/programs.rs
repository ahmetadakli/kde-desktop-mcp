//! Program names, where they are installed, command lines and exit codes.

/// `Path(image).stem.lower()`: file name without its last extension.
pub fn exe_stem(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or("");
    let stem = match file.rfind('.') {
        Some(i) if i > 0 => &file[..i],
        _ => file,
    };
    stem.to_lowercase()
}

/// The file `launch` looks for: `app` with ".exe" added unless it has it.
pub fn exe_file(app: &str) -> String {
    if app.to_lowercase().ends_with(".exe") {
        app.to_string()
    } else {
        format!("{app}.exe")
    }
}

/// `%NAME%` references replaced by `env(NAME)`; unknown ones are kept.
pub fn expand_env(s: &str, env: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 => match env(&after[..j]) {
                Some(v) => {
                    out.push_str(&v);
                    rest = &after[j + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The program an App Paths entry names: its default value without the
/// quotes some installers add, environment references expanded.
pub fn app_path_value(raw: &str, env: impl Fn(&str) -> Option<String>) -> Option<String> {
    let v = raw.trim().trim_matches('"').trim();
    (!v.is_empty()).then(|| expand_env(v, env))
}

/// Where `launch` looks for a program after App Paths: PATH (including the
/// Store's execution aliases in WindowsApps), then System32 and the Windows
/// folder, each folder once.
pub fn program_dirs(
    path: &[std::path::PathBuf],
    system_root: Option<&str>,
) -> Vec<std::path::PathBuf> {
    let mut dirs: Vec<std::path::PathBuf> = path.to_vec();
    if let Some(root) = system_root.filter(|r| !r.is_empty()) {
        let root = root.trim_end_matches(['\\', '/']);
        dirs.push(format!("{root}\\System32").into());
        dirs.push(root.into());
    }
    let mut seen = std::collections::HashSet::new();
    dirs.retain(|d| {
        let key = d
            .to_string_lossy()
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase();
        !key.is_empty() && seen.insert(key)
    });
    dirs
}

/// The program to start for `file` ("notepad.exe"): the App Paths entry
/// when it exists, else the first folder of `dirs` holding it. `exists`
/// must accept the Store's 0-byte execution aliases.
pub fn find_program(
    file: &str,
    app_path: Option<String>,
    dirs: &[std::path::PathBuf],
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<std::path::PathBuf> {
    if let Some(p) = app_path.map(std::path::PathBuf::from)
        && p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        && exists(&p)
    {
        return Some(p);
    }
    dirs.iter().map(|d| d.join(file)).find(|p| exists(p))
}

/// Arguments as one command line, quoted the way programs split it
/// (CommandLineToArgvW): words with spaces or quotes are quoted, quotes
/// and the backslashes before them escaped.
pub fn command_args(args: &[String]) -> String {
    let quote = |a: &String| {
        if !a.is_empty() && !a.contains([' ', '\t', '"']) {
            return a.clone();
        }
        let mut out = String::from('"');
        let mut slashes = 0;
        for c in a.chars() {
            match c {
                '\\' => slashes += 1,
                '"' => {
                    out.push_str(&"\\".repeat(slashes * 2 + 1));
                    slashes = 0;
                }
                _ => {
                    out.push_str(&"\\".repeat(slashes));
                    slashes = 0;
                }
            }
            if c != '\\' {
                out.push(c);
            }
        }
        out.push_str(&"\\".repeat(slashes * 2));
        out.push('"');
        out
    };
    args.iter().map(quote).collect::<Vec<_>>().join(" ")
}

/// Whether a started program's exit is a hand-off rather than a failure.
/// Starters such as System32's notepad.exe, the Store's execution aliases,
/// `explorer <folder>` (exit code 1) and `msedge <url>` pass the request to
/// another process and end; any other code is a failure.
pub fn handoff_exit(code: Option<i32>) -> bool {
    matches!(code, Some(0 | 1))
}

/// An exit code as Windows tools show it: decimal, or hex for an NTSTATUS
/// (a crash such as 0xC0000005).
pub fn exit_code(code: u32) -> String {
    if code >= 0x8000_0000 {
        format!("{code:#010X}").replace("0X", "0x")
    } else {
        code.to_string()
    }
}
