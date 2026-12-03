//! Detects whether each upstream CLI (Codex, Claude Code, Antigravity, Grok Build) is currently
//! configured to use its official subscription login or an unofficial gateway (such as Sub2API or
//! CLIProxyAPI), based on local configuration files and environment variables.

use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::{Path, PathBuf},
};

use serde_json::Value as JsonValue;
use toml::Value as TomlValue;

use crate::providers::{
    provider_family, upstream_accounts::Upstream, ProviderRegistry, UnofficialConnectionKind,
    UnofficialRoute,
};

/// Claude Code `env` variables that replace its subscription login.
const CLAUDE_ENV_OVERRIDES: &[&str] = &[
    "ANTHROPIC_API_KEY",
    "ANTHROPIC_AUTH_TOKEN",
    "CLAUDE_CODE_OAUTH_TOKEN",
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpstreamRoute {
    /// Upstream CLI/tool uses its official subscription login.
    Official,
    /// Upstream CLI/tool is routed to an unofficial gateway or third-party provider.
    Unofficial {
        base_url: Option<String>,
        named_provider: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveUpstreamRoutes {
    pub codex: UpstreamRoute,
    pub claude: UpstreamRoute,
    pub antigravity: UpstreamRoute,
    pub grok: UpstreamRoute,
}

impl ActiveUpstreamRoutes {
    pub fn for_upstream(&self, upstream: Upstream) -> &UpstreamRoute {
        match upstream {
            Upstream::Codex => &self.codex,
            Upstream::Claude => &self.claude,
            Upstream::Antigravity => &self.antigravity,
            Upstream::Grok => &self.grok,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ActiveConfigResolution {
    pub inactive_provider_ids: Vec<String>,
    /// Maps each active unofficial provider ID to the official upstream provider ID it replaces
    /// (e.g. `"sub2api" -> "codex"`, `"cliproxyapi@claude" -> "claude"`).
    pub active_provider_upstreams: BTreeMap<String, String>,
}

/// Computes inactive provider IDs and active unofficial-to-official upstream mappings when strict
/// active-configuration display is on.
///
/// Only providers belonging to the four upstreams that have official/unofficial variants
/// (`codex`, `claude`, `antigravity`, `grok`, plus `sub2api` and `cliproxyapi` slots) are
/// evaluated; all other providers remain unaffected.
pub fn resolve_active_config(registry: &ProviderRegistry) -> ActiveConfigResolution {
    let routes = detect_system_routes();
    resolve_active_config_for_routes(registry, &routes)
}

pub fn resolve_active_config_for_routes(
    registry: &ProviderRegistry,
    routes: &ActiveUpstreamRoutes,
) -> ActiveConfigResolution {
    let mut resolution = ActiveConfigResolution::default();
    for definition in &registry.catalog().providers {
        let id = &definition.id;
        if let Some(upstream) = Upstream::from_provider_id(id) {
            if !matches!(routes.for_upstream(upstream), UpstreamRoute::Official) {
                resolution.inactive_provider_ids.push(id.clone());
            }
            continue;
        }
        let family = provider_family(id);
        if family != "sub2api" && family != "cliproxyapi" {
            continue;
        }
        let Some(candidate) = registry.unofficial_route(id) else {
            // Unconfigured slots have no active configuration; legacy configured markers whose
            // route has not been hydrated yet stay visible until the first read fills them in.
            let configured = registry
                .runtime(id)
                .is_some_and(|runtime| runtime.has_local_credentials());
            if !configured {
                resolution.inactive_provider_ids.push(id.clone());
            }
            continue;
        };
        let matched_upstream = match candidate.upstream {
            Some(upstream) => {
                matches_unofficial(upstream, routes.for_upstream(upstream), &candidate)
                    .then_some(upstream)
            }
            None => Upstream::ALL.into_iter().find(|upstream| {
                matches_unofficial(*upstream, routes.for_upstream(*upstream), &candidate)
            }),
        };
        match matched_upstream {
            Some(upstream) => {
                resolution
                    .active_provider_upstreams
                    .insert(id.clone(), upstream.provider_id().to_owned());
            }
            None => {
                resolution.inactive_provider_ids.push(id.clone());
            }
        }
    }
    resolution
}

pub fn detect_system_routes() -> ActiveUpstreamRoutes {
    let home = dirs::home_dir().unwrap_or_default();
    let codex_dir = crate::provider_environment::value("CODEX_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".codex"));
    let claude_dir = crate::provider_environment::value("CLAUDE_CONFIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".claude"));
    let gemini_dir = crate::provider_environment::value("GEMINI_CLI_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".gemini"));
    let grok_dir = crate::provider_environment::value("GROK_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".grok"));
    let env = crate::provider_environment::value;

    ActiveUpstreamRoutes {
        codex: detect_codex_route(&codex_dir),
        claude: detect_claude_route(&claude_dir, env),
        antigravity: detect_antigravity_route(&gemini_dir, env),
        grok: detect_grok_route(&grok_dir),
    }
}

pub fn detect_codex_route(codex_dir: &Path) -> UpstreamRoute {
    let main_path = codex_dir.join("config.toml");
    let Ok(raw) = fs::read_to_string(&main_path) else {
        return UpstreamRoute::Official;
    };
    let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
        return UpstreamRoute::Official;
    };

    let selected = doc
        .get("profile")
        .and_then(TomlValue::as_str)
        .and_then(|profile| {
            doc.get("profiles")
                .and_then(|profiles| profiles.get(profile))
                .and_then(|profile_table| profile_table.get("model_provider"))
                .and_then(TomlValue::as_str)
        })
        .or_else(|| doc.get("model_provider").and_then(TomlValue::as_str))
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("openai");

    if selected.eq_ignore_ascii_case("openai") {
        return UpstreamRoute::Official;
    }

    let base_url = codex_provider_base_url(&doc, selected).or_else(|| {
        codex_sibling_config_paths(codex_dir)
            .into_iter()
            .find_map(|path| {
                let text = fs::read_to_string(path).ok()?;
                let sibling = toml::from_str::<TomlValue>(&text).ok()?;
                codex_provider_base_url(&sibling, selected)
            })
    });

    UpstreamRoute::Unofficial {
        base_url,
        named_provider: Some(selected.to_owned()),
    }
}

fn codex_provider_base_url(doc: &TomlValue, id: &str) -> Option<String> {
    doc.get("model_providers")
        .and_then(TomlValue::as_table)
        .and_then(|table| {
            table
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(id))
                .map(|(_, value)| value)
        })
        .and_then(|entry| entry.get("base_url"))
        .and_then(TomlValue::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn codex_sibling_config_paths(codex_dir: &Path) -> Vec<PathBuf> {
    let mut siblings = fs::read_dir(codex_dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        !name.starts_with('.')
                            && name.ends_with(".config.toml")
                            && name.len() > ".config.toml".len()
                    })
        })
        .collect::<Vec<_>>();
    siblings.sort();
    siblings
}

pub fn detect_claude_route(
    claude_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> UpstreamRoute {
    let settings = fs::read_to_string(claude_dir.join("settings.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<JsonValue>(strip_bom(&text)).ok());

    let has_root_override = settings.as_ref().is_some_and(|doc| {
        ["apiKeyHelper", "forceLoginGatewayUrl"]
            .iter()
            .any(|key| doc.get(*key).is_some_and(json_value_is_set))
            || matches!(
                doc.get("forceLoginMethod").and_then(JsonValue::as_str),
                Some("console" | "gateway")
            )
    });

    let settings_env = settings
        .as_ref()
        .and_then(|doc| doc.get("env"))
        .and_then(JsonValue::as_object);

    let has_env_override = CLAUDE_ENV_OVERRIDES.iter().any(|key| {
        if let Some(value) = settings_env.and_then(|map| map.get(*key)) {
            json_value_is_set(value)
        } else {
            env(key).is_some_and(|value| string_is_set(&value))
        }
    });

    if !has_root_override && !has_env_override {
        return UpstreamRoute::Official;
    }

    let base_url = settings_env
        .and_then(|map| map.get("ANTHROPIC_BASE_URL"))
        .and_then(JsonValue::as_str)
        .or_else(|| {
            settings
                .as_ref()
                .and_then(|doc| doc.get("ANTHROPIC_BASE_URL"))
                .and_then(JsonValue::as_str)
        })
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .or_else(|| {
            env("ANTHROPIC_BASE_URL")
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        });

    UpstreamRoute::Unofficial {
        base_url,
        named_provider: None,
    }
}

pub fn detect_antigravity_route(
    gemini_dir: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> UpstreamRoute {
    let settings_path = gemini_dir.join("antigravity-cli").join("settings.json");
    let uses_gemini_api = fs::read_to_string(settings_path)
        .ok()
        .and_then(|text| serde_json::from_str::<JsonValue>(strip_bom(&text)).ok())
        .and_then(|doc| {
            doc.get("modelProvider")
                .and_then(JsonValue::as_str)
                .map(|value| value == "gemini")
        })
        .unwrap_or(false);

    if !uses_gemini_api {
        return UpstreamRoute::Official;
    }

    let env_file_values = fs::read_to_string(gemini_dir.join(".env"))
        .ok()
        .map(|text| parse_dotenv(&text))
        .unwrap_or_default();

    let base_url = env_file_values
        .get("GOOGLE_GEMINI_BASE_URL")
        .cloned()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| {
            env("GOOGLE_GEMINI_BASE_URL")
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        });

    UpstreamRoute::Unofficial {
        base_url,
        named_provider: None,
    }
}

pub fn detect_grok_route(grok_dir: &Path) -> UpstreamRoute {
    let Ok(raw) = fs::read_to_string(grok_dir.join("config.toml")) else {
        return UpstreamRoute::Official;
    };
    let Ok(doc) = toml::from_str::<TomlValue>(&raw) else {
        return UpstreamRoute::Official;
    };

    let preferred_method = doc
        .get("grok_com_config")
        .and_then(|table| table.get("preferred_method"))
        .or_else(|| {
            doc.get("auth")
                .and_then(|table| table.get("preferred_method"))
        })
        .and_then(TomlValue::as_str)
        .map(str::trim);

    if preferred_method == Some("api_key") {
        let endpoints = doc.get("endpoints");
        let url = |key: &str| {
            endpoints
                .and_then(|table| table.get(key))
                .and_then(TomlValue::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
        };
        let base_url = url("models_base_url")
            .or_else(|| url("xai_api_base_url"))
            .or_else(|| url("cli_chat_proxy_base_url"));
        return UpstreamRoute::Unofficial {
            base_url,
            named_provider: None,
        };
    }

    // Legacy per-model routing in Grok Build (`[models].default` -> `[model.<id>]`).
    if let Some(default_model) = doc
        .get("models")
        .and_then(|table| table.get("default"))
        .and_then(TomlValue::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        if let Some(model_table) = doc.get("model").and_then(|table| table.get(default_model)) {
            if let Some(base_url) = model_table
                .get("base_url")
                .or_else(|| model_table.get("api_base_url"))
                .and_then(TomlValue::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                return UpstreamRoute::Unofficial {
                    base_url: Some(base_url.to_owned()),
                    named_provider: None,
                };
            }
            if let Some(provider_name) = model_table
                .get("model_provider")
                .and_then(TomlValue::as_str)
                .map(str::trim)
                .filter(|value| !value.is_empty())
            {
                let base_url = doc
                    .get("model_providers")
                    .and_then(|table| table.get(provider_name))
                    .and_then(|provider| provider.get("base_url"))
                    .and_then(TomlValue::as_str)
                    .map(str::trim)
                    .filter(|value| !value.is_empty())
                    .map(str::to_owned);
                return UpstreamRoute::Unofficial {
                    base_url,
                    named_provider: Some(provider_name.to_owned()),
                };
            }
        }
    }

    UpstreamRoute::Official
}

fn matches_unofficial(
    upstream: Upstream,
    active: &UpstreamRoute,
    candidate: &UnofficialRoute,
) -> bool {
    let UpstreamRoute::Unofficial {
        base_url: active_url,
        named_provider: active_name,
    } = active
    else {
        return false;
    };

    if upstream == Upstream::Codex && candidate.kind == UnofficialConnectionKind::Sub2Api {
        if let (Some(expected), Some(actual)) =
            (candidate.named_provider.as_deref(), active_name.as_deref())
        {
            if expected.eq_ignore_ascii_case(actual) {
                return true;
            }
        }
    }

    let Some(active_url) = active_url.as_deref() else {
        return false;
    };

    let active_norm = normalize_active_url(upstream, candidate.kind, active_url);
    let candidate_norm = normalize_candidate_url(upstream, candidate.kind, &candidate.base_url);
    same_address(&active_norm, &candidate_norm)
}

fn normalize_active_url(upstream: Upstream, kind: UnofficialConnectionKind, url: &str) -> String {
    let url = extract_upstream(url);
    match upstream {
        Upstream::Codex | Upstream::Grok => strip_suffix(url, &["/api/v1", "/v1"]),
        Upstream::Claude => strip_suffix(url, &["/api/v1", "/v1"]),
        Upstream::Antigravity => match kind {
            UnofficialConnectionKind::Sub2Api => strip_suffix(url, &["/antigravity"]),
            UnofficialConnectionKind::CliProxyApi => strip_suffix(url, &[]),
        },
    }
}

fn normalize_candidate_url(
    upstream: Upstream,
    kind: UnofficialConnectionKind,
    url: &str,
) -> String {
    let url = extract_upstream(url);
    match upstream {
        Upstream::Codex | Upstream::Grok => strip_suffix(url, &["/api/v1", "/v1"]),
        Upstream::Claude => strip_suffix(url, &["/api/v1", "/v1"]),
        Upstream::Antigravity => match kind {
            UnofficialConnectionKind::Sub2Api => strip_suffix(url, &["/antigravity"]),
            UnofficialConnectionKind::CliProxyApi => strip_suffix(url, &[]),
        },
    }
}

/// Extracts an embedded upstream URL when routed through a path-forwarding local proxy
/// (such as Coport's `http://127.0.0.1:8787/anthropic/https://relay.example.com`).
fn extract_upstream(url: &str) -> &str {
    ["/https://", "/http://"]
        .iter()
        .filter_map(|scheme| url.find(scheme))
        .min()
        .map_or(url, |at| &url[at + 1..])
}

fn strip_suffix(url: &str, suffixes: &[&str]) -> String {
    let url = url.trim().trim_end_matches('/');
    suffixes
        .iter()
        .find_map(|suffix| url.strip_suffix(suffix))
        .unwrap_or(url)
        .trim_end_matches('/')
        .to_owned()
}

fn same_address(a: &str, b: &str) -> bool {
    let parsed = |url: &str| {
        let url = reqwest::Url::parse(url.trim()).ok()?;
        Some((
            url.scheme().to_owned(),
            url.host_str()?.to_owned(),
            url.port_or_known_default(),
            url.path().trim_end_matches('/').to_owned(),
        ))
    };
    match (parsed(a), parsed(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a
            .trim()
            .trim_end_matches('/')
            .eq_ignore_ascii_case(b.trim().trim_end_matches('/')),
    }
}

fn strip_bom(text: &str) -> &str {
    text.trim_start_matches('\u{feff}')
}

fn string_is_set(value: &str) -> bool {
    !matches!(value.trim(), "" | "0" | "false")
}

fn json_value_is_set(value: &JsonValue) -> bool {
    match value {
        JsonValue::Null => false,
        JsonValue::String(text) => string_is_set(text),
        JsonValue::Bool(flag) => *flag,
        _ => true,
    }
}

fn parse_dotenv(text: &str) -> HashMap<String, String> {
    let mut values = HashMap::new();
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line.strip_prefix("export ").map(str::trim).unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let unquoted = if (value.starts_with('\'') && value.ends_with('\'') && value.len() >= 2)
            || (value.starts_with('"') && value.ends_with('"') && value.len() >= 2)
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        values.insert(key.to_owned(), unquoted.to_owned());
    }
    values
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use tempfile::tempdir;

    use crate::{
        models::{
            MetricDefinition, MetricSection, MetricSource, ProviderDefinition, ProviderSnapshot,
        },
        providers::{
            upstream_accounts::Upstream, ProviderError, ProviderRegistry, UnofficialConnectionKind,
            UnofficialRoute, UsageProvider,
        },
    };

    use super::{
        detect_antigravity_route, detect_claude_route, detect_codex_route, detect_grok_route,
        resolve_active_config_for_routes, ActiveUpstreamRoutes, UpstreamRoute,
    };

    struct MockProvider {
        definition: ProviderDefinition,
        configured: bool,
        route: Option<UnofficialRoute>,
    }

    impl UsageProvider for MockProvider {
        fn definition(&self) -> ProviderDefinition {
            self.definition.clone()
        }

        fn has_local_credentials(&self) -> bool {
            self.configured
        }

        fn unofficial_route(&self) -> Option<UnofficialRoute> {
            self.route.clone()
        }

        fn refresh(&self) -> Result<ProviderSnapshot, ProviderError> {
            unreachable!()
        }
    }

    fn mock_provider(
        id: &str,
        configured: bool,
        route: Option<UnofficialRoute>,
    ) -> Arc<dyn UsageProvider> {
        Arc::new(MockProvider {
            definition: ProviderDefinition {
                id: id.into(),
                display_name: id.into(),
                short_name: id.into(),
                fallback_enabled: id == "codex",
                local_usage_source_note: None,
                links: vec![],
                metrics: vec![MetricDefinition::new(
                    format!("{id}.session"),
                    "Session",
                    MetricSource::Quota {
                        source_id: "session".into(),
                        session_window: true,
                    },
                    true,
                    true,
                    MetricSection::AlwaysVisible,
                    true,
                    Some("S"),
                    None,
                )],
            },
            configured,
            route,
        })
    }

    #[test]
    fn codex_detects_official_and_profile_or_root_provider() {
        let dir = tempdir().unwrap();
        assert_eq!(detect_codex_route(dir.path()), UpstreamRoute::Official);

        fs::write(
            dir.path().join("config.toml"),
            r#"
model_provider = "openai"

[model_providers.relay]
base_url = "https://relay.example.com/v1"
"#,
        )
        .unwrap();
        assert_eq!(detect_codex_route(dir.path()), UpstreamRoute::Official);

        fs::write(
            dir.path().join("config.toml"),
            r#"
profile = "work"

[profiles.work]
model_provider = "relay"

[model_providers.relay]
base_url = "https://relay.example.com/v1"
"#,
        )
        .unwrap();
        assert_eq!(
            detect_codex_route(dir.path()),
            UpstreamRoute::Unofficial {
                base_url: Some("https://relay.example.com/v1".into()),
                named_provider: Some("relay".into()),
            }
        );
    }

    #[test]
    fn claude_detects_official_relay_and_override_settings_or_env() {
        let dir = tempdir().unwrap();
        assert_eq!(
            detect_claude_route(dir.path(), |_| None),
            UpstreamRoute::Official
        );

        // Local OAuth relay without login overrides is still official subscription.
        fs::write(
            dir.path().join("settings.json"),
            r#"{"forceLoginMethod":"claudeai","env":{"ANTHROPIC_BASE_URL":"http://127.0.0.1:8787/anthropic","ANTHROPIC_AUTH_TOKEN":"","CLAUDE_CODE_USE_BEDROCK":"0"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect_claude_route(dir.path(), |_| None),
            UpstreamRoute::Official
        );

        // apiKeyHelper + ANTHROPIC_BASE_URL routes to unofficial gateway.
        fs::write(
            dir.path().join("settings.json"),
            r#"{"apiKeyHelper":"printf '%s' \"$CLAUDE_SUB2API_API_KEY\"","env":{"ANTHROPIC_BASE_URL":"https://sub.example.com"}}"#,
        )
        .unwrap();
        assert_eq!(
            detect_claude_route(dir.path(), |_| None),
            UpstreamRoute::Unofficial {
                base_url: Some("https://sub.example.com".into()),
                named_provider: None,
            }
        );

        // Process environment override with no settings file.
        let empty = tempdir().unwrap();
        assert_eq!(
            detect_claude_route(empty.path(), |key| match key {
                "ANTHROPIC_AUTH_TOKEN" => Some("sk-ant".into()),
                "ANTHROPIC_BASE_URL" => Some("http://127.0.0.1:8317".into()),
                _ => None,
            }),
            UpstreamRoute::Unofficial {
                base_url: Some("http://127.0.0.1:8317".into()),
                named_provider: None,
            }
        );
    }

    #[test]
    fn antigravity_detects_login_vs_gemini_api_mode_and_dotenv() {
        let dir = tempdir().unwrap();
        assert_eq!(
            detect_antigravity_route(dir.path(), |_| None),
            UpstreamRoute::Official
        );

        let cli_dir = dir.path().join("antigravity-cli");
        fs::create_dir_all(&cli_dir).unwrap();
        fs::write(
            cli_dir.join("settings.json"),
            r#"{"modelProvider":"gemini"}"#,
        )
        .unwrap();
        fs::write(
            dir.path().join(".env"),
            "GOOGLE_GEMINI_BASE_URL='https://old.example/antigravity'\nGOOGLE_GEMINI_BASE_URL='https://sub.example.com/antigravity'\n",
        )
        .unwrap();

        assert_eq!(
            detect_antigravity_route(dir.path(), |_| None),
            UpstreamRoute::Unofficial {
                base_url: Some("https://sub.example.com/antigravity".into()),
                named_provider: None,
            }
        );
    }

    #[test]
    fn grok_detects_official_vs_session_api_key_gateway() {
        let dir = tempdir().unwrap();
        assert_eq!(detect_grok_route(dir.path()), UpstreamRoute::Official);

        fs::write(
            dir.path().join("config.toml"),
            r#"
[auth]
preferred_method = "api_key"

[endpoints]
cli_chat_proxy_base_url = "http://127.0.0.1:8317/v1"
xai_api_base_url = "http://127.0.0.1:8317/v1"
"#,
        )
        .unwrap();

        assert_eq!(
            detect_grok_route(dir.path()),
            UpstreamRoute::Unofficial {
                base_url: Some("http://127.0.0.1:8317/v1".into()),
                named_provider: None,
            }
        );
    }

    #[test]
    fn mutually_exclusive_filtering_keeps_only_active_config_per_upstream() {
        let registry = ProviderRegistry::new(vec![
            mock_provider("codex", true, None),
            mock_provider("claude", true, None),
            mock_provider("antigravity", true, None),
            mock_provider("grok", true, None),
            mock_provider("cursor", true, None),
            mock_provider(
                "sub2api",
                true,
                Some(UnofficialRoute {
                    kind: UnofficialConnectionKind::Sub2Api,
                    upstream: Some(Upstream::Codex),
                    base_url: "https://sub.example.com".into(),
                    named_provider: Some("relay".into()),
                }),
            ),
            mock_provider(
                "cliproxyapi@codex",
                true,
                Some(UnofficialRoute {
                    kind: UnofficialConnectionKind::CliProxyApi,
                    upstream: Some(Upstream::Codex),
                    base_url: "http://127.0.0.1:8317".into(),
                    named_provider: None,
                }),
            ),
            mock_provider(
                "cliproxyapi@claude",
                true,
                Some(UnofficialRoute {
                    kind: UnofficialConnectionKind::CliProxyApi,
                    upstream: Some(Upstream::Claude),
                    base_url: "http://127.0.0.1:8317".into(),
                    named_provider: None,
                }),
            ),
            mock_provider(
                "cliproxyapi@antigravity",
                true,
                Some(UnofficialRoute {
                    kind: UnofficialConnectionKind::CliProxyApi,
                    upstream: Some(Upstream::Antigravity),
                    base_url: "http://127.0.0.1:8317".into(),
                    named_provider: None,
                }),
            ),
            mock_provider(
                "cliproxyapi@grok",
                true,
                Some(UnofficialRoute {
                    kind: UnofficialConnectionKind::CliProxyApi,
                    upstream: Some(Upstream::Grok),
                    base_url: "http://127.0.0.1:8317".into(),
                    named_provider: None,
                }),
            ),
        ])
        .unwrap();

        // Codex -> Sub2API, Claude -> CPA, Antigravity -> Official, Grok -> Official.
        let routes = ActiveUpstreamRoutes {
            codex: UpstreamRoute::Unofficial {
                base_url: Some("https://sub.example.com/v1".into()),
                named_provider: Some("relay".into()),
            },
            claude: UpstreamRoute::Unofficial {
                base_url: Some("http://127.0.0.1:8317".into()),
                named_provider: None,
            },
            antigravity: UpstreamRoute::Official,
            grok: UpstreamRoute::Official,
        };

        let resolved = resolve_active_config_for_routes(&registry, &routes);
        let inactive = &resolved.inactive_provider_ids;
        assert!(inactive.contains(&"codex".to_owned()));
        assert!(!inactive.contains(&"sub2api".to_owned()));
        assert!(inactive.contains(&"cliproxyapi@codex".to_owned()));
        assert_eq!(
            resolved
                .active_provider_upstreams
                .get("sub2api")
                .map(String::as_str),
            Some("codex")
        );

        assert!(inactive.contains(&"claude".to_owned()));
        assert!(!inactive.contains(&"cliproxyapi@claude".to_owned()));
        assert_eq!(
            resolved
                .active_provider_upstreams
                .get("cliproxyapi@claude")
                .map(String::as_str),
            Some("claude")
        );

        assert!(!inactive.contains(&"antigravity".to_owned()));
        assert!(inactive.contains(&"cliproxyapi@antigravity".to_owned()));

        assert!(!inactive.contains(&"grok".to_owned()));
        assert!(inactive.contains(&"cliproxyapi@grok".to_owned()));

        // Unrelated providers are never hidden.
        assert!(!inactive.contains(&"cursor".to_owned()));
    }
}
