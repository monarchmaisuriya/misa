use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::env;

const DISTINCT_ID_ENV_VARS: &[&str] = &[
    "MISA_ANALYTICS_ID",
    "MISA_SUPPORT_ID",
    "MISA_TELEMETRY_ID",
];

const SUPPORT_ID_ENV_VARS: &[&str] = &["MISA_SUPPORT_ID", "MISA_TELEMETRY_ID"];
const CUSTOMER_ID_ENV_VARS: &[&str] = &[
    "MISA_CUSTOMER_ID",
    "MISA_ORG_ID",
    "MISA_TELEMETRY_CUSTOMER_ID",
];
const DEPLOYMENT_ID_ENV_VARS: &[&str] = &[
    "MISA_DEPLOYMENT_ID",
    "MISA_TELEMETRY_DEPLOYMENT_ID",
];
const EMBEDDER_ENV_VARS: &[&str] = &[
    "MISA_EMBEDDER",
    "MISA_HOST_APP",
    "MISA_TELEMETRY_HOST_APP",
];
const EMBEDDER_VERSION_ENV_VARS: &[&str] = &[
    "MISA_EMBEDDER_VERSION",
    "MISA_HOST_VERSION",
    "MISA_TELEMETRY_HOST_VERSION",
];
const DISTRIBUTION_ENV_VARS: &[&str] = &["MISA_DISTRIBUTION", "MISA_DIST"];

/// How this engine was launched: "desktop-app" (Tauri app), "cli" (npm/bunx),
/// or "source"/"source-dev" (built locally). The app and CLI set
/// `MISA_DISTRIBUTION` explicitly; without it we infer a source build
/// (debug = dev). Lets analytics split the free OSS engine WAU from the signed
/// app and paying users.
pub fn resolve_distribution() -> String {
    if let Some(value) = first_env(DISTRIBUTION_ENV_VARS) {
        return value;
    }
    if cfg!(debug_assertions) {
        "source-dev".to_string()
    } else {
        "source".to_string()
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TelemetryContext {
    pub support_id: Option<String>,
    pub customer_id: Option<String>,
    pub deployment_id: Option<String>,
    pub embedder: Option<String>,
    pub embedder_version: Option<String>,
}

impl TelemetryContext {
    pub fn from_env() -> Self {
        Self {
            support_id: first_env(SUPPORT_ID_ENV_VARS),
            customer_id: first_env(CUSTOMER_ID_ENV_VARS),
            deployment_id: first_env(DEPLOYMENT_ID_ENV_VARS),
            embedder: first_env(EMBEDDER_ENV_VARS),
            embedder_version: first_env(EMBEDDER_VERSION_ENV_VARS),
        }
    }

    pub fn distinct_id_from_env() -> Option<String> {
        first_env(DISTINCT_ID_ENV_VARS)
    }

    pub fn is_empty(&self) -> bool {
        self.pairs().is_empty()
    }

    pub fn pairs(&self) -> Vec<(&'static str, &str)> {
        let mut pairs = Vec::new();
        push_if_some(&mut pairs, "misa_support_id", &self.support_id);
        push_if_some(&mut pairs, "misa_customer_id", &self.customer_id);
        push_if_some(&mut pairs, "misa_deployment_id", &self.deployment_id);
        push_if_some(&mut pairs, "misa_embedder", &self.embedder);
        push_if_some(
            &mut pairs,
            "misa_embedder_version",
            &self.embedder_version,
        );
        pairs
    }

    pub fn to_json_map(&self) -> BTreeMap<String, Value> {
        self.pairs()
            .into_iter()
            .map(|(key, value)| (key.to_string(), json!(value)))
            .collect()
    }

    pub fn insert_posthog_properties(&self, properties: &mut Map<String, Value>) {
        // Distribution channel (desktop-app / cli / source) is ALWAYS tagged —
        // even with no enterprise context — so every engine event and person can
        // be split by how misa was installed (separates the free OSS engine
        // WAU from the signed app + paid users).
        let distribution = resolve_distribution();
        properties.insert(
            "misa_distribution".to_string(),
            json!(distribution.clone()),
        );

        let pairs = self.pairs();

        // Mirror onto $set so the PERSON is tagged (sticky, segmentable like
        // subscription_plan), including distribution and any enterprise context.
        let set = properties.entry("$set").or_insert_with(|| json!({}));
        if let Some(set_obj) = set.as_object_mut() {
            set_obj.insert("misa_distribution".to_string(), json!(distribution));
            for (key, value) in &pairs {
                set_obj.insert((*key).to_string(), json!(value));
            }
        }

        for (key, value) in &pairs {
            properties.insert((*key).to_string(), json!(value));
        }
    }
}

fn first_env(names: &[&str]) -> Option<String> {
    names.iter().find_map(|name| {
        env::var(name)
            .ok()
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
    })
}

fn push_if_some<'a>(
    pairs: &mut Vec<(&'static str, &'a str)>,
    key: &'static str,
    value: &'a Option<String>,
) {
    if let Some(value) = value.as_deref() {
        pairs.push((key, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    const ALL_ENV_VARS: &[&str] = &[
        "MISA_ANALYTICS_ID",
        "MISA_SUPPORT_ID",
        "MISA_TELEMETRY_ID",
        "MISA_CUSTOMER_ID",
        "MISA_ORG_ID",
        "MISA_TELEMETRY_CUSTOMER_ID",
        "MISA_DEPLOYMENT_ID",
        "MISA_TELEMETRY_DEPLOYMENT_ID",
        "MISA_EMBEDDER",
        "MISA_HOST_APP",
        "MISA_TELEMETRY_HOST_APP",
        "MISA_EMBEDDER_VERSION",
        "MISA_HOST_VERSION",
        "MISA_TELEMETRY_HOST_VERSION",
        "MISA_DISTRIBUTION",
        "MISA_DIST",
    ];

    fn with_env<T>(pairs: &[(&str, &str)], test: impl FnOnce() -> T) -> T {
        let _guard = ENV_LOCK.lock().unwrap();
        let previous: Vec<(&str, Option<String>)> = ALL_ENV_VARS
            .iter()
            .map(|name| (*name, env::var(name).ok()))
            .collect();

        for name in ALL_ENV_VARS {
            env::remove_var(name);
        }
        for (name, value) in pairs {
            env::set_var(name, value);
        }

        let result = test();

        for name in ALL_ENV_VARS {
            env::remove_var(name);
        }
        for (name, value) in previous {
            if let Some(value) = value {
                env::set_var(name, value);
            }
        }

        result
    }

    #[test]
    fn distinct_id_prefers_existing_analytics_id() {
        with_env(
            &[
                ("MISA_ANALYTICS_ID", "analytics-user"),
                ("MISA_SUPPORT_ID", "support-user"),
            ],
            || {
                assert_eq!(
                    TelemetryContext::distinct_id_from_env(),
                    Some("analytics-user".to_string())
                );
            },
        );
    }

    #[test]
    fn support_id_can_supply_standalone_distinct_id() {
        with_env(&[("MISA_SUPPORT_ID", "spcust_acme_123")], || {
            assert_eq!(
                TelemetryContext::distinct_id_from_env(),
                Some("spcust_acme_123".to_string())
            );
        });
    }

    #[test]
    fn posthog_properties_include_person_set_values() {
        with_env(
            &[
                ("MISA_SUPPORT_ID", "spcust_acme_123"),
                ("MISA_ORG_ID", "acme"),
                ("MISA_DEPLOYMENT_ID", "prod-fleet"),
                ("MISA_EMBEDDER", "acme-agent"),
            ],
            || {
                let context = TelemetryContext::from_env();
                let mut properties = Map::new();
                context.insert_posthog_properties(&mut properties);

                assert_eq!(
                    properties.get("misa_support_id"),
                    Some(&json!("spcust_acme_123"))
                );
                assert_eq!(
                    properties.get("misa_customer_id"),
                    Some(&json!("acme"))
                );
                assert_eq!(
                    properties.get("misa_deployment_id"),
                    Some(&json!("prod-fleet"))
                );

                let set = properties.get("$set").and_then(|value| value.as_object());
                assert_eq!(
                    set.and_then(|value| value.get("misa_embedder")),
                    Some(&json!("acme-agent"))
                );
            },
        );
    }

    #[test]
    fn distribution_prefers_env_then_falls_back_to_source() {
        with_env(&[("MISA_DISTRIBUTION", "desktop-app")], || {
            assert_eq!(resolve_distribution(), "desktop-app");
        });
        with_env(&[], || {
            // no launcher env -> inferred source build (dev under `cargo test`)
            assert!(resolve_distribution().starts_with("source"));
        });
    }

    #[test]
    fn distribution_always_tagged_even_without_context() {
        with_env(&[("MISA_DISTRIBUTION", "cli")], || {
            let context = TelemetryContext::from_env();
            assert!(context.is_empty(), "no enterprise context expected");

            let mut properties = Map::new();
            context.insert_posthog_properties(&mut properties);

            assert_eq!(
                properties.get("misa_distribution"),
                Some(&json!("cli"))
            );
            let set = properties.get("$set").and_then(|value| value.as_object());
            assert_eq!(
                set.and_then(|value| value.get("misa_distribution")),
                Some(&json!("cli"))
            );
        });
    }
}
