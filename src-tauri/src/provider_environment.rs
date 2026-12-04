use std::{collections::HashMap, sync::OnceLock};

#[cfg(unix)]
use std::{sync::Arc, time::Duration};

#[cfg(unix)]
use crate::{child_process, storage::Storage};

/// Only these fields may leave a provider's proxy configuration resolver.
pub(crate) fn is_proxy_variable(name: &str) -> bool {
    matches!(
        name,
        "HTTP_PROXY"
            | "http_proxy"
            | "HTTPS_PROXY"
            | "https_proxy"
            | "ALL_PROXY"
            | "all_proxy"
            | "NO_PROXY"
            | "no_proxy"
    )
}

const SNAPSHOT_KEYS: &[&str] = &[
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "GEMINI_CLI_HOME",
    "GROK_HOME",
    "KIMI_CODE_HOME",
    "KIMI_SHARE_DIR",
    "ZCODE_HOME",
    "XDG_CONFIG_HOME",
    "USER_TYPE",
    "USE_LOCAL_OAUTH",
    "USE_STAGING_OAUTH",
    "CLAUDE_LOCAL_OAUTH_API_BASE",
    "CLAUDE_CODE_CUSTOM_OAUTH_URL",
    "ANTHROPIC_BASE_URL",
    "GOOGLE_GEMINI_BASE_URL",
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
    "CLAUDE_CODE_USE_GATEWAY",
    "CLAUDE_CODE_USE_ANTHROPIC_AWS",
    "CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD",
    "CLAUDE_CODE_USE_MANTLE",
    "ANTHROPIC_PROFILE",
    "ANTHROPIC_FEDERATION_RULE_ID",
    "ANTHROPIC_ORGANIZATION_ID",
];

/// Credentials whose presence alone decides how a CLI is routed. The snapshot records only that
/// they were set, under [`presence_key`], and never their values.
const PRESENCE_KEYS: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
];

/// Not a valid variable name, so [`value`] can never hand a presence mark out as a value.
fn presence_key(name: &str) -> String {
    format!("?{name}")
}

static ENVIRONMENT: OnceLock<ProviderEnvironment> = OnceLock::new();

struct ProviderEnvironment {
    launch_snapshot: Option<HashMap<String, String>>,
}

pub fn initialize(launch_snapshot: Option<HashMap<String, String>>) {
    let launch_snapshot = if cfg!(unix) { launch_snapshot } else { None };
    let _ = ENVIRONMENT.set(ProviderEnvironment { launch_snapshot });
}

/// Returns provider configuration without ever persisting credentials.
///
/// The process environment always wins. On Unix, supported values captured from the login shell on
/// the previous launch remain fixed for this session so provider configuration cannot drift while
/// the app is running.
pub fn value(name: &str) -> Option<String> {
    process_value(name).or_else(|| {
        if !SNAPSHOT_KEYS.contains(&name) {
            return None;
        }
        ENVIRONMENT
            .get()
            .and_then(|environment| environment.launch_snapshot.as_ref())
            .and_then(|snapshot| snapshot.get(name).cloned())
    })
}

/// Whether a variable is set, in the process or, for [`PRESENCE_KEYS`], in the login shell that
/// the previous launch captured.
pub fn is_set(name: &str) -> bool {
    value(name).is_some()
        || (PRESENCE_KEYS.contains(&name)
            && ENVIRONMENT
                .get()
                .and_then(|environment| environment.launch_snapshot.as_ref())
                .is_some_and(|snapshot| snapshot.contains_key(&presence_key(name))))
}

#[cfg(unix)]
pub fn refresh_for_next_launch(storage: Arc<Storage>) {
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(snapshot) = capture_login_shell_snapshot() {
            let _ = storage.save_provider_environment(&snapshot);
        }
    });
}

#[cfg(not(unix))]
pub fn refresh_for_next_launch(_storage: std::sync::Arc<crate::storage::Storage>) {}

fn process_value(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

#[cfg(unix)]
fn capture_login_shell_snapshot() -> Option<HashMap<String, String>> {
    const BEGIN: &str = "__OPENQUOTA_ENV_BEGIN__";
    const END: &str = "__OPENQUOTA_ENV_END__";

    let shell = process_value("SHELL").unwrap_or_else(|| {
        if cfg!(target_os = "macos") {
            "/bin/zsh".to_owned()
        } else {
            "/bin/sh".to_owned()
        }
    });
    let script = format!("printf '%s\\0' '{BEGIN}'; /usr/bin/env -0; printf '%s\\0' '{END}'");
    let output = child_process::output_with_timeout(
        child_process::background_command(&shell).args(["-i", "-l", "-c", &script]),
        Duration::from_secs(5),
    )
    .ok()?;
    if !output.status.success() {
        return None;
    }

    parse_environment(&output.stdout, BEGIN, END).map(|environment| snapshot_of(&environment))
}

/// The supported values of a login shell's environment, and only the presence of credentials.
#[cfg(any(unix, test))]
fn snapshot_of(environment: &HashMap<String, String>) -> HashMap<String, String> {
    let values = SNAPSHOT_KEYS.iter().filter_map(|key| {
        environment
            .get(*key)
            .map(|value| ((*key).to_owned(), value.clone()))
    });
    let presence = PRESENCE_KEYS
        .iter()
        .filter(|key| {
            environment
                .get(**key)
                .is_some_and(|value| !value.trim().is_empty())
        })
        .map(|key| (presence_key(key), "1".to_owned()));
    values.chain(presence).collect()
}

#[cfg(any(unix, test))]
fn parse_environment(
    bytes: &[u8],
    begin_marker: &str,
    end_marker: &str,
) -> Option<HashMap<String, String>> {
    let begin = format!("{begin_marker}\0");
    let end = format!("{end_marker}\0");
    let start = bytes
        .windows(begin.len())
        .position(|window| window == begin.as_bytes())?
        + begin.len();
    let relative_end = bytes[start..]
        .windows(end.len())
        .position(|window| window == end.as_bytes())?;
    let fields = &bytes[start..start + relative_end];
    let mut environment = HashMap::new();

    for field in fields.split(|byte| *byte == 0) {
        let text = String::from_utf8_lossy(field);
        if let Some((name, value)) = text.split_once('=') {
            if !name.is_empty() {
                environment.insert(name.to_owned(), value.to_owned());
            }
        }
    }

    Some(environment)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::parse_environment;

    #[test]
    fn parses_only_environment_between_shell_markers() {
        let bytes = b"startup text\nbegin\0A=one\0EMPTY=\0B=two=three\0end\0trailing\0";
        let environment = parse_environment(bytes, "begin", "end").unwrap();

        assert_eq!(environment.get("A").map(String::as_str), Some("one"));
        assert_eq!(environment.get("EMPTY").map(String::as_str), Some(""));
        assert_eq!(environment.get("B").map(String::as_str), Some("two=three"));
        assert_eq!(environment.len(), 3);
        assert!(parse_environment(b"A=one\0", "begin", "end").is_none());
    }

    #[test]
    fn configuration_snapshot_serializes_supported_values_without_secret_keys() {
        let mut source = HashMap::new();
        source.insert("CLAUDE_CONFIG_DIR".to_owned(), "/tmp/claude".to_owned());
        source.insert("CLAUDE_CODE_OAUTH_TOKEN".to_owned(), "secret".to_owned());
        source.insert("ANTHROPIC_API_KEY".to_owned(), " ".to_owned());

        let filtered = super::snapshot_of(&source);

        assert_eq!(
            filtered.get("CLAUDE_CONFIG_DIR").map(String::as_str),
            Some("/tmp/claude")
        );
        assert!(!filtered.contains_key("CLAUDE_CODE_OAUTH_TOKEN"));
        assert!(filtered.values().all(|value| value != "secret"));
        // A set credential is recorded only as present; a blank one not at all.
        assert_eq!(
            filtered.get("?CLAUDE_CODE_OAUTH_TOKEN").map(String::as_str),
            Some("1")
        );
        assert!(!filtered.contains_key("?ANTHROPIC_API_KEY"));
        assert_eq!(filtered.len(), 2);
    }
}
