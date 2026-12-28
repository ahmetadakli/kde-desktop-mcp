//! Store apps: package manifests and picking one by name.

use super::programs::exe_stem;

/// The value of attribute `name` in an XML start tag, quoted either way.
fn xml_attr(tag: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = tag[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before = tag[..at].chars().next_back();
        if !before.is_some_and(char::is_whitespace) {
            continue;
        }
        let rest = tag[at + name.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let q = rest.chars().next()?;
        if q != '"' && q != '\'' {
            continue;
        }
        let end = rest[1..].find(q)?;
        return Some(rest[1..1 + end].to_string());
    }
    None
}

/// The start tags named `name` in `xml` (`<Application ...>`), not the
/// ones whose name only begins with it (`<Applications>`).
fn xml_tags<'a>(xml: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = xml[from..].find(&open) {
        let at = from + i;
        let rest = &xml[at + open.len()..];
        from = at + open.len();
        if !rest.starts_with(|c: char| c.is_whitespace() || c == '>' || c == '/') {
            continue;
        }
        let end = rest.find('>').unwrap_or(rest.len());
        out.push(&rest[..end]);
    }
    out
}

/// A package's identity name and its applications (Id, Executable) from
/// its AppxManifest.xml.
pub fn manifest_apps(xml: &str) -> (String, Vec<(String, String)>) {
    let name = xml_tags(xml, "Identity")
        .first()
        .and_then(|t| xml_attr(t, "Name"))
        .unwrap_or_default();
    let apps = xml_tags(xml, "Application")
        .into_iter()
        .filter_map(|t| {
            Some((
                xml_attr(t, "Id")?,
                xml_attr(t, "Executable").unwrap_or_default(),
            ))
        })
        .collect();
    (name, apps)
}

/// The executables (lower-case stems) of a package's apps that run inside
/// an ApplicationFrameHost frame: UWP apps listed in the Start menu, not
/// full-trust (Win32) ones that open windows of their own, nor the hidden
/// system ones (AppListEntry="none": shell parts, brokers, pickers).
pub fn manifest_hosted(xml: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(i) = rest.find("<Application") {
        let after = &rest[i + "<Application".len()..];
        rest = after;
        if !after.starts_with(char::is_whitespace) {
            continue;
        }
        let end = [after.find("</Application>"), after.find("<Application")]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(after.len());
        let body = &after[..end];
        let tag = &body[..body.find('>').unwrap_or(body.len())];
        let win32 = xml_attr(tag, "EntryPoint").as_deref() == Some("Windows.FullTrustApplication")
            || ["packagedClassicApp", "win32App"]
                .iter()
                .any(|v| tag.contains(&format!("RuntimeBehavior=\"{v}\"")));
        let hidden = xml_tags(body, "uap:VisualElements")
            .iter()
            .chain(&xml_tags(body, "VisualElements"))
            .any(|t| xml_attr(t, "AppListEntry").as_deref() == Some("none"));
        let exe = xml_attr(tag, "Executable").map(|e| exe_stem(&e));
        if let Some(exe) = exe.filter(|e| !win32 && !hidden && !e.is_empty() && !e.contains('$'))
            && !out.contains(&exe)
        {
            out.push(exe);
        }
    }
    out
}

/// The family name of a package full name
/// (Name_Version_Arch_ResourceId_PublisherId): Name_PublisherId.
pub fn package_family(full: &str) -> Option<String> {
    let parts: Vec<&str> = full.split('_').collect();
    match parts.as_slice() {
        [name, .., publisher] if parts.len() >= 3 && !name.is_empty() && !publisher.is_empty() => {
            Some(format!("{name}_{publisher}"))
        }
        _ => None,
    }
}

/// How well a Store app matches `app`, lower is better: its executable
/// ("CalculatorApp.exe" for "calculatorapp"), then the last part of the
/// package name ("Microsoft.Paint" for "paint"), then a package name
/// holding it ("Microsoft.WindowsCalculator" for "calculator").
pub fn store_rank(app: &str, package: &str, executable: &str) -> Option<u8> {
    let app = app.to_lowercase();
    let package = package.to_lowercase();
    if !executable.is_empty() && exe_stem(executable) == app {
        Some(0)
    } else if package.rsplit('.').next() == Some(app.as_str()) {
        Some(1)
    } else if app.chars().count() >= 4 && package.contains(&app) {
        Some(2)
    } else {
        None
    }
}

/// A Store app `store_rank` matched: its rank, package name, executable
/// and AppUserModelID.
pub struct StoreMatch {
    pub rank: u8,
    pub package: String,
    pub executable: String,
    pub aumid: String,
}

/// The AppUserModelID to start for `app` among the matches: the best
/// ranked one. A match by its executable is exact; one by package name is
/// taken only when no other app matches as well, so a short name ("xbox",
/// "store") does not start whichever of several packages comes first.
pub fn pick_store(app: &str, matches: &[StoreMatch]) -> Result<Option<String>, String> {
    let Some(best) = matches.iter().map(|m| m.rank).min() else {
        return Ok(None);
    };
    let top: Vec<&StoreMatch> = matches.iter().filter(|m| m.rank == best).collect();
    if best == 0 || top.len() == 1 {
        return Ok(Some(top[0].aumid.clone()));
    }
    let names: Vec<String> = top
        .iter()
        .map(|m| match exe_stem(&m.executable) {
            e if e.is_empty() => m.package.clone(),
            e => format!("{e} ({})", m.package),
        })
        .collect();
    Err(format!(
        "'{app}' matches several Store apps: {}; launch one by its executable name",
        names.join(", ")
    ))
}
