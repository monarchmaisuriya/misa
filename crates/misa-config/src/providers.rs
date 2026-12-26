//! Dictation destinations. Permission is tied to a specific service.
use serde::{Deserialize, Serialize};

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Provider {
    pub service: Service,
    pub consent: Option<Service>,
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    #[default]
    Ollama,
    Apple,
    OpenAI,
    Groq,
    Anthropic,
    OpenRouter,
    Cerebras,
    Zai,
    Bedrock,
    Custom,
}

impl crate::dictation::DictationPreferences {
    /// An old model name and sharing grant cannot follow a service change.
    pub fn select_provider(&mut self, service: Service) {
        self.provider = Provider { service, consent: None };
        self.post_model.clear();
        self.rewrite.allowed_base = None;
        self.rewrite.use_key = false;
        if service == Service::Apple { self.post_model.push_str("system"); }
    }
}

#[derive(Default, Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Rewrite {
    pub shortcut: String,
    pub prompts: std::collections::BTreeMap<String, String>,
    pub base: String,
    pub allowed_base: Option<String>,
    pub use_key: bool,
}

/// Bound credentials and permission to the complete API prefix, including the path.
pub fn custom_base(value: &str) -> Result<String, String> {
    let invalid = "Use an HTTPS API base such as https://example.org/v1, without credentials, query or fragment.";
    if value.len() > 1024 || !value.is_ascii() || value.chars().any(|c| c.is_ascii_control()
        || c.is_whitespace() || matches!(c, '@' | '%' | '\\' | '#' | '?'))
        || value.split('/').any(|part| matches!(part, "." | ".."))
        || !(value.starts_with("https://") || value.starts_with("http://"))
    {
        return Err(invalid.into());
    }
    let url = url::Url::parse(value).map_err(|_| invalid)?;
    let loopback = matches!(url.host_str(), Some("127.0.0.1" | "[::1]"));
    if url.scheme() == "http" && !loopback {
        return Err("HTTP is limited to 127.0.0.1 or [::1]. Use HTTPS for other hosts.".into());
    }
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some()
        || url.as_str().trim_end_matches('/') != value.trim_end_matches('/')
    {
        return Err(invalid.into());
    }
    Ok(url.as_str().trim_end_matches('/').into())
}

impl crate::dictation::DictationPreferences {
    pub fn rewrite_key(&self) -> Result<Option<misa_writing::keys::KeyCombo>, String> {
        if self.rewrite.shortcut.trim().is_empty() { return Ok(None); }
        let key = crate::DictationKey::parse(&self.rewrite.shortcut)?;
        if key.0.is_none() { return Err("Clear the rewrite shortcut to rewrite every dictation.".into()); }
        if self.post_model.trim().is_empty() { return Err("Choose a model for the rewriting shortcut.".into()); }
        Ok(key.0)
    }

    pub fn set_rewrite_shortcut(&mut self, shortcut: &str) {
        let shortcut = shortcut.trim();
        // Expanding from one shortcut to all dictations needs fresh permission.
        if shortcut.is_empty() && !self.rewrite.shortcut.is_empty() {
            self.provider.consent = None;
            self.rewrite.allowed_base = None;
        }
        self.rewrite.shortcut = shortcut.into();
    }

    pub fn should_rewrite(&self, pressed: bool) -> Result<bool, String> {
        match (self.rewrite_key()?.is_some(), pressed) {
            (false, true) => Err("Rewriting shortcut is no longer enabled.".into()),
            (true, false) => Ok(false),
            _ if self.post_model.is_empty() => Ok(false),
            _ => self.validate_provider().map(|_| true),
        }
    }

    pub fn save_prompt(&mut self, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() || name.len() > 100 || self.post_prompt.trim().is_empty() {
            return Err("Enter instructions and a short prompt name.".into());
        }
        if self.rewrite.prompts.keys().any(|key| key.eq_ignore_ascii_case(name)) {
            return Err("A prompt with this name already exists. Choose a different name.".into());
        }
        self.rewrite.prompts.insert(name.into(), self.post_prompt.clone());
        Ok(())
    }

    pub fn allow_provider(&mut self) -> Result<(), String> {
        self.rewrite.allowed_base = if self.provider.service == Service::Custom {
            Some(custom_base(&self.rewrite.base)?)
        } else { None };
        self.provider.consent = Some(self.provider.service);
        Ok(())
    }

    pub fn validate_provider(&self) -> Result<(), String> {
        self.provider.validate()?;
        if self.provider.service == Service::Custom {
            let base = custom_base(&self.rewrite.base)?;
            if self.rewrite.allowed_base.as_ref() != Some(&base) {
                return Err("Allow sharing with the selected server before continuing.".into());
            }
            if self.rewrite.use_key && !base.starts_with("https://") {
                return Err("API keys require HTTPS. Disable the key to use a local HTTP server.".into());
            }
        }
        Ok(())
    }

    pub fn key_account(&self) -> Result<Option<String>, String> {
        Ok(match self.provider.service {
            Service::Ollama | Service::Apple => None,
            Service::Custom if !self.rewrite.use_key => None,
            Service::Custom => {
                let base = custom_base(&self.rewrite.base)?;
                if !base.starts_with("https://") { return Err("API keys require HTTPS.".into()); }
                Some(format!("Custom {base}"))
            }
            service => Some(service.label().into()),
        })
    }

    pub fn endpoint(&self, models: bool) -> Result<String, String> {
        self.validate_provider()?;
        let base = match self.provider.service {
            Service::Apple => return Err("Apple Intelligence has no network endpoint.".into()),
            Service::Ollama => return Ok(format!("http://127.0.0.1:11434/api/{}", if models { "tags" } else { "chat" })),
            Service::OpenAI => "https://api.openai.com/v1",
            Service::Groq => "https://api.groq.com/openai/v1",
            Service::OpenRouter => "https://openrouter.ai/api/v1",
            Service::Cerebras => "https://api.cerebras.ai/v1",
            Service::Zai => "https://api.z.ai/api/paas/v4",
            Service::Bedrock => "https://bedrock-mantle.us-east-1.api.aws/v1",
            Service::Anthropic => "https://api.anthropic.com/v1",
            Service::Custom => &custom_base(&self.rewrite.base)?,
        };
        let path = if models { "models" }
            else if self.provider.service == Service::Anthropic { "messages" }
            else { "chat/completions" };
        Ok(format!("{base}/{path}"))
    }
}

impl Provider {
    pub fn validate(&self) -> Result<(), String> {
        match (self.service, self.consent) {
            (Service::Ollama | Service::Apple, None) => Ok(()),
            (Service::Ollama | Service::Apple, Some(_)) => Err("Clear sharing permission for local rewriting.".into()),
            (service, Some(allowed)) if service == allowed => Ok(()),
            _ => Err("Allow sharing with this provider or choose Ollama to keep dictation local.".into()),
        }
    }
}

impl Service {
    pub const ALL: [Self; 10] = [
        Self::Ollama, Self::Apple, Self::OpenAI, Self::Groq, Self::Anthropic, Self::OpenRouter,
        Self::Cerebras, Self::Zai, Self::Bedrock, Self::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ollama => "Ollama (on this Mac)",
            Self::Apple => "Apple Intelligence (on this Mac)",
            Self::OpenAI => "OpenAI",
            Self::Groq => "Groq",
            Self::Anthropic => "Anthropic",
            Self::OpenRouter => "OpenRouter",
            Self::Cerebras => "Cerebras",
            Self::Zai => "Z.ai",
            Self::Custom => "Custom (OpenAI compatible)",
            Self::Bedrock => "Amazon Bedrock (us-east-1)",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_consent_only_allows_local_processing() {
        assert_eq!(Provider::default().service, Service::Ollama);
        Provider::default().validate().unwrap();
        assert!(Provider { service: Service::OpenAI, consent: None }.validate().is_err());
        Provider { service: Service::OpenAI, consent: Some(Service::OpenAI) }.validate().unwrap();
    }

    #[test]
    fn apple_uses_the_local_model_without_sharing_permission() {
        let mut draft = crate::dictation::DictationPreferences::default();
        draft.select_provider(Service::Apple);
        draft.provider.validate().unwrap();
        assert_eq!(draft.post_model, "system");
        assert!(draft.provider.consent.is_none());
        draft.select_provider(Service::Ollama);
        assert!(draft.post_model.is_empty());
    }

    #[test]
    fn changing_services_invalidates_consent() {
        assert!(Provider { service: Service::Groq, consent: Some(Service::OpenAI) }.validate().is_err());
    }
}

#[cfg(test)]
mod rewrite_tests {
    use super::*;
    use crate::dictation::DictationPreferences;

    #[test]
    fn custom_endpoints_are_safe_and_consent_cannot_move() {
        for bad in ["http://example.com/v1", "https://user:pass@example.com", "https://example.com?a=1",
                    "https://example.com#fragment", "file:///tmp", "http://localhost.evil", "https://example.com/../v1"] {
            assert!(custom_base(bad).is_err(), "{bad}");
        }
        let mut prefs = DictationPreferences::default();
        prefs.select_provider(Service::Custom);
        prefs.rewrite.base = "http://127.0.0.1:1234/v1/".into();
        prefs.allow_provider().unwrap();
        assert_eq!(prefs.endpoint(false).unwrap(), "http://127.0.0.1:1234/v1/chat/completions");
        assert_eq!(prefs.endpoint(true).unwrap(), "http://127.0.0.1:1234/v1/models");
        prefs.rewrite.use_key = true;
        assert!(prefs.validate_provider().is_err());
        prefs.rewrite.use_key = false;
        prefs.rewrite.base = "https://another.example/v1".into();
        assert!(prefs.validate_provider().is_err());
        prefs.allow_provider().unwrap();
        assert_eq!(prefs.key_account().unwrap(), None);
        prefs.rewrite.use_key = true;
        assert_eq!(prefs.key_account().unwrap().unwrap(), "Custom https://another.example/v1");
        prefs.select_provider(Service::Apple);
        assert!(prefs.rewrite.allowed_base.is_none());
    }

    #[test]
    fn clearing_the_shortcut_requires_consent_to_share_every_dictation() {
        let mut prefs = DictationPreferences::default();
        prefs.select_provider(Service::Groq);
        prefs.post_model = "model".into();
        prefs.set_rewrite_shortcut("Option+Shift+Space");
        prefs.allow_provider().unwrap();
        assert!(!prefs.should_rewrite(false).unwrap());
        prefs.set_rewrite_shortcut(" ");
        assert!(prefs.validate_provider().is_err());
        assert!(prefs.should_rewrite(false).is_err());
        prefs.allow_provider().unwrap();
        assert!(prefs.should_rewrite(false).unwrap());
    }

    #[test]
    fn named_prompts_and_shortcut_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = DictationPreferences::default();
        assert!(prefs.rewrite_key().unwrap().is_none());
        prefs.post_model = "local".into();
        assert!(prefs.should_rewrite(false).unwrap());
        assert!(prefs.should_rewrite(true).is_err());
        prefs.rewrite.shortcut = "Option+Shift+Space".into();
        assert!(prefs.should_rewrite(true).unwrap());
        assert!(!prefs.should_rewrite(false).unwrap());
        prefs.save_prompt("Notes").unwrap();
        assert!(prefs.save_prompt("notes").is_err());
        prefs.save(dir.path()).unwrap();
        assert_eq!(prefs, DictationPreferences::load(dir.path()).unwrap());
        assert!(prefs.rewrite_key().unwrap().is_some());
        prefs.rewrite.shortcut = "A".into();
        assert!(prefs.save(dir.path()).is_err());
    }
}
