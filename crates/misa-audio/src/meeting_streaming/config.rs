use std::{env, str::FromStr};

use serde::{Deserialize, Serialize};

const SELECTED_ENGINE_MODEL_LABEL: &str = "selected transcription engine";

/// Live transcription provider for meeting-only streaming.
///
/// This is intentionally separate from the 24/7 background transcription
/// engine. The continuous recorder still writes durable audio chunks; this
/// provider only handles the temporary low-latency meeting overlay.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MeetingStreamingProvider {
    Disabled,
    SelectedEngine,
}

impl MeetingStreamingProvider {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Disabled => "disabled",
            Self::SelectedEngine => "selected-engine",
        }
    }

    pub fn supports_live_transcription(&self) -> bool {
        !matches!(self, Self::Disabled)
    }
}

/// Configuration for meeting-only live streaming.
///
/// `enabled` controls the lifecycle coordinator. A disabled provider still lets
/// the coordinator emit clean session state without transcribing live audio.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct MeetingStreamingConfig {
    pub enabled: bool,
    pub provider: MeetingStreamingProvider,
    pub model: Option<String>,
    pub local_speaker_name: Option<String>,
    pub persist_finals: bool,
}

impl Default for MeetingStreamingConfig {
    fn default() -> Self {
        let provider = env::var("MISA_MEETING_STREAMING_PROVIDER")
            .ok()
            .as_deref()
            .and_then(|value| MeetingStreamingProvider::from_str(value).ok())
            .unwrap_or(MeetingStreamingProvider::SelectedEngine);

        Self {
            enabled: true,
            provider,
            model: Some(SELECTED_ENGINE_MODEL_LABEL.to_string()),
            local_speaker_name: env_non_empty("MISA_MEETING_LOCAL_SPEAKER_NAME"),
            persist_finals: true,
        }
    }
}

impl FromStr for MeetingStreamingProvider {
    type Err = ();

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.trim().to_ascii_lowercase().as_str() {
            "disabled" | "off" | "none" => Ok(Self::Disabled),
            "selected"
            | "selected-engine"
            | "selected_engine"
            | "current"
            | "current-engine"
            | "current_engine"
            | "transcription-engine"
            | "transcription_engine"
            | "local"
            | "local-engine"
            | "local_engine" => Ok(Self::SelectedEngine),
            "auto" => Err(()),
            _ => Err(()),
        }
    }
}

impl MeetingStreamingConfig {
    pub fn with_provider(mut self, provider: MeetingStreamingProvider) -> Self {
        self.provider = provider;
        if self.provider == MeetingStreamingProvider::SelectedEngine {
            self.model = Some(SELECTED_ENGINE_MODEL_LABEL.to_string());
        }
        self
    }

    pub fn from_settings(
        enabled: bool,
        provider: &str,
        local_speaker_name: Option<String>,
    ) -> Self {
        let provider = MeetingStreamingProvider::from_str(provider)
            .unwrap_or(MeetingStreamingProvider::SelectedEngine);
        Self {
            enabled,
            provider,
            local_speaker_name: local_speaker_name.and_then(|name| non_empty_trimmed(&name)),
            ..Self::default()
        }
    }
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn non_empty_trimmed(value: &str) -> Option<String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selected_engine_is_the_default_provider() {
        let config = MeetingStreamingConfig::from_settings(true, "", None);

        assert_eq!(config.provider, MeetingStreamingProvider::SelectedEngine);
        assert_eq!(
            config.model.as_deref(),
            Some("selected transcription engine")
        );
    }

    #[test]
    fn selected_engine_accepts_local_aliases() {
        for alias in [
            "selected-engine",
            "selected_engine",
            "current-engine",
            "transcription-engine",
            "local",
        ] {
            assert_eq!(
                MeetingStreamingProvider::from_str(alias),
                Ok(MeetingStreamingProvider::SelectedEngine)
            );
        }
    }
}
