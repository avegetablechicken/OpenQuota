//! Versions advertised to providers. Cache both discoveries and fallbacks per process.
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    time::Duration,
};

fn version(text: &str) -> Option<&str> {
    let text = text.trim();
    let value = text.strip_prefix('v').unwrap_or(text);
    let core = value.split(['-', '+']).next()?;
    (value.len() <= 80
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-+".contains(&b))
        && core.split('.').count() == 3
        && core
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())))
    .then_some(value)
}

fn cli_version(text: &str) -> Option<&str> {
    let mut words = text.trim().lines().next()?.split_whitespace();
    let first = words.next()?;
    version(match first {
        "claude" | "claude-code" | "agy" | "devin" => words.next()?,
        _ => first,
    })
}

// agy --version omits the changelist. Read its build stamp from that same
// executable in bounded chunks, retaining enough overlap for a split stamp.
fn changelist(file: impl Read) -> Option<String> {
    let mut reader = file.take(384 * 1024 * 1024);
    let mut buf = vec![0; 512 * 1024];
    let mut keep = 0;
    let marker = memchr::memmem::Finder::new(b"googlefile:/google_src/files/");
    loop {
        let n = reader.read(&mut buf[keep..]).ok()?;
        if n == 0 {
            return None;
        }
        let end = keep + n;
        for at in marker.find_iter(&buf[..end]) {
            let tail = &buf[at + marker.needle().len()..end];
            let len = tail.iter().take_while(|b| b.is_ascii_digit()).count();
            if (6..=16).contains(&len) && tail[len..].starts_with(b"/depot/google3") {
                return Some(String::from_utf8_lossy(&tail[..len]).into_owned());
            }
        }
        keep = end.min(64);
        buf.copy_within(end - keep..end, 0);
    }
}

fn package_version(path: &Path) -> Option<String> {
    let data: serde_json::Value =
        serde_json::from_reader(fs::File::open(path).ok()?.take(4 * 1024 * 1024)).ok()?;
    version(data["version"].as_str()?).map(str::to_owned)
}

fn app_resources(name: &str, linux: &str) -> Vec<PathBuf> {
    if cfg!(target_os = "macos") {
        return dirs::home_dir()
            .map(|p| p.join("Applications"))
            .into_iter()
            .chain([PathBuf::from("/Applications")])
            .map(|p| p.join(format!("{name}.app/Contents/Resources")))
            .collect();
    }
    if cfg!(windows) {
        return dirs::data_local_dir()
            .map(|p| p.join("Programs"))
            .into_iter()
            .chain(std::env::var_os("ProgramFiles").map(PathBuf::from))
            .map(|p| p.join(name).join("resources"))
            .collect();
    }
    ["/usr/share", "/opt", "/usr/lib"]
        .into_iter()
        .map(|p| Path::new(p).join(linux).join("resources"))
        .collect()
}

fn app_version(resources: &Path) -> Option<String> {
    if let Some(v) = package_version(&resources.join("app/package.json")) {
        return Some(v);
    }
    // macOS Electron bundles can pack package.json inside app.asar.
    if cfg!(target_os = "macos") {
        let plist = fs::read_to_string(resources.parent()?.join("Info.plist")).ok()?;
        let raw = plist
            .split_once("<key>CFBundleShortVersionString</key>")?
            .1
            .trim_start()
            .strip_prefix("<string>")?
            .split_once("</string>")?
            .0;
        return version(raw).map(str::to_owned);
    }
    None
}

pub(crate) fn antigravity() -> &'static str {
    static VERSION: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        app_resources("Antigravity", "antigravity")
            .iter()
            .find_map(|p| app_version(p))
            .unwrap_or_else(|| "3.0.0".into())
    });
    &VERSION
}

const AGY_FALLBACK: (&str, &str) = ("1.5.30", "1042669935");
fn agy_pair(release: Option<String>, cl: Option<String>) -> (String, String) {
    // Never combine a different release's version with a pinned build number.
    release
        .zip(cl)
        .unwrap_or_else(|| (AGY_FALLBACK.0.into(), AGY_FALLBACK.1.into()))
}

fn probe(name: &str) -> Option<(PathBuf, String)> {
    use crate::child_process::{background_command, find_executable, output_with_timeout};
    let path =
        find_executable(&format!("{name}{}", std::env::consts::EXE_SUFFIX), &[]).or_else(|| {
            if cfg!(windows) {
                find_executable(&format!("{name}.cmd"), &[])
            } else {
                None
            }
        })?;
    if !path.is_absolute() {
        return None;
    }
    let mut command = background_command(&path);
    if let Some(dir) = path.parent() {
        let existing = std::env::var_os("PATH").unwrap_or_default();
        let paths = std::iter::once(dir.to_owned()).chain(std::env::split_paths(&existing));
        if let Ok(search) = std::env::join_paths(paths) {
            command.env("PATH", search);
        }
    }
    let output = output_with_timeout(command.arg("--version"), Duration::from_secs(2)).ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    Some((path, cli_version(&text)?.to_owned()))
}

pub(crate) fn agy() -> &'static (String, String) {
    static AGY: std::sync::LazyLock<(String, String)> = std::sync::LazyLock::new(|| {
        let Some((path, release)) = probe("agy") else {
            return agy_pair(None, None);
        };
        agy_pair(
            Some(release),
            fs::File::open(path).ok().and_then(changelist),
        )
    });
    &AGY
}

pub(crate) fn claude_agent() -> &'static str {
    static AGENT: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let version = probe("claude")
            .map(|(_, v)| v)
            .unwrap_or_else(|| "2.1.340".to_owned());
        format!("claude-cli/{version} (external, cli)")
    });
    &AGENT
}

pub(crate) fn devin() -> &'static (String, String) {
    static VERSIONS: std::sync::LazyLock<(String, String)> = std::sync::LazyLock::new(|| {
        for root in app_resources("Devin", "devin") {
            if let Some(ide) = app_version(&root) {
                let extension = package_version(&root.join("app/extensions/devin/package.json"))
                    .unwrap_or_else(|| ide.clone());
                return (ide, extension);
            }
        }
        let version = probe("devin")
            .map(|(_, v)| v)
            .unwrap_or_else(|| "1.108.2".to_owned());
        (version.clone(), version)
    });
    &VERSIONS
}

// Prefer an installed update over the copy bundled with VS Code.
fn copilot_update(home: &Path) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_reader(
        fs::File::open(home.join(".vscode/extensions/extensions.json"))
            .ok()?
            .take(4 * 1024 * 1024),
    )
    .ok()?;
    manifest.as_array()?.iter().find_map(|entry| {
        if !entry["identifier"]["id"]
            .as_str()?
            .eq_ignore_ascii_case("github.copilot-chat")
        {
            return None;
        }
        version(entry["version"].as_str()?).map(str::to_owned)
    })
}

pub(crate) fn copilot() -> &'static (String, String) {
    static VERSIONS: std::sync::LazyLock<(String, String)> = std::sync::LazyLock::new(|| {
        let name = if cfg!(windows) {
            "Microsoft VS Code"
        } else {
            "Visual Studio Code"
        };
        let roots = app_resources(name, "code");
        let ide = roots
            .iter()
            .find_map(|p| app_version(p))
            .or_else(|| probe("code").map(|(_, v)| v))
            .unwrap_or_else(|| "1.150.0".into());
        let extension = dirs::home_dir()
            .as_deref()
            .and_then(copilot_update)
            .or_else(|| {
                roots.iter().find_map(|root| {
                    ["copilot", "github.copilot-chat"].iter().find_map(|name| {
                        package_version(
                            &root.join("app/extensions").join(name).join("package.json"),
                        )
                    })
                })
            })
            .unwrap_or_else(|| "0.78.0".into());
        (ide, extension)
    });
    &VERSIONS
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_versions_without_accepting_diagnostics_or_headers() {
        assert_eq!(cli_version("2.1.341 (Claude Code)\r\n"), Some("2.1.341"));
        assert_eq!(cli_version("devin 1.0.113 (abcdef)"), Some("1.0.113"));
        assert_eq!(cli_version("v1.5.31"), Some("1.5.31"));
        for invalid in ["", "error 1.2.3", "0.0.bad", "1.2.3/evil", "1.2"] {
            assert_eq!(cli_version(invalid), None);
        }
    }
    #[test]
    fn agy_uses_matching_release_and_build_or_the_complete_fallback() {
        let mut data = vec![0; 512 * 1024 - 8];
        data.extend_from_slice(b"googlefile:/google_src/files/1234567890/depot/google3");
        assert_eq!(
            agy_pair(Some("1.9.9".into()), changelist(data.as_slice())),
            ("1.9.9".into(), "1234567890".into())
        );
        assert_eq!(
            agy_pair(Some("1.9.9".into()), changelist(&b"bad"[..])),
            ("1.5.30".into(), "1042669935".into())
        );
    }
    #[test]
    fn reads_app_versions_from_the_installed_package() {
        let temp = tempfile::tempdir().unwrap();
        let app = temp.path().join("app");
        fs::create_dir(&app).unwrap();
        let package = app.join("package.json");
        fs::write(&package, r#"{"version":"5.8.13"}"#).unwrap();
        assert_eq!(app_version(temp.path()).as_deref(), Some("5.8.13"));
        fs::write(&package, r#"{"version":"bad"}"#).unwrap();
        assert_eq!(package_version(&package), None);
    }

    #[test]
    fn reads_the_installed_chat_update_by_extension_id() {
        let temp = tempfile::tempdir().unwrap();
        let extensions = temp.path().join(".vscode/extensions");
        fs::create_dir_all(&extensions).unwrap();
        fs::write(
            extensions.join("extensions.json"),
            r#"[
            {"identifier":{"id":"github.copilot"},"version":"1.2.3"},
            {"identifier":{"id":"GitHub.copilot-chat"},"version":"0.89.1"}
        ]"#,
        )
        .unwrap();
        assert_eq!(copilot_update(temp.path()).as_deref(), Some("0.89.1"));
    }
}
