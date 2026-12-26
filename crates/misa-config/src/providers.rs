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
}

impl crate::dictation::DictationPreferences {
    /// An old model name and sharing grant cannot follow a service change.
    pub fn select_provider(&mut self, service: Service) {
        self.provider = Provider { service, consent: None };
        self.post_model.clear();
        if service == Service::Apple { self.post_model.push_str("system"); }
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
    pub const ALL: [Self; 9] = [
        Self::Ollama, Self::Apple, Self::OpenAI, Self::Groq, Self::Anthropic, Self::OpenRouter,
        Self::Cerebras, Self::Zai, Self::Bedrock,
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
