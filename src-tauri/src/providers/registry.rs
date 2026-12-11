use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

use crate::models::{
    AppSettings, MetricSection, MetricSource, ProviderCatalog, ProviderDefinition, ProviderLink,
};

use super::{CacheIdentity, UsageProvider};

const MAX_DEFAULT_PINS: usize = 2;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ProviderRegistryError {
    #[error("Provider registry contains no providers.")]
    Empty,
    #[error("Provider definition is invalid: {0}")]
    Invalid(String),
}

pub struct ProviderRegistry {
    runtimes: HashMap<String, Arc<dyn UsageProvider>>,
    catalog: ProviderCatalog,
    definition_indices: HashMap<String, usize>,
    metric_indices: HashMap<String, (usize, usize)>,
}

impl ProviderRegistry {
    pub fn new(providers: Vec<Arc<dyn UsageProvider>>) -> Result<Self, ProviderRegistryError> {
        if providers.is_empty() {
            return Err(ProviderRegistryError::Empty);
        }

        let mut runtimes = HashMap::new();
        let mut definitions = Vec::with_capacity(providers.len());
        let mut definition_indices = HashMap::new();
        let mut metric_indices = HashMap::new();
        let mut metric_owners = BTreeMap::<String, String>::new();
        let mut api_key_provider_ids = Vec::new();
        let mut connection_config_provider_ids = Vec::new();

        for provider in providers {
            let mut definition = provider.definition();
            definition.links = definition
                .links
                .iter()
                .filter_map(crate::models::ProviderLink::visible)
                .collect();
            if runtimes.contains_key(&definition.id) {
                return Err(invalid(format!(
                    "duplicate provider id `{}`",
                    definition.id
                )));
            }
            validate_definition(&definition, &metric_owners)?;
            let provider_index = definitions.len();
            definition_indices.insert(definition.id.clone(), provider_index);
            for (metric_index, metric) in definition.metrics.iter().enumerate() {
                metric_owners.insert(metric.id.clone(), definition.id.clone());
                metric_indices.insert(metric.id.clone(), (provider_index, metric_index));
            }
            if provider.supports_api_key_configuration() {
                api_key_provider_ids.push(definition.id.clone());
            }
            if provider.supports_connection_configuration() {
                connection_config_provider_ids.push(definition.id.clone());
            }
            runtimes.insert(definition.id.clone(), provider);
            definitions.push(definition);
        }
        if !definitions
            .iter()
            .any(|definition| definition.fallback_enabled)
        {
            return Err(invalid("registry has no fallback-enabled provider"));
        }

        Ok(Self {
            runtimes,
            catalog: ProviderCatalog {
                providers: definitions,
                api_key_provider_ids,
                connection_config_provider_ids,
            },
            definition_indices,
            metric_indices,
        })
    }

    pub fn catalog(&self) -> &ProviderCatalog {
        &self.catalog
    }

    pub fn runtime(&self, id: &str) -> Option<Arc<dyn UsageProvider>> {
        self.runtimes.get(id).cloned()
    }

    pub fn definition(&self, id: &str) -> Option<&ProviderDefinition> {
        self.definition_indices
            .get(id)
            .and_then(|index| self.catalog.providers.get(*index))
    }

    pub fn display_name(&self, id: &str, settings: &AppSettings) -> Option<String> {
        let custom = |key: &str| {
            settings
                .provider_names
                .get(key)
                .map(|name| name.trim())
                .filter(|name| !name.is_empty())
        };
        let custom_name = match super::cliproxyapi::named_by(id) {
            Some((server, upstream)) => custom(&server).map(|name| format!("{name} · {upstream}")),
            None => custom(id).map(str::to_owned),
        };
        custom_name.or_else(|| {
            self.runtimes
                .get(id)
                .map(|provider| provider.display_name())
        })
    }

    pub fn cache_identity(&self, id: &str) -> CacheIdentity<'_> {
        self.runtimes
            .get(id)
            .map(|runtime| runtime.cache_identity())
            .unwrap_or(CacheIdentity::Unscoped)
    }

    pub fn supports_account_names(&self, id: &str) -> bool {
        self.runtimes
            .get(id)
            .is_some_and(|runtime| runtime.supports_account_names())
    }

    pub fn upstream_provider_id(&self, id: &str) -> Option<&'static str> {
        self.runtimes
            .get(id)
            .and_then(|runtime| runtime.upstream_provider_id())
    }

    pub fn unofficial_route(&self, id: &str) -> Option<super::UnofficialRoute> {
        self.runtimes
            .get(id)
            .and_then(|runtime| runtime.unofficial_route())
    }

    pub fn links(&self, id: &str) -> Vec<ProviderLink> {
        if let Some(links) = self
            .runtimes
            .get(id)
            .and_then(|runtime| runtime.dynamic_links())
        {
            return links
                .into_iter()
                .filter_map(|link| link.visible())
                .collect();
        }
        self.definition(id)
            .map(|definition| definition.links.clone())
            .unwrap_or_default()
    }

    pub fn dynamic_provider_links(&self) -> BTreeMap<String, Vec<ProviderLink>> {
        self.catalog
            .providers
            .iter()
            .filter_map(|definition| {
                let links = self
                    .runtimes
                    .get(&definition.id)?
                    .dynamic_links()?
                    .into_iter()
                    .filter_map(|link| link.visible())
                    .collect::<Vec<_>>();
                (!links.is_empty()).then(|| (definition.id.clone(), links))
            })
            .collect()
    }

    pub fn observed_account_provider_ids(&self) -> Vec<String> {
        self.catalog
            .providers
            .iter()
            .filter(|definition| {
                self.runtimes
                    .get(&definition.id)
                    .is_some_and(|runtime| runtime.account_identity().is_some())
            })
            .map(|definition| definition.id.clone())
            .collect()
    }

    /// Launch-observed account identities for providers that switch accounts per credential,
    /// excluding connection-configured slot providers.
    pub fn launch_accounts(&self) -> Vec<(String, String)> {
        self.catalog
            .providers
            .iter()
            .filter_map(|definition| {
                let runtime = self.runtimes.get(&definition.id)?;
                if runtime.supports_connection_configuration() {
                    return None;
                }
                let identity = runtime.account_identity()?;
                Some((definition.id.clone(), identity.to_owned()))
            })
            .collect()
    }

    pub fn metric(&self, id: &str) -> Option<&crate::models::MetricDefinition> {
        let (provider_index, metric_index) = *self.metric_indices.get(id)?;
        self.catalog
            .providers
            .get(provider_index)?
            .metrics
            .get(metric_index)
    }

    /// A single runtime under test need not be the app's fallback-enabled provider.
    #[cfg(test)]
    pub(crate) fn single_for_test(provider: Arc<dyn UsageProvider>) -> Self {
        let definition = provider.definition();
        let id = definition.id.clone();
        let mut catalog_definition = definition;
        catalog_definition.fallback_enabled = true;
        let mut registry = Self::from_definitions(vec![catalog_definition]).unwrap();
        registry.runtimes.insert(id, provider);
        registry
    }

    #[cfg(test)]
    pub fn from_definitions(
        definitions: Vec<ProviderDefinition>,
    ) -> Result<Self, ProviderRegistryError> {
        Self::new(
            definitions
                .into_iter()
                .map(|definition| {
                    Arc::new(DefinitionOnlyProvider(definition)) as Arc<dyn UsageProvider>
                })
                .collect(),
        )
    }
}

#[cfg(test)]
struct DefinitionOnlyProvider(ProviderDefinition);

#[cfg(test)]
impl UsageProvider for DefinitionOnlyProvider {
    fn definition(&self) -> ProviderDefinition {
        self.0.clone()
    }

    fn supports_account_names(&self) -> bool {
        matches!(super::provider_family(&self.0.id), "claude" | "codex")
    }

    fn has_local_credentials(&self) -> bool {
        false
    }

    fn refresh(&self) -> Result<crate::models::ProviderSnapshot, super::ProviderError> {
        unreachable!()
    }
}

fn validate_definition(
    provider: &ProviderDefinition,
    metric_owners: &BTreeMap<String, String>,
) -> Result<(), ProviderRegistryError> {
    if provider.id.trim().is_empty() {
        return Err(invalid("provider id is empty"));
    }
    if provider.display_name.trim().is_empty() {
        return Err(invalid(format!(
            "provider `{}` has no display name",
            provider.id
        )));
    }
    if provider.short_name.trim().is_empty() {
        return Err(invalid(format!(
            "provider `{}` has no tray short name",
            provider.id
        )));
    }
    if provider.metrics.is_empty() {
        return Err(invalid(format!(
            "provider `{}` has no metrics",
            provider.id
        )));
    }

    let prefix = format!("{}.", provider.id);
    let mut local_ids = BTreeMap::<&str, ()>::new();
    let mut default_pins = 0;
    let mut has_visible_metric = false;

    for metric in &provider.metrics {
        if !metric.id.starts_with(&prefix) || metric.id.len() == prefix.len() {
            return Err(invalid(format!(
                "metric `{}` must use provider prefix `{prefix}`",
                metric.id
            )));
        }
        if local_ids.insert(metric.id.as_str(), ()).is_some()
            || metric_owners.contains_key(&metric.id)
        {
            return Err(invalid(format!("duplicate metric id `{}`", metric.id)));
        }
        if metric.label.trim().is_empty() {
            return Err(invalid(format!("metric `{}` has no label", metric.id)));
        }
        if metric
            .source
            .source_id()
            .is_some_and(|source| source.trim().is_empty())
        {
            return Err(invalid(format!(
                "metric `{}` has an empty source id",
                metric.id
            )));
        }
        if matches!(metric.source, MetricSource::Trend) && metric.pinnable {
            return Err(invalid(format!(
                "trend metric `{}` cannot be pinnable",
                metric.id
            )));
        }
        if metric.default_pinned && (!metric.pinnable || !metric.default_enabled) {
            return Err(invalid(format!(
                "metric `{}` has an invalid default pin",
                metric.id
            )));
        }
        if metric.pinnable != metric.tray.is_some() {
            return Err(invalid(format!(
                "metric `{}` has inconsistent tray metadata",
                metric.id
            )));
        }
        if metric
            .tray
            .as_ref()
            .is_some_and(|tray| tray.short_label.trim().is_empty())
        {
            return Err(invalid(format!(
                "metric `{}` has an empty tray label",
                metric.id
            )));
        }
        default_pins += usize::from(metric.default_pinned);
        has_visible_metric |=
            metric.default_enabled && metric.default_section == MetricSection::AlwaysVisible;
    }

    if default_pins > MAX_DEFAULT_PINS {
        return Err(invalid(format!(
            "provider `{}` has more than {MAX_DEFAULT_PINS} default pins",
            provider.id
        )));
    }
    if !has_visible_metric {
        return Err(invalid(format!(
            "provider `{}` has no default always-visible metric",
            provider.id
        )));
    }
    Ok(())
}

fn invalid(message: impl Into<String>) -> ProviderRegistryError {
    ProviderRegistryError::Invalid(message.into())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::{
        models::{
            MetricDefinition, MetricSection, MetricSource, ProviderDefinition, ProviderSnapshot,
        },
        providers::{ProviderError, UsageProvider},
    };

    use super::{ProviderRegistry, ProviderRegistryError};

    struct StubProvider(ProviderDefinition);

    struct ApiKeyStubProvider(ProviderDefinition);

    impl UsageProvider for StubProvider {
        fn definition(&self) -> ProviderDefinition {
            self.0.clone()
        }

        fn has_local_credentials(&self) -> bool {
            false
        }

        fn refresh(&self) -> Result<ProviderSnapshot, ProviderError> {
            unreachable!()
        }
    }

    impl UsageProvider for ApiKeyStubProvider {
        fn definition(&self) -> ProviderDefinition {
            self.0.clone()
        }

        fn has_local_credentials(&self) -> bool {
            false
        }

        fn supports_api_key_configuration(&self) -> bool {
            true
        }

        fn refresh(&self) -> Result<ProviderSnapshot, ProviderError> {
            unreachable!()
        }
    }

    fn definition(id: &str) -> ProviderDefinition {
        ProviderDefinition {
            id: id.into(),
            display_name: "Provider".into(),
            short_name: "P".into(),
            fallback_enabled: true,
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
        }
    }

    fn runtime(definition: ProviderDefinition) -> Arc<dyn UsageProvider> {
        Arc::new(StubProvider(definition))
    }

    #[test]
    fn registry_preserves_definition_order_and_indexes_runtimes() {
        let registry = ProviderRegistry::new(vec![
            runtime(definition("first")),
            runtime(definition("second")),
        ])
        .unwrap();

        assert_eq!(
            registry
                .catalog()
                .providers
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(registry.runtime("second").is_some());
        assert!(registry.definition("first").is_some());
        assert!(registry.metric("first.session").is_some());
    }

    #[test]
    fn display_name_prefers_custom_names_over_runtime_names() {
        let registry = ProviderRegistry::new(vec![runtime(definition("first"))]).unwrap();
        let mut settings = crate::models::AppSettings::default();
        settings
            .provider_names
            .insert("first".into(), " Work ".into());

        assert_eq!(
            registry.display_name("first", &settings).as_deref(),
            Some("Work")
        );
        assert_eq!(registry.display_name("missing", &settings), None);
    }

    #[test]
    fn names_each_cliproxyapi_upstream_card_after_its_server() {
        let registry = ProviderRegistry::new(vec![
            runtime(definition("cliproxyapi@codex")),
            runtime(definition("cliproxyapi@claude-2")),
        ])
        .unwrap();
        let mut settings = crate::models::AppSettings::default();
        settings
            .provider_names
            .insert("cliproxyapi@codex".into(), " Home ".into());
        settings
            .provider_names
            .insert("cliproxyapi@claude-2".into(), "Ignored".into());
        settings
            .provider_names
            .insert("cliproxyapi@codex-2".into(), "Office".into());

        assert_eq!(
            registry
                .display_name("cliproxyapi@codex", &settings)
                .as_deref(),
            Some("Home · Codex")
        );
        assert_eq!(
            registry
                .display_name("cliproxyapi@claude-2", &settings)
                .as_deref(),
            Some("Office · Claude")
        );
    }

    #[test]
    fn registry_exposes_api_key_configuration_capabilities() {
        let registry = ProviderRegistry::new(vec![
            runtime(definition("local")),
            Arc::new(ApiKeyStubProvider(definition("keyed"))),
        ])
        .unwrap();

        assert_eq!(registry.catalog().api_key_provider_ids, ["keyed"]);
    }

    #[test]
    fn registry_exposes_only_trimmed_http_provider_links() {
        let mut provider = definition("links");
        provider.links = vec![
            crate::models::ProviderLink::new(" Status ", " https://status.example.com/ "),
            crate::models::ProviderLink::new("", "https://example.com/"),
            crate::models::ProviderLink::new("File", "file:///tmp/private"),
        ];

        let registry = ProviderRegistry::new(vec![runtime(provider)]).unwrap();

        assert_eq!(
            registry.definition("links").unwrap().links,
            vec![crate::models::ProviderLink::new(
                "Status",
                "https://status.example.com/"
            )]
        );
    }

    #[test]
    fn registry_rejects_duplicate_provider_and_metric_ids() {
        let duplicate_provider = ProviderRegistry::new(vec![
            runtime(definition("same")),
            runtime(definition("same")),
        ]);
        assert!(matches!(
            duplicate_provider,
            Err(ProviderRegistryError::Invalid(message)) if message.contains("duplicate provider")
        ));

        let mut duplicated = definition("metrics");
        duplicated.metrics.push(duplicated.metrics[0].clone());
        let duplicate_metric = ProviderRegistry::new(vec![runtime(duplicated)]);
        assert!(matches!(
            duplicate_metric,
            Err(ProviderRegistryError::Invalid(message)) if message.contains("duplicate metric")
        ));
    }

    #[test]
    fn registry_rejects_invalid_defaults_and_sources() {
        let mut invalid_pin = definition("pin");
        invalid_pin.metrics[0].pinnable = false;
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(invalid_pin)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("default pin")
        ));

        let mut hidden = definition("hidden");
        hidden.metrics[0].default_section = MetricSection::OnDemand;
        hidden.metrics[0].default_pinned = false;
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(hidden)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("always-visible")
        ));

        let mut empty_source = definition("source");
        empty_source.metrics[0].source = MetricSource::Quota {
            source_id: " ".into(),
            session_window: false,
        };
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(empty_source)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("empty source")
        ));

        let mut wrong_prefix = definition("prefix");
        wrong_prefix.metrics[0].id = "other.session".into();
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(wrong_prefix)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("provider prefix")
        ));

        let mut trend = definition("trend");
        trend.metrics[0].source = MetricSource::Trend;
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(trend)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("cannot be pinnable")
        ));

        let mut empty_tray = definition("tray");
        empty_tray.metrics[0].tray.as_mut().unwrap().short_label = " ".into();
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(empty_tray)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("empty tray label")
        ));

        let mut missing_tray = definition("missing-tray");
        missing_tray.metrics[0].tray = None;
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(missing_tray)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("inconsistent tray metadata")
        ));

        let mut no_fallback = definition("no-fallback");
        no_fallback.fallback_enabled = false;
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(no_fallback)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("no fallback-enabled")
        ));

        let mut too_many_pins = definition("pins");
        for suffix in ["weekly", "monthly"] {
            let mut metric = too_many_pins.metrics[0].clone();
            metric.id = format!("pins.{suffix}");
            if let MetricSource::Quota { source_id, .. } = &mut metric.source {
                *source_id = suffix.to_owned();
            }
            too_many_pins.metrics.push(metric);
        }
        assert!(matches!(
            ProviderRegistry::new(vec![runtime(too_many_pins)]),
            Err(ProviderRegistryError::Invalid(message)) if message.contains("more than 2 default pins")
        ));
    }

    #[test]
    fn builtin_provider_catalog_keeps_the_product_defaults() {
        use crate::providers::{
            antigravity, claude, codex, copilot, cursor, devin, grok, opencode, openrouter, zai,
        };

        let registry = ProviderRegistry::new(vec![
            runtime(claude::definition()),
            runtime(codex::definition()),
            runtime(cursor::definition()),
            runtime(antigravity::definition()),
            runtime(copilot::definition()),
            runtime(devin::definition()),
            runtime(grok::definition()),
            runtime(opencode::definition()),
            runtime(openrouter::definition()),
            runtime(zai::definition()),
        ])
        .unwrap();
        let catalog = registry.catalog();

        assert_eq!(
            catalog
                .providers
                .iter()
                .map(|provider| provider.id.as_str())
                .collect::<Vec<_>>(),
            [
                "claude",
                "codex",
                "cursor",
                "antigravity",
                "copilot",
                "devin",
                "grok",
                "opencode",
                "openrouter",
                "zai",
            ]
        );
        assert_eq!(
            registry
                .definition("codex")
                .unwrap()
                .metrics
                .iter()
                .map(|metric| metric.id.as_str())
                .collect::<Vec<_>>(),
            [
                "codex.session",
                "codex.weekly",
                "codex.spark",
                "codex.sparkWeekly",
                "codex.creditLimit",
                "codex.trend",
                "codex.credits",
                "codex.rateLimitResets",
                "codex.today",
                "codex.yesterday",
                "codex.last30",
            ]
        );
        assert!(registry.definition("codex").unwrap().fallback_enabled);
        assert!(registry.definition("claude").unwrap().fallback_enabled);
        assert!(registry.definition("cursor").unwrap().fallback_enabled);
        for provider_id in [
            "antigravity",
            "copilot",
            "devin",
            "grok",
            "opencode",
            "openrouter",
            "zai",
        ] {
            assert!(!registry.definition(provider_id).unwrap().fallback_enabled);
        }
        assert!(registry
            .metric("claude.session")
            .unwrap()
            .source
            .session_window());

        let serialized = serde_json::to_value(catalog).unwrap();
        let codex = &serialized["providers"][1];
        assert_eq!(codex["displayName"], "Codex");
        let metrics = codex["metrics"].as_array().unwrap();
        let source =
            |id: &str| &metrics.iter().find(|metric| metric["id"] == id).unwrap()["source"];
        assert_eq!(
            source("codex.rateLimitResets"),
            &serde_json::json!({"kind":"value","sourceId":"rateLimitResets"})
        );
        assert_eq!(
            source("codex.last30"),
            &serde_json::json!({"kind":"usage","period":"last30Days"})
        );
    }

    #[test]
    fn launch_accounts_excludes_connection_configured_and_unscoped_providers() {
        struct AccountStub {
            definition: ProviderDefinition,
            identity: Option<&'static str>,
            connection_configured: bool,
        }

        impl UsageProvider for AccountStub {
            fn definition(&self) -> ProviderDefinition {
                self.definition.clone()
            }
            fn has_local_credentials(&self) -> bool {
                true
            }
            fn refresh(
                &self,
            ) -> Result<crate::models::ProviderSnapshot, crate::providers::ProviderError>
            {
                unreachable!()
            }
            fn account_identity(&self) -> Option<&str> {
                self.identity
            }
            fn supports_connection_configuration(&self) -> bool {
                self.connection_configured
            }
        }

        let registry = ProviderRegistry::new(vec![
            Arc::new(AccountStub {
                definition: crate::providers::claude::definition(),
                identity: Some("claude-acct"),
                connection_configured: false,
            }),
            Arc::new(AccountStub {
                definition: crate::providers::codex::definition(),
                identity: None,
                connection_configured: false,
            }),
            Arc::new(AccountStub {
                definition: crate::providers::sub2api::test_definition("sub2api"),
                identity: Some("sub2api"),
                connection_configured: true,
            }),
        ])
        .unwrap();

        assert_eq!(
            registry.launch_accounts(),
            vec![("claude".to_owned(), "claude-acct".to_owned())]
        );
    }
}
