use misa_audio::audio_manager::builder::TranscriptionMode;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_audio::core::engine::AudioTranscriptionEngine;
use misa_audio::meeting_streaming::MeetingStreamingConfig;
use misa_audio::transcription::VocabularyEntry;
use misa_audio::vad::VadEngineEnum;
use misa_config::{ChannelConfig, DbConfig};
use misa_core::Language;
use misa_screen::PipelineMetrics;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use crate::vision_manager::VisionManagerConfig;

/// Unified recording configuration used by both the CLI binary and the Tauri embedded server.
/// Replaces the former `EmbeddedServerConfig` and eliminates duplicate field mapping.
#[derive(Clone, Debug)]
pub struct RecordingConfig {
    // Core recording
    pub audio_chunk_duration: u64, // seconds
    pub port: u16,
    pub data_dir: PathBuf,
    /// Settings from `<data dir>/config.toml`, checked at load: capture mode,
    /// retention limits, excluded apps and API port.
    pub user_config: misa_config::UserConfig,

    // Feature toggles
    pub disable_audio: bool,
    pub disable_vision: bool,
    /// Disable the timeline / rewind feature. Skips timeline-only backend work
    /// (hot frame cache warm-up + per-frame/audio buffering into the hot cache
    /// that only the timeline streaming endpoint consumes).
    pub disable_timeline: bool,
    /// Async text PII redaction: runs the background reconciliation
    /// worker over OCR / transcripts / accessibility / ui_events and
    /// overwrites the source columns with the redacted text. Off by
    /// default.
    pub async_pii_redaction: bool,
    /// Which PII classes the AI redaction workers rewrite. Canonical
    /// snake_case `SpanLabel` names; defaults to `["secret"]`, with
    /// `secret` always included. Mirrors the `piiRedactionLabels`
    /// setting; consumed when building the text + image worker
    /// policies.
    pub pii_redaction_labels: Vec<String>,
    /// Filter music-dominant audio before transcription using spectral analysis
    pub filter_music: bool,

    // Engines (typed, not strings)
    pub audio_transcription_engine: AudioTranscriptionEngine,
    pub transcription_mode: TranscriptionMode,
    pub meeting_streaming: MeetingStreamingConfig,

    // Devices & monitors
    pub audio_devices: Vec<String>,
    pub use_system_default_audio: bool,
    /// Experimental: use CoreAudio Process Tap for System Audio on macOS 14.4+.
    pub experimental_coreaudio_system_audio: bool,
    /// Experimental: request Windows WASAPI microphone AEC when supported.
    pub windows_input_aec_enabled: bool,
    /// Use Apple VoiceProcessingIO on the default macOS microphone when supported.
    pub macos_input_vpio_enabled: bool,
    pub monitor_ids: Vec<String>,
    pub use_all_monitors: bool,

    // Filters
    pub ignored_windows: Vec<String>,
    /// `ignored_windows` before config.toml's `excluded_apps` join it, so a
    /// changed app list can be applied again while misa runs.
    pub base_ignored_windows: Vec<String>,
    /// config.toml's `excluded_apps`, shared with the UI recorder so a
    /// change made while misa runs applies to the next input event.
    pub live_ignored: misa_a11y::LiveIgnoreList,
    pub included_windows: Vec<String>,
    pub ignored_urls: Vec<String>,
    /// Pause all screen capture when a DRM streaming app (Netflix, etc.) is focused.
    pub pause_on_drm_content: bool,
    /// Skip persisting clipboard rows/content in the UI recorder. Clipboard
    /// operations can still wake event-driven capture when clipboard-triggered
    /// capture is enabled.
    pub disable_clipboard_capture: bool,
    /// Skip persisting keyboard / typed-text rows in the UI recorder
    /// (`UiRecorderConfig::record_keyboard_events`). Keyboard events still
    /// wake event-driven capture, and the a11y tree + OCR still capture on-screen text. See
    /// `RecordingSettings.disable_keyboard_capture`.
    pub disable_keyboard_capture: bool,
    pub languages: Vec<Language>,

    // Speaker identification
    /// User's display name for calendar-assisted speaker ID.
    pub user_name: Option<String>,

    // Video
    /// Video quality preset controlling JPEG quality during frame extraction.
    /// Values: "low", "balanced", "high", "max". Default: "balanced".
    pub video_quality: String,

    // Misc
    pub use_chinese_mirror: bool,

    /// Custom vocabulary for transcription biasing and word replacement.
    pub vocabulary: Vec<VocabularyEntry>,

    /// Persisted power mode preference ("auto", "performance", "battery_saver").
    /// Restored from settings on startup so the user's choice survives app restarts.
    pub power_mode: Option<String>,

    /// Database configuration (pool sizes, mmap, cache) derived from device tier.
    pub db_config: DbConfig,

    /// Audio channel capacities derived from device tier.
    pub channel_config: ChannelConfig,

    /// Enable work-hours schedule (when false, records 24/7 as usual).
    pub schedule_enabled: bool,

    /// Per-day schedule rules (only used when schedule_enabled is true).
    pub schedule_rules: Vec<misa_config::ScheduleRule>,

    /// Maximum width for stored snapshots (0 = no limit). Default: 1920.
    pub max_snapshot_width: u32,

    /// Skip the background JPEG->MP4 snapshot compaction worker.
    /// See `RecordingSettings.disable_snapshot_compaction` for details.
    pub disable_snapshot_compaction: bool,

    /// Skip the v2 meeting detector watcher.
    /// See `RecordingSettings.disable_meeting_detector` for details.
    pub disable_meeting_detector: bool,

    /// Apps / meeting services excluded from meeting detection.
    /// See `RecordingSettings.ignored_meeting_apps` for matching semantics.
    pub ignored_meeting_apps: Vec<String>,

    /// overrides for event-driven capture parameters.
    /// None = follow active PowerProfile.
    pub visual_check_interval_ms: Option<u64>,
    pub visual_change_threshold: Option<f64>,
    pub min_capture_interval_ms: Option<u64>,
    /// Legacy key-trigger override. Recording sessions keep keyboard-triggered
    /// capture on; raw key/text DB rows are controlled separately by
    /// `disable_keyboard_capture`.
    pub capture_on_keystroke: Option<bool>,
    /// Override `EventDrivenCaptureConfig::capture_on_clipboard`.
    /// None = engine default (true). See `RecordingSettings.capture_on_clipboard`.
    pub capture_on_clipboard: Option<bool>,
    /// Override `UiRecorderConfig::capture_scroll`.
    /// None = engine default (false). See `RecordingSettings.capture_scroll`.
    pub capture_scroll: Option<bool>,

    /// Prioritize input latency over a11y event completeness.
    /// See `RecordingSettings.prioritize_input_latency` for details.
    pub prioritize_input_latency: bool,
    /// A11y extraction thread priority ("normal"/"below_normal"/"lowest"/"idle").
    pub extraction_thread_priority: String,
    /// Skip UIA tree captures within this many ms after the most recent input.
    pub pause_extraction_on_input_ms: u64,

    /// When true, create a keychain encryption key if one doesn't exist.
    /// Without this, the CLI only uses an existing key (created by the desktop app).
    pub encrypt_secrets: bool,
}

impl RecordingConfig {
    /// Build a `RecordingConfig` from the shared `RecordingSettings` type.
    ///
    /// This is the **single conversion point** from the flat, serde-friendly
    /// `RecordingSettings` (strings, sentinels) to the typed engine config
    /// (enums, `Option`, `PathBuf`).
    ///
    /// `audio_engine_override`: if provided, overrides `settings.audio_transcription_engine`.
    pub fn from_settings(
        settings: &misa_config::RecordingSettings,
        data_dir: std::path::PathBuf,
        audio_engine_override: Option<&str>,
    ) -> Self {
        let engine_str = audio_engine_override.unwrap_or(&settings.audio_transcription_engine);

        // Sync the record_while_locked preference to the shared atomic flag
        // so the audio recording loop can read it without holding a config reference.
        misa_config::set_record_while_locked(settings.record_while_locked);

        let mut config = Self {
            audio_chunk_duration: settings.audio_chunk_duration.max(0) as u64,
            port: settings.port,
            data_dir,
            user_config: misa_config::UserConfig::default(),
            disable_audio: settings.disable_audio,
            disable_vision: settings.disable_vision,
            disable_timeline: settings.disable_timeline,
            async_pii_redaction: settings.async_pii_redaction,
            pii_redaction_labels: settings.pii_redaction_labels.clone(),
            filter_music: settings.filter_music,
            audio_transcription_engine: engine_str
                .parse()
                .unwrap_or(AudioTranscriptionEngine::WhisperLargeV3Turbo),
            transcription_mode: match settings.transcription_mode.as_str() {
                "smart" | "batch" => TranscriptionMode::Batch,
                _ => TranscriptionMode::Realtime,
            },
            meeting_streaming: MeetingStreamingConfig::from_settings(
                settings.meeting_live_transcription_enabled,
                &settings.meeting_live_transcription_provider,
                settings.effective_user_name().map(str::to_string),
            ),
            audio_devices: settings.audio_devices.clone(),
            use_system_default_audio: settings.use_system_default_audio,
            experimental_coreaudio_system_audio: settings.experimental_coreaudio_system_audio,
            windows_input_aec_enabled: settings.windows_input_aec_enabled,
            macos_input_vpio_enabled: settings.macos_input_vpio_enabled,
            monitor_ids: settings.monitor_ids.clone(),
            use_all_monitors: settings.use_all_monitors,
            ignored_windows: settings.ignored_windows.clone(),
            base_ignored_windows: Vec::new(),
            live_ignored: misa_a11y::LiveIgnoreList::default(),
            included_windows: settings.included_windows.clone(),
            ignored_urls: settings.ignored_urls.clone(),
            pause_on_drm_content: settings.pause_on_drm_content,
            disable_clipboard_capture: settings.disable_clipboard_capture,
            disable_keyboard_capture: settings.disable_keyboard_capture,
            languages: settings
                .languages
                .iter()
                .filter(|s| s.as_str() != "default")
                .filter_map(|s| s.parse().ok())
                .collect(),
            user_name: settings.user_name.clone(),
            video_quality: settings.video_quality.clone(),
            use_chinese_mirror: settings.use_chinese_mirror,
            vocabulary: settings
                .vocabulary
                .iter()
                .map(|v| VocabularyEntry {
                    word: v.word.clone(),
                    replacement: v.replace_with.clone(),
                })
                .collect(),
            power_mode: settings.power_mode.clone(),
            db_config: settings
                .device_tier
                .as_deref()
                .and_then(misa_config::DeviceTier::from_str_loose)
                .map(DbConfig::for_tier)
                .unwrap_or_default(),
            channel_config: settings
                .device_tier
                .as_deref()
                .and_then(misa_config::DeviceTier::from_str_loose)
                .map(ChannelConfig::for_tier)
                .unwrap_or_default(),
            schedule_enabled: settings.schedule_enabled,
            schedule_rules: settings.schedule_rules.clone(),
            max_snapshot_width: settings.max_snapshot_width,
            disable_snapshot_compaction: settings.disable_snapshot_compaction,
            disable_meeting_detector: settings.disable_meeting_detector,
            ignored_meeting_apps: settings.ignored_meeting_apps.clone(),
            visual_check_interval_ms: settings.visual_check_interval_ms,
            visual_change_threshold: settings.visual_change_threshold,
            min_capture_interval_ms: settings.min_capture_interval_ms,
            capture_on_keystroke: settings.capture_on_keystroke,
            capture_on_clipboard: settings.capture_on_clipboard,
            capture_scroll: settings.capture_scroll,
            prioritize_input_latency: settings.prioritize_input_latency,
            extraction_thread_priority: settings.extraction_thread_priority.clone(),
            pause_extraction_on_input_ms: settings.pause_extraction_on_input_ms,
            encrypt_secrets: false, // desktop app handles keychain via Tauri commands
        };
        // Misa never records its own timeline window. This is not part of the
        // user's list, so config.toml cannot remove it.
        config.ignored_windows.push(format!("{}::", misa_core::TIMELINE_APP_NAME));
        config.base_ignored_windows = config.ignored_windows.clone();
        // Password managers are excluded even before config.toml is read.
        config.apply_user_config(misa_config::UserConfig::default(), true);
        config
    }

    /// Apply `config.toml`. Its `excluded_apps` join `ignored_windows`, so
    /// every capture path (screenshots, accessibility text, UI events) skips
    /// those apps. `api_port` applies unless `--port` was given.
    pub fn apply_user_config(&mut self, user: misa_config::UserConfig, port_from_cli: bool) {
        let unrecorded = user.unrecorded_apps();
        self.ignored_windows = ignored_windows_with(&self.base_ignored_windows, &unrecorded);
        self.live_ignored.set(&unrecorded);
        if let (Some(port), false) = (user.api_port, port_from_cli) {
            self.port = port;
        }
        self.user_config = user;
    }

    /// Build a `UiRecorderConfig` from this recording config.
    pub fn to_ui_recorder_config(&self) -> crate::ui_recorder::UiRecorderConfig {
        let defaults = crate::ui_recorder::UiRecorderConfig::default();
        let capture_on_clipboard = self
            .capture_on_clipboard
            .unwrap_or(defaults.capture_on_clipboard);
        crate::ui_recorder::UiRecorderConfig {
            enabled: true,
            enable_tree_walker: true,
            record_input_events: true,
            // The excluded apps travel in `live_ignored`, so removing one
            // while misa runs lets its events through again.
            excluded_windows: self.base_ignored_windows.clone(),
            ignored_windows: self.base_ignored_windows.clone(),
            live_ignored: self.live_ignored.clone(),
            included_windows: self.included_windows.clone(),
            capture_clipboard: !self.disable_clipboard_capture || capture_on_clipboard,
            capture_clipboard_content: !self.disable_clipboard_capture,
            // Keyboard events always reach the recorder so they can wake
            // event-driven capture. Persisting text/key rows remains the
            // privacy-sensitive opt-in controlled by disable_keyboard_capture.
            capture_text: !self.disable_keyboard_capture,
            capture_keystrokes: true,
            record_keyboard_events: !self.disable_keyboard_capture,
            record_clipboard_events: !self.disable_clipboard_capture,
            // Event-driven capture relies on same-app title changes reaching
            // the trigger mapper. The lower-level a11y default keeps this off
            // for libraries, but recording sessions need it on.
            capture_window_focus: true,
            // Input-latency tuning. `extraction_thread_priority` is parsed from its
            // string form; an unrecognized value falls back to the enum default.
            prioritize_input_latency: self.prioritize_input_latency,
            extraction_thread_priority: self.extraction_thread_priority.parse().unwrap_or_default(),
            pause_extraction_on_input_ms: self.pause_extraction_on_input_ms,
            capture_on_keystroke: true,
            capture_on_clipboard,
            capture_scroll: self.capture_scroll.unwrap_or(defaults.capture_scroll),
            ..defaults
        }
    }

    /// Languages calls are written in: `--language`, else the config file.
    fn call_languages(&self) -> Vec<Language> {
        if self.languages.is_empty() {
            self.user_config.speech_languages()
        } else {
            self.languages.clone()
        }
    }

    /// Build an `AudioManagerBuilder` pre-configured from this config.
    /// The caller can chain additional builder methods (e.g. `.realtime()`, `.meeting_detector()`)
    /// before calling `.build(db)`.
    pub fn to_audio_manager_builder(
        &self,
        output_path: PathBuf,
        audio_devices: Vec<String>,
    ) -> AudioManagerBuilder {
        AudioManagerBuilder::new()
            .is_disabled(self.disable_audio)
            .audio_chunk_duration(Duration::from_secs(self.audio_chunk_duration))
            .vad_engine(VadEngineEnum::Silero)
            .languages(self.call_languages())
            .transcription_engine(self.audio_transcription_engine.clone())
            .enabled_devices(audio_devices)
            .use_system_default_audio(self.use_system_default_audio)
            .experimental_coreaudio_system_audio(self.experimental_coreaudio_system_audio)
            .windows_input_aec_enabled(self.windows_input_aec_enabled)
            .macos_input_vpio_enabled(self.macos_input_vpio_enabled)
            .output_path(output_path)
            .filter_music(self.filter_music)
            .transcription_mode(self.transcription_mode.clone())
            .meeting_streaming(self.meeting_streaming.clone())
            .vocabulary(self.vocabulary.clone())
            .channel_config(self.channel_config.clone())
    }

    /// Build a `VisionManagerConfig` from this config.
    pub fn to_vision_manager_config(
        &self,
        output_path: String,
        vision_metrics: Arc<PipelineMetrics>,
    ) -> VisionManagerConfig {
        VisionManagerConfig {
            output_path,
            ignored_windows: self.ignored_windows.clone(),
            base_ignored_windows: self.base_ignored_windows.clone(),
            included_windows: self.included_windows.clone(),
            ignored_urls: self.ignored_urls.clone(),
            vision_metrics,
            monitor_ids: self.monitor_ids.clone(),
            use_all_monitors: self.use_all_monitors,
            pause_on_drm_content: self.pause_on_drm_content,
            languages: self.languages.clone(),
            video_quality: self.video_quality.clone(),
            continuous_interval_ms: self.user_config.continuous_interval_ms(),
            visual_check_interval_ms: self.visual_check_interval_ms,
            visual_change_threshold: self.visual_change_threshold,
            min_capture_interval_ms: self.min_capture_interval_ms,
            capture_on_keystroke: Some(true),
            capture_on_clipboard: self.capture_on_clipboard,
        }
    }
}

/// `base` followed by each excluded app it does not already hold.
pub fn ignored_windows_with(base: &[String], excluded_apps: &[String]) -> Vec<String> {
    let mut ignored = base.to_vec();
    for app in excluded_apps {
        if !ignored.iter().any(|w| w.eq_ignore_ascii_case(app)) {
            ignored.push(app.clone());
        }
    }
    ignored
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The user's ignored windows, then what is always left out.
    fn with_always_ignored(ignored: &[String]) -> Vec<String> {
        let mut all = ignored.to_vec();
        all.push("Misa Timeline::".to_string());
        all.extend(misa_config::DEFAULT_EXCLUDED_APPS.iter().map(|a| a.to_string()));
        all
    }

    fn build(s: &misa_config::RecordingSettings) -> RecordingConfig {
        RecordingConfig::from_settings(s, std::path::PathBuf::from("/tmp/sp_test"), None)
    }

    #[test]
    fn excluded_apps_reach_every_capture_gate() {
        use misa_core::window_pattern::{matches_any, WindowPattern};
        let mut config = build(&misa_config::RecordingSettings::default());
        let user = misa_config::parse_user_config("excluded_apps = [\"Signal\"]").unwrap();
        config.apply_user_config(user, false);

        let vision = config.to_vision_manager_config(
            "out".to_string(),
            std::sync::Arc::new(PipelineMetrics::new()),
        );
        let ui = config.to_ui_recorder_config();
        // The screen capture gate uses the vision list (lowercased app, window).
        let screen = WindowPattern::parse_list(&vision.ignored_windows);
        let ui_events = WindowPattern::parse_list(&ui.excluded_windows);
        for app in ["1password", "bitwarden", "keychain access", "keepassxc", "signal", "misa timeline"] {
            assert!(matches_any(&screen, app, "any window"), "{app} not excluded");
            assert!(
                matches_any(&ui_events, app, "") || ui.live_ignored.matches(app, ""),
                "{app} not excluded from UI events"
            );
        }
        assert!(!matches_any(&screen, "safari", "news"));
        // A page about the timeline is not the timeline.
        assert!(!matches_any(&screen, "safari", "misa timeline"));
    }

    #[test]
    fn an_app_set_not_to_record_reaches_every_capture_gate() {
        use misa_core::window_pattern::{matches_any, WindowPattern};
        let mut config = build(&misa_config::RecordingSettings::default());
        let user = misa_config::parse_user_config("[apps.\"Zoom\"]\nrecord = false\n[apps.\"Slack\"]\npictures = false").unwrap();
        config.apply_user_config(user, false);
        let vision = config.to_vision_manager_config("out".to_string(), std::sync::Arc::new(PipelineMetrics::new()));
        let ui = config.to_ui_recorder_config();
        let screen = WindowPattern::parse_list(&vision.ignored_windows);
        assert!(matches_any(&screen, "zoom", "any window"), "zoom still captured");
        assert!(ui.live_ignored.matches("zoom", ""), "zoom still in UI events");
        assert!(!matches_any(&screen, "slack", "any window"), "a pictures rule must not stop recording");
        assert!(matches_any(&screen, "1password", "any window"));
    }

    #[test]
    fn configured_languages_apply_unless_given_on_the_command_line() {
        let user = misa_config::parse_user_config(
            "transcript_language = \"spoken\"\nspoken_languages = [\"english\", \"hindi\"]",
        )
        .unwrap();
        let mut from_file = build(&misa_config::RecordingSettings::default());
        from_file.apply_user_config(user.clone(), false);
        assert_eq!(from_file.call_languages(), [Language::English, Language::Hindi]);
        let mut from_cli = build(&misa_config::RecordingSettings {
            languages: vec!["de".to_string()],
            ..Default::default()
        });
        from_cli.apply_user_config(user, false);
        assert_eq!(from_cli.call_languages(), [Language::German]);
    }

    #[test]
    fn config_port_applies_unless_given_on_the_command_line() {
        let user = misa_config::parse_user_config("api_port = 4040").unwrap();
        let mut from_file = build(&misa_config::RecordingSettings::default());
        from_file.apply_user_config(user.clone(), false);
        assert_eq!(from_file.port, 4040);
        let mut from_cli = build(&misa_config::RecordingSettings {
            port: 5050,
            ..Default::default()
        });
        from_cli.apply_user_config(user, true);
        assert_eq!(from_cli.port, 5050);
    }

    #[test]
    fn privacy_capture_toggles_flow_to_ui_recorder_config() {
        let settings = misa_config::RecordingSettings {
            disable_clipboard_capture: true,
            disable_keyboard_capture: true,
            ignored_windows: vec!["Secret Notes".to_string(), "Password Manager".to_string()],
            included_windows: vec!["Work Browser".to_string()],
            capture_on_keystroke: Some(true),
            capture_on_clipboard: Some(false),
            capture_scroll: Some(true),
            prioritize_input_latency: true,
            extraction_thread_priority: "lowest".to_string(),
            pause_extraction_on_input_ms: 400,
            ..Default::default()
        };

        let ui = build(&settings).to_ui_recorder_config();

        assert!(!ui.capture_clipboard);
        assert!(!ui.capture_clipboard_content);
        assert!(!ui.capture_text);
        assert!(ui.capture_keystrokes);
        assert!(!ui.record_keyboard_events);
        assert!(!ui.record_clipboard_events);
        assert!(ui.capture_window_focus);
        // The fixed lists hold everything but the excluded apps, which the
        // live list carries.
        let fixed: Vec<String> = with_always_ignored(&settings.ignored_windows)
            .into_iter()
            .filter(|w| !misa_config::DEFAULT_EXCLUDED_APPS.contains(&w.as_str()))
            .collect();
        assert_eq!(ui.ignored_windows, fixed);
        assert_eq!(ui.excluded_windows, fixed);
        for app in misa_config::DEFAULT_EXCLUDED_APPS {
            assert!(ui.live_ignored.matches(&app.to_lowercase(), ""), "{app} not excluded from UI events");
        }
        assert_eq!(ui.included_windows, settings.included_windows);
        assert!(ui.capture_on_keystroke);
        assert!(!ui.capture_on_clipboard);
        assert!(ui.capture_scroll);
        assert!(ui.prioritize_input_latency);
        assert_eq!(
            ui.extraction_thread_priority,
            misa_a11y::ExtractionThreadPriority::Lowest
        );
        assert_eq!(ui.pause_extraction_on_input_ms, 400);
    }

    #[test]
    fn clipboard_trigger_can_run_without_clipboard_db_rows() {
        let settings = misa_config::RecordingSettings {
            disable_clipboard_capture: true,
            capture_on_clipboard: Some(true),
            ..Default::default()
        };

        let ui = build(&settings).to_ui_recorder_config();

        assert!(ui.capture_clipboard);
        assert!(ui.capture_on_clipboard);
        assert!(!ui.capture_clipboard_content);
        assert!(!ui.record_clipboard_events);
    }

    #[test]
    fn keyboard_capture_opt_in_enables_text_and_key_rows() {
        let settings = misa_config::RecordingSettings {
            disable_keyboard_capture: false,
            capture_on_keystroke: Some(true),
            ..Default::default()
        };

        let ui = build(&settings).to_ui_recorder_config();

        assert!(ui.capture_text);
        assert!(ui.capture_keystrokes);
        assert!(ui.record_keyboard_events);
        assert!(ui.capture_on_keystroke);
    }

    #[test]
    fn vision_filters_and_capture_triggers_flow_to_vision_manager_config() {
        let settings = misa_config::RecordingSettings {
            ignored_windows: vec!["Streaming App".to_string()],
            included_windows: vec!["Editor".to_string()],
            ignored_urls: vec!["https://private.example".to_string()],
            pause_on_drm_content: true,
            monitor_ids: vec!["MONITOR-1".to_string()],
            use_all_monitors: false,
            video_quality: "high".to_string(),
            visual_check_interval_ms: Some(350),
            visual_change_threshold: Some(0.18),
            min_capture_interval_ms: Some(120),
            capture_on_keystroke: Some(true),
            capture_on_clipboard: Some(true),
            ..Default::default()
        };

        let config = build(&settings);
        let vision = config.to_vision_manager_config(
            "capture-output".to_string(),
            std::sync::Arc::new(PipelineMetrics::new()),
        );

        assert_eq!(config.ignored_urls, settings.ignored_urls);
        assert_eq!(vision.output_path, "capture-output");
        assert_eq!(vision.ignored_windows, with_always_ignored(&settings.ignored_windows));
        assert_eq!(vision.included_windows, settings.included_windows);
        assert_eq!(vision.monitor_ids, settings.monitor_ids);
        assert!(!vision.use_all_monitors);
        assert!(vision.pause_on_drm_content);
        assert_eq!(vision.video_quality, "high");
        assert_eq!(vision.continuous_interval_ms, None);
        assert_eq!(vision.visual_check_interval_ms, Some(350));
        assert_eq!(vision.visual_change_threshold, Some(0.18));
        assert_eq!(vision.min_capture_interval_ms, Some(120));
        assert_eq!(vision.capture_on_keystroke, Some(true));
        assert_eq!(vision.capture_on_clipboard, Some(true));
    }
}
