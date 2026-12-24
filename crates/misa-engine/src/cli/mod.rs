pub mod audio;
pub mod auth;
pub mod backup;
pub mod db;
pub mod doctor;
pub mod export;
pub mod install_skills;
pub mod key;
pub mod plugins_jobs;
pub mod search;
pub mod status;
mod store_file;
pub mod vision;

use clap::parser::ValueSource;
use clap::{ArgMatches, ValueEnum};
use clap::{Parser, Subcommand, ValueHint};
use misa_audio::{
    audio_manager::builder::TranscriptionMode,
    core::engine::AudioTranscriptionEngine as CoreAudioTranscriptionEngine,
};
use misa_core::Language;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, ValueEnum, PartialEq)]
pub enum CliAudioTranscriptionEngine {
    #[clap(name = "whisper-tiny")]
    WhisperTiny,
    #[clap(name = "whisper-tiny-quantized")]
    WhisperTinyQuantized,
    #[clap(name = "whisper-large")]
    WhisperLargeV3,
    #[clap(name = "whisper-large-quantized")]
    WhisperLargeV3Quantized,
    #[clap(name = "whisper-large-v3-turbo")]
    WhisperLargeV3Turbo,
    #[clap(name = "whisper-large-v3-turbo-quantized")]
    WhisperLargeV3TurboQuantized,
    /// Disable transcription (audio capture only, no speech-to-text)
    #[clap(name = "disabled")]
    Disabled,
}

/// Default audio engine based on hardware tier.
///
/// - Low tier (≤8GB): WhisperTiny
/// - Mid/High tier: WhisperLargeV3TurboQuantized
fn default_audio_engine() -> CliAudioTranscriptionEngine {
    let tier = misa_config::detect_tier();
    if matches!(tier, misa_config::DeviceTier::Low) {
        CliAudioTranscriptionEngine::WhisperTiny
    } else {
        CliAudioTranscriptionEngine::WhisperLargeV3TurboQuantized
    }
}

fn cli_engine_to_str(engine: &CliAudioTranscriptionEngine) -> &'static str {
    match engine {
        CliAudioTranscriptionEngine::WhisperTiny => "whisper-tiny",
        CliAudioTranscriptionEngine::WhisperTinyQuantized => "whisper-tiny-quantized",
        CliAudioTranscriptionEngine::WhisperLargeV3 => "whisper-large",
        CliAudioTranscriptionEngine::WhisperLargeV3Quantized => "whisper-large-quantized",
        CliAudioTranscriptionEngine::WhisperLargeV3Turbo => "whisper-large-v3-turbo",
        CliAudioTranscriptionEngine::WhisperLargeV3TurboQuantized => {
            "whisper-large-v3-turbo-quantized"
        }
        CliAudioTranscriptionEngine::Disabled => "disabled",
    }
}

impl From<CliAudioTranscriptionEngine> for CoreAudioTranscriptionEngine {
    fn from(cli_engine: CliAudioTranscriptionEngine) -> Self {
        match cli_engine {
            CliAudioTranscriptionEngine::WhisperTiny => CoreAudioTranscriptionEngine::WhisperTiny,
            CliAudioTranscriptionEngine::WhisperTinyQuantized => {
                CoreAudioTranscriptionEngine::WhisperTinyQuantized
            }
            CliAudioTranscriptionEngine::WhisperLargeV3 => {
                CoreAudioTranscriptionEngine::WhisperLargeV3
            }
            CliAudioTranscriptionEngine::WhisperLargeV3Quantized => {
                CoreAudioTranscriptionEngine::WhisperLargeV3Quantized
            }
            CliAudioTranscriptionEngine::WhisperLargeV3Turbo => {
                CoreAudioTranscriptionEngine::WhisperLargeV3Turbo
            }
            CliAudioTranscriptionEngine::WhisperLargeV3TurboQuantized => {
                CoreAudioTranscriptionEngine::WhisperLargeV3TurboQuantized
            }
            CliAudioTranscriptionEngine::Disabled => CoreAudioTranscriptionEngine::Disabled,
        }
    }
}

#[derive(Clone, Debug, ValueEnum, PartialEq)]
pub enum CliTranscriptionMode {
    /// Transcribe immediately as audio is captured
    #[clap(name = "realtime")]
    Realtime,
    /// Accumulate longer audio batches for better transcription quality (default)
    #[clap(name = "batch", alias = "smart")]
    Batch,
}

impl From<CliTranscriptionMode> for TranscriptionMode {
    fn from(cli_mode: CliTranscriptionMode) -> Self {
        match cli_mode {
            CliTranscriptionMode::Realtime => TranscriptionMode::Realtime,
            CliTranscriptionMode::Batch => TranscriptionMode::Batch,
        }
    }
}

#[derive(Clone, Debug, ValueEnum, PartialEq)]
pub enum OutputFormat {
    Text,
    Json,
}

// =============================================================================
// Top-level CLI
// =============================================================================

#[derive(Parser)]
#[command(
    author,
    version,
    about = "Misa: power AI by everything you've seen, said or heard",
    long_about = None,
    name = "misa"
)]
pub struct Cli {
    #[command(subcommand)]
    pub command: Command,
}

// =============================================================================
// Commands
// =============================================================================

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
pub enum Command {
    /// Start recording screen, audio, and serve the API
    Record(RecordArgs),

    /// Show Misa status (running state, data stats)
    Status {
        /// Output format
        #[arg(long, default_value_t = false)]
        json: bool,
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
        /// Port to check for running server
        #[arg(short = 'p', long, default_value_t = misa_config::DEFAULT_API_PORT)]
        port: u16,
    },

    /// Search what Misa saw on screen and heard in calls (needs Misa running)
    Search(SearchArgs),

    /// List recorded moments in a time range (needs Misa running)
    Timeline(TimelineArgs),

    /// Serve search, timeline and get_note as read-only MCP tools over stdin/stdout
    Mcp(McpArgs),

    /// Install the Misa skill for Claude Code, Codex and OpenCode, or list or remove it
    InstallSkills(InstallSkillsArgs),

    /// Audio device management commands
    Audio {
        #[command(subcommand)]
        subcommand: AudioCommand,
    },

    /// Vision device management commands
    Vision {
        #[command(subcommand)]
        subcommand: VisionCommand,
    },

    /// Check system readiness (permissions, last capture, disk, folder modes, ffmpeg, ...)
    Doctor {
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
        /// API port to check. Default: `api_port` from config.toml, else 3131
        #[arg(short = 'p', long)]
        port: Option<u16>,
    },

    /// List Misa's plugins with their state (needs Misa running)
    Plugins {
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
        /// API port. Default: `api_port` from config.toml, else 3131
        #[arg(short = 'p', long)]
        port: Option<u16>,
    },

    /// List Misa's background jobs, newest first (needs Misa running)
    Jobs {
        /// Only jobs that ran out of retries
        #[arg(long)]
        failed: bool,
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
        /// API port. Default: `api_port` from config.toml, else 3131
        #[arg(short = 'p', long)]
        port: Option<u16>,
    },

    /// Manage local API authentication
    Auth {
        #[command(subcommand)]
        subcommand: AuthCommand,
    },

    /// Show or restore the key that encrypts Misa's data. Asks for Touch ID
    /// or the login password first.
    Key {
        #[command(subcommand)]
        subcommand: KeyCommand,
    },

    /// Database recovery + storage cleanup (corruption repair, free disk)
    Db {
        #[command(subcommand)]
        subcommand: DbCommand,
    },

    /// Database backup & maintenance (checkpoint WAL, export snapshot)
    Backup {
        #[command(subcommand)]
        subcommand: BackupCommand,
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
    },

    /// Export a recording to a single MP4 (screen frames + synced audio).
    /// Pass `--meeting-id` to export a meeting (start/end resolved for you),
    /// or `--start`/`--end` for an arbitrary time range. Reads
    /// `~/.misa/db.sqlite` directly — no daemon required.
    #[command(alias = "export-meeting")]
    Export(ExportArgs),
}

// =============================================================================
// Export args
// =============================================================================

/// Two entry points, one renderer: `--meeting-id` resolves a meeting's
/// start/end from the DB; `--start`/`--end` take an explicit wall-clock range.
/// Exactly one of the two must be supplied (they're mutually exclusive).
#[derive(Parser, Clone)]
pub struct ExportArgs {
    /// Meeting id to export — resolves the meeting's start/end automatically
    /// (see `misa search` or the app's meetings list). Mutually
    /// exclusive with `--start`/`--end`.
    #[arg(long, alias = "id", conflicts_with_all = ["start", "end"])]
    pub meeting_id: Option<i64>,

    /// Start of the time range. Accepts ISO 8601 (`2026-01-15T10:00:00Z`) or
    /// relative (`30m ago`, `2h ago`, `7d ago`, `now`). Pair with `--end`.
    #[arg(long)]
    pub start: Option<String>,

    /// End of the time range. Same accepted formats as `--start`. Defaults to
    /// now when `--start` is set.
    #[arg(long)]
    pub end: Option<String>,

    /// Output .mp4 path. Defaults to `<data-dir>/exports/<name>_<timestamp>.mp4`.
    #[arg(short = 'o', long, value_hint = ValueHint::FilePath)]
    pub output: Option<String>,

    /// Data directory. Default to $HOME/.misa
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub data_dir: Option<String>,

    /// Open the resulting MP4 with the OS default player when done.
    #[arg(long, default_value_t = false)]
    pub open: bool,
}

// =============================================================================
// Record args
// =============================================================================

#[derive(Parser, Clone)]
pub struct RecordArgs {
    /// Audio chunk duration in seconds
    #[arg(short = 'd', long, default_value_t = 30)]
    pub audio_chunk_duration: u64,

    /// Port to run the server on
    #[arg(short = 'p', long, default_value_t = misa_config::DEFAULT_API_PORT)]
    pub port: u16,

    /// Disable audio recording
    #[arg(long, default_value_t = false)]
    pub disable_audio: bool,

    /// Audio devices to use (can be specified multiple times)
    #[arg(short = 'i', long)]
    pub audio_device: Vec<String>,

    /// Follow system default audio devices
    #[arg(long, default_value_t = true)]
    pub use_system_default_audio: bool,

    /// [experimental, macOS 14.4+] Capture System Audio via CoreAudio Process
    /// Tap instead of ScreenCaptureKit. Off by default; ignored on older macOS
    /// and non-macOS.
    #[arg(long, default_value_t = false)]
    pub experimental_coreaudio_system_audio: bool,

    /// [experimental, Windows] Request WASAPI microphone AEC when supported.
    /// Ignored on non-Windows platforms and unsupported endpoints.
    #[arg(long, default_value_t = false)]
    pub windows_input_aec_enabled: bool,

    /// [experimental, macOS] Request VoiceProcessingIO AEC on the default microphone.
    /// Ignored on non-macOS platforms and non-default input devices.
    #[arg(long, default_value_t = false)]
    pub macos_input_vpio_enabled: bool,

    /// Data directory. Default to $HOME/.misa
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub data_dir: Option<String>,

    /// [macOS] Show the menu-bar icon (pause, capture mode, retention, quit).
    /// Misa.app starts with this on.
    #[arg(long, default_value_t = false)]
    pub menu_bar: bool,

    /// Enable debug logging for Misa modules
    #[arg(long)]
    pub debug: bool,

    /// Audio transcription engine to use
    #[arg(short = 'a', long, value_enum, default_value_t = default_audio_engine())]
    pub audio_transcription_engine: CliAudioTranscriptionEngine,

    /// Monitor IDs to record. May be specified multiple times.
    /// When set, only the listed monitors are recorded (implies
    /// `--use-all-monitors=false`).
    #[arg(short = 'm', long)]
    pub monitor_id: Vec<u32>,

    /// Automatically record all monitors. Ignored when `--monitor-id` is passed.
    #[arg(long, default_value_t = true)]
    pub use_all_monitors: bool,

    /// Languages for OCR/transcription
    #[arg(short = 'l', long, value_enum)]
    pub language: Vec<Language>,

    /// Enable the async PII reconciliation worker. Runs a background
    /// task after capture that OVERWRITES PII in the source columns
    /// of ocr_text, audio_transcriptions, frames.accessibility_text,
    /// and ui_events.text_content. Raw secrets are gone after the
    /// worker processes the row. Off by default — capture path is
    /// unaffected either way.
    #[arg(long, default_value_t = false)]
    pub async_pii_redaction: bool,

    /// Which PII classes the AI redaction workers rewrite when enabled.
    /// Comma-separated canonical labels: secret, person, email, phone,
    /// address, sensitive, url, company, repo, handle, channel, id,
    /// date. Also accepts fine-grained structured-ID sub-types handled by
    /// the deterministic detector: us_ssn, credit_card, iban, spain_dni,
    /// brazil_cpf, india_aadhaar, canada_sin, imei (enable one without
    /// turning on the whole `id` class). `secret` is always included
    /// regardless. Default: secret.
    #[arg(long, value_delimiter = ',', default_value = "secret")]
    pub pii_redaction_labels: Vec<String>,

    /// Filter music-dominant audio before transcription (reduces Spotify/YouTube music noise)
    #[arg(long, default_value_t = false)]
    pub filter_music: bool,

    /// Disable vision recording
    #[arg(long, default_value_t = false)]
    pub disable_vision: bool,

    /// Windows to ignore (case-insensitive contains). Use `App::Title` to
    /// scope to one window of one app (e.g. `Slack::#hr`). `::title` matches
    /// any app whose focused window title contains `title`. `App::` blocks
    /// the entire app (equivalent to bare `App`).
    #[arg(long)]
    pub ignored_windows: Vec<String>,

    /// Windows to include (case-insensitive contains). Scoped entries
    /// (`App::Title`) create a per-app whitelist; other apps remain
    /// unaffected. Unscoped entries keep the legacy "must match app or
    /// title" global-include semantics.
    #[arg(long)]
    pub included_windows: Vec<String>,

    /// URLs to ignore for browser privacy filtering
    #[arg(long)]
    pub ignored_urls: Vec<String>,

    /// Apps / meeting services to exclude from automatic meeting detection
    /// (case-insensitive contains). Matches the running app's name/process or
    /// the matched detection profile's identifiers, so an entry can be the app
    /// (e.g. `discord`, `zoom.us`) or the service/domain (e.g. `google meet`,
    /// `meet.google.com`). Repeatable. Other meeting apps stay detected.
    #[arg(long)]
    pub ignored_meeting_apps: Vec<String>,

    /// PID to watch for auto-destruction
    #[arg(long, hide = true)]
    pub auto_destruct_pid: Option<u32>,

    /// Audio transcription scheduling mode: batch (default, longer chunks for quality) or realtime
    #[arg(long, value_enum, default_value_t = CliTranscriptionMode::Batch)]
    pub transcription_mode: CliTranscriptionMode,

    /// Video quality preset: low, balanced, high, max
    #[arg(long, default_value = "balanced")]
    pub video_quality: String,

    /// override `EventDrivenCaptureConfig::visual_check_interval_ms`.
    /// Sets the interval between frame-diff checks (set to 0 to disable visual change detection).
    #[arg(long)]
    pub visual_check_interval_ms: Option<u64>,

    /// override `EventDrivenCaptureConfig::visual_change_threshold` (0.0–1.0).
    /// Frame diff above this threshold triggers a VisualChange capture.
    #[arg(long)]
    pub visual_change_threshold: Option<f64>,

    /// override `EventDrivenCaptureConfig::min_capture_interval_ms`.
    /// Debounce floor between any two captures.
    #[arg(long)]
    pub min_capture_interval_ms: Option<u64>,

    /// Legacy key-trigger override. Recording sessions keep keyboard-triggered
    /// capture on; raw key/text DB rows are controlled separately by
    /// `--disable-keyboard-capture`.
    #[arg(long)]
    pub capture_on_keystroke: Option<bool>,

    /// override `EventDrivenCaptureConfig::capture_on_clipboard`.
    /// When true, clipboard changes fire a paired capture. Clipboard DB row
    /// persistence is controlled separately by `--disable-clipboard-capture`.
    #[arg(long)]
    pub capture_on_clipboard: Option<bool>,

    /// Override `UiRecorderConfig::capture_scroll` — record scroll wheel
    /// events into `ui_events`. Off by default because wheel ticks fire
    /// at ~60Hz and inflate the table fast. When on, the recorder's
    /// `ScrollBurstTracker` coalesces a wheel flick into one
    /// `ScrollStop` trigger at burst-end so only the last row in a burst
    /// gets `frame_id` linked.
    #[arg(long)]
    pub capture_scroll: Option<bool>,

    /// Prioritize mouse/keyboard input latency over a11y event metadata completeness.
    /// When enabled, three opt-in optimizations are activated together:
    ///   1. mouse/keyboard hook locks switch to try_lock (contended → app_name/window=None)
    ///   2. a11y extraction threads self-deprioritize via SetThreadPriority
    ///   3. UIA tree captures are skipped within N ms after the most recent input
    ///
    /// Fine-tune via --extraction-thread-priority and --pause-extraction-on-input-ms.
    #[arg(long, default_value_t = false)]
    pub prioritize_input_latency: bool,

    /// OS thread priority for a11y extraction threads when --prioritize-input-latency is set.
    /// Lower values yield CPU more aggressively to user input threads. Ignored otherwise.
    /// Values: "normal" / "below_normal" / "lowest" / "idle".
    #[arg(long, default_value = "below_normal")]
    pub extraction_thread_priority: String,

    /// Skip UIA tree captures within this many ms after the most recent mouse/keyboard input.
    /// 0 disables. Ignored when --prioritize-input-latency is off.
    /// Captures immediately after input are likely to be stale (next input is imminent),
    /// so skipping costs little data and frees CPU for input responsiveness.
    #[arg(long, default_value_t = 150)]
    pub pause_extraction_on_input_ms: u64,

    /// Pause screen and audio capture when a DRM-protected streaming app
    /// (Netflix, Disney+, etc.) or a remote-desktop client (Omnissa/VMware
    /// Horizon) is focused — these blank their windows while any app is
    /// recording the screen.
    #[arg(long, default_value_t = false)]
    pub pause_on_drm_content: bool,

    /// Disable clipboard capture entirely. The UI recorder will not record
    /// clipboard copy/paste events or contents — useful when piping
    /// ~/.misa data into a remote LLM (passwords, keys, secrets often
    /// pass through the clipboard).
    #[arg(long, default_value_t = false)]
    pub disable_clipboard_capture: bool,

    /// Disable persisting keyboard / typed-text rows. Keyboard events still
    /// wake event-driven capture, and the accessibility tree + OCR still
    /// capture on-screen text. Useful when piping ~/.misa data into a
    /// remote LLM (secrets get typed).
    #[arg(long, default_value_t = false)]
    pub disable_keyboard_capture: bool,

    /// Encrypt secrets (API keys, OAuth tokens) at rest using the OS keychain.
    /// Creates a keychain key if one doesn't exist. Without this flag, the CLI
    /// will use an existing key (created by the desktop app) but won't create one.
    #[arg(long, default_value_t = false)]
    pub encrypt_secrets: bool,

    /// Skip the background JPEG->MP4 snapshot compaction worker.
    /// Use when the MP4 timeline UI is not used, e.g. task-mining tools
    /// that consume accessibility_text / ui_events only.
    /// Side effect: JPEGs stay uncompacted, so disk usage depends on retention.
    #[arg(long, default_value_t = false)]
    pub disable_snapshot_compaction: bool,

    /// Skip the v2 meeting detector watcher (5s-interval process / AX scan).
    /// Use when meeting detection is not consumed (task-mining, headless analysis) —
    /// avoids the constant process enumeration + AX tree walk cost.
    /// Side effect: meeting-related DB rows are not generated; the audio pipeline's
    /// in_meeting override flag stays false.
    #[arg(long, default_value_t = false)]
    pub disable_meeting_detector: bool,

    /// Enable the work-hours recording schedule. When set, capture runs only
    /// inside the windows defined by `--schedule-rule` and pauses (without
    /// exiting the process) outside them. Off by default (records 24/7).
    /// Passing any `--schedule-rule` implies this.
    #[arg(long, default_value_t = false)]
    pub schedule_enabled: bool,

    /// A work-hours schedule rule. Repeatable. Format: `day,start,end,mode`
    /// where day is 0-6 (0=Monday), start/end are local 24h "HH:MM", and mode
    /// is `all`, `audio_only`, or `screen_only`. Example:
    /// `--schedule-rule 0,09:00,18:00,all --schedule-rule 1,09:00,18:00,all`.
    #[arg(long = "schedule-rule", value_parser = parse_schedule_rule)]
    pub schedule_rules: Vec<misa_config::ScheduleRule>,
}

#[derive(Clone, Debug, Default)]
pub struct RecordArgSources {
    pub audio_chunk_duration: bool,
    pub port: bool,
    pub disable_audio: bool,
    pub audio_device: bool,
    pub use_system_default_audio: bool,
    pub experimental_coreaudio_system_audio: bool,
    pub windows_input_aec_enabled: bool,
    pub macos_input_vpio_enabled: bool,
    pub audio_transcription_engine: bool,
    pub monitor_id: bool,
    pub use_all_monitors: bool,
    pub language: bool,
    pub async_pii_redaction: bool,
    pub pii_redaction_labels: bool,
    pub filter_music: bool,
    pub disable_vision: bool,
    pub ignored_windows: bool,
    pub included_windows: bool,
    pub ignored_urls: bool,
    pub ignored_meeting_apps: bool,
    pub transcription_mode: bool,
    pub video_quality: bool,
    pub pause_on_drm_content: bool,
    pub disable_clipboard_capture: bool,
    pub disable_keyboard_capture: bool,
    pub encrypt_secrets: bool,
    pub disable_snapshot_compaction: bool,
    pub disable_meeting_detector: bool,
    pub schedule_enabled: bool,
    pub schedule_rules: bool,
}

impl RecordArgSources {
    pub fn from_cli_matches(matches: &ArgMatches) -> Self {
        let Some(("record", record)) = matches.subcommand() else {
            return Self::default();
        };

        Self {
            audio_chunk_duration: from_command_line(record, "audio_chunk_duration"),
            port: from_command_line(record, "port"),
            disable_audio: from_command_line(record, "disable_audio"),
            audio_device: from_command_line(record, "audio_device"),
            use_system_default_audio: from_command_line(record, "use_system_default_audio"),
            experimental_coreaudio_system_audio: from_command_line(
                record,
                "experimental_coreaudio_system_audio",
            ),
            windows_input_aec_enabled: from_command_line(record, "windows_input_aec_enabled"),
            macos_input_vpio_enabled: from_command_line(record, "macos_input_vpio_enabled"),
            audio_transcription_engine: from_command_line(record, "audio_transcription_engine"),
            monitor_id: from_command_line(record, "monitor_id"),
            use_all_monitors: from_command_line(record, "use_all_monitors"),
            language: from_command_line(record, "language"),
            async_pii_redaction: from_command_line(record, "async_pii_redaction"),
            pii_redaction_labels: from_command_line(record, "pii_redaction_labels"),
            filter_music: from_command_line(record, "filter_music"),
            disable_vision: from_command_line(record, "disable_vision"),
            ignored_windows: from_command_line(record, "ignored_windows"),
            included_windows: from_command_line(record, "included_windows"),
            ignored_urls: from_command_line(record, "ignored_urls"),
            ignored_meeting_apps: from_command_line(record, "ignored_meeting_apps"),
            transcription_mode: from_command_line(record, "transcription_mode"),
            video_quality: from_command_line(record, "video_quality"),
            pause_on_drm_content: from_command_line(record, "pause_on_drm_content"),
            disable_clipboard_capture: from_command_line(record, "disable_clipboard_capture"),
            disable_keyboard_capture: from_command_line(record, "disable_keyboard_capture"),
            encrypt_secrets: from_command_line(record, "encrypt_secrets"),
            disable_snapshot_compaction: from_command_line(record, "disable_snapshot_compaction"),
            disable_meeting_detector: from_command_line(record, "disable_meeting_detector"),
            schedule_enabled: from_command_line(record, "schedule_enabled"),
            schedule_rules: from_command_line(record, "schedule_rules"),
        }
    }

    fn has_recording_override(&self) -> bool {
        self.audio_chunk_duration
            || self.port
            || self.disable_audio
            || self.audio_device
            || self.use_system_default_audio
            || self.experimental_coreaudio_system_audio
            || self.windows_input_aec_enabled
            || self.macos_input_vpio_enabled
            || self.audio_transcription_engine
            || self.monitor_id
            || self.use_all_monitors
            || self.language
            || self.async_pii_redaction
            || self.pii_redaction_labels
            || self.filter_music
            || self.disable_vision
            || self.ignored_windows
            || self.included_windows
            || self.ignored_urls
            || self.ignored_meeting_apps
            || self.transcription_mode
            || self.video_quality
            || self.pause_on_drm_content
            || self.disable_clipboard_capture
            || self.disable_keyboard_capture
            || self.encrypt_secrets
            || self.disable_snapshot_compaction
            || self.disable_meeting_detector
            || self.schedule_enabled
            || self.schedule_rules
    }
}

fn from_command_line(matches: &ArgMatches, id: &str) -> bool {
    matches.value_source(id) == Some(ValueSource::CommandLine)
}

/// Parse a `--schedule-rule` value: `day,start,end,mode`.
/// day = 0-6 (0=Monday), start/end = local 24h "HH:MM",
/// mode = `all` | `audio_only` | `screen_only`.
fn parse_schedule_rule(s: &str) -> Result<misa_config::ScheduleRule, String> {
    let parts: Vec<&str> = s.split(',').map(|p| p.trim()).collect();
    if parts.len() != 4 {
        return Err(format!(
            "expected `day,start,end,mode` (4 comma-separated fields), got {} in '{s}'",
            parts.len()
        ));
    }
    let day_of_week: u8 = parts[0]
        .parse()
        .map_err(|_| format!("day must be 0-6 (0=Monday), got '{}'", parts[0]))?;
    if day_of_week > 6 {
        return Err(format!("day must be 0-6 (0=Monday), got '{}'", parts[0]));
    }
    let parse_hhmm = |t: &str| -> Result<String, String> {
        let (h, m) = t
            .split_once(':')
            .ok_or_else(|| format!("time must be HH:MM, got '{t}'"))?;
        let hh: u8 = h.parse().map_err(|_| format!("invalid hour in '{t}'"))?;
        let mm: u8 = m.parse().map_err(|_| format!("invalid minute in '{t}'"))?;
        if hh > 23 || mm > 59 {
            return Err(format!("time out of range, got '{t}'"));
        }
        Ok(format!("{hh:02}:{mm:02}"))
    };
    let start_time = parse_hhmm(parts[1])?;
    let end_time = parse_hhmm(parts[2])?;
    let record_mode = match parts[3] {
        "all" | "audio_only" | "screen_only" => parts[3].to_string(),
        other => {
            return Err(format!(
                "mode must be all|audio_only|screen_only, got '{other}'"
            ))
        }
    };
    Ok(misa_config::ScheduleRule {
        day_of_week,
        start_time,
        end_time,
        record_mode,
    })
}

impl RecordArgs {
    pub fn unique_languages(&self) -> Result<Vec<Language>, String> {
        let mut unique_langs = std::collections::HashSet::new();
        for lang in &self.language {
            if !unique_langs.insert(lang.clone()) {
                // continue don't care
            }
        }
        Ok(unique_langs.into_iter().collect())
    }

    /// Create UI recorder configuration from record arguments
    pub fn to_ui_recorder_config(&self) -> crate::ui_recorder::UiRecorderConfig {
        let defaults = crate::ui_recorder::UiRecorderConfig::default();
        let capture_on_clipboard = self
            .capture_on_clipboard
            .unwrap_or(defaults.capture_on_clipboard);
        crate::ui_recorder::UiRecorderConfig {
            enabled: true,
            enable_tree_walker: true,
            record_input_events: true,
            excluded_windows: self.ignored_windows.clone(),
            ignored_windows: self.ignored_windows.clone(),
            included_windows: self.included_windows.clone(),
            // Keep operation detection alive when clipboard-triggered capture
            // is enabled, but do not store rows/content when the user opted out.
            capture_clipboard: !self.disable_clipboard_capture || capture_on_clipboard,
            capture_clipboard_content: !self.disable_clipboard_capture,
            // Keyboard events always reach the recorder so they can wake
            // event-driven capture. --disable-keyboard-capture only stops
            // text/key rows from being persisted.
            capture_text: !self.disable_keyboard_capture,
            capture_keystrokes: true,
            record_keyboard_events: !self.disable_keyboard_capture,
            record_clipboard_events: !self.disable_clipboard_capture,
            // Same-app title changes must reach the event-driven trigger
            // mapper so focus changes can produce linked captures.
            capture_window_focus: true,
            capture_on_keystroke: true,
            capture_on_clipboard,
            capture_scroll: self.capture_scroll.unwrap_or(defaults.capture_scroll),
            ..defaults
        }
    }

    /// Build a `RecordingSettings` from CLI arguments.
    pub fn to_recording_settings(&self) -> misa_config::RecordingSettings {
        let engine_str = cli_engine_to_str(&self.audio_transcription_engine);
        let mode_str = match self.transcription_mode {
            CliTranscriptionMode::Realtime => "realtime",
            CliTranscriptionMode::Batch => "batch",
        };

        misa_config::RecordingSettings {
            audio_chunk_duration: self.audio_chunk_duration as i32,
            port: self.port,
            disable_audio: self.disable_audio,
            disable_vision: self.disable_vision,
            // CLI has no --disable-timeline flag; the desktop app drives this
            // toggle. Default to enabled (timeline on) for the engine binary.
            disable_timeline: false,
            async_pii_redaction: self.async_pii_redaction,
            pii_redaction_labels: self.pii_redaction_labels.clone(),
            filter_music: self.filter_music,
            audio_transcription_engine: engine_str.to_string(),
            transcription_mode: mode_str.to_string(),
            audio_devices: self.audio_device.clone(),
            use_system_default_audio: self.use_system_default_audio,
            experimental_coreaudio_system_audio: self.experimental_coreaudio_system_audio,
            windows_input_aec_enabled: self.windows_input_aec_enabled,
            macos_input_vpio_enabled: self.macos_input_vpio_enabled,
            monitor_ids: self.monitor_id.iter().map(|id| id.to_string()).collect(),
            // Explicit `--monitor-id` implies opting out of `--use-all-monitors`.
            // `use_all_monitors` has `default_value_t = true`, so without this
            // override the user-supplied `--monitor-id` list is ignored
            // downstream (see `VisionManager::is_monitor_allowed`).
            use_all_monitors: self.use_all_monitors && self.monitor_id.is_empty(),
            ignored_windows: self.ignored_windows.clone(),
            included_windows: self.included_windows.clone(),
            ignored_urls: self.ignored_urls.clone(),
            ignored_meeting_apps: self.ignored_meeting_apps.clone(),
            languages: self
                .language
                .iter()
                .map(|l| l.as_lang_code().to_string())
                .collect(),
            video_quality: self.video_quality.clone(),
            disable_snapshot_compaction: self.disable_snapshot_compaction,
            disable_meeting_detector: self.disable_meeting_detector,
            visual_check_interval_ms: self.visual_check_interval_ms,
            visual_change_threshold: self.visual_change_threshold,
            min_capture_interval_ms: self.min_capture_interval_ms,
            capture_on_keystroke: self.capture_on_keystroke,
            capture_on_clipboard: self.capture_on_clipboard,
            capture_scroll: self.capture_scroll,
            prioritize_input_latency: self.prioritize_input_latency,
            extraction_thread_priority: self.extraction_thread_priority.clone(),
            pause_extraction_on_input_ms: self.pause_extraction_on_input_ms,
            pause_on_drm_content: self.pause_on_drm_content,
            disable_clipboard_capture: self.disable_clipboard_capture,
            disable_keyboard_capture: self.disable_keyboard_capture,
            // Passing any `--schedule-rule` implies the schedule is on.
            schedule_enabled: self.schedule_enabled || !self.schedule_rules.is_empty(),
            schedule_rules: self.schedule_rules.clone(),
            ..misa_config::RecordingSettings::default()
        }
    }

    /// Convert RecordArgs into a unified RecordingConfig via RecordingSettings.
    ///
    /// If no `device_tier` is set in the config file, detects hardware and applies
    /// tier-appropriate defaults (first-launch behavior for CLI users).
    pub async fn into_recording_config(
        self,
        data_dir: PathBuf,
        sources: &RecordArgSources,
    ) -> anyhow::Result<crate::recording_config::RecordingConfig> {
        let cli_encryption_ready = if self.encrypt_secrets {
            match misa_secrets::keychain::get_or_create_key() {
                Some(_) => {
                    misa_secrets::mark_encryption_enabled(&data_dir)?;
                    true
                }
                None => {
                    tracing::warn!(
                        "keychain: failed to create encryption key — secrets will be stored unencrypted"
                    );
                    false
                }
            }
        } else {
            false
        };

        // Preserve explicit CLI monitor flags so tier defaults don't clobber them.
        let cli_monitor_ids = self.monitor_id.clone();
        let cli_use_all_monitors = self.use_all_monitors;

        let persisted_settings = load_recording_settings_from_store(&data_dir)?;
        let loaded_from_store = persisted_settings.is_some();
        let mut settings = self.initial_settings(persisted_settings, sources);

        // First-launch tier detection for CLI users
        if settings.device_tier.is_none() {
            let config_path = data_dir.join(misa_config::CONFIG_FILE_NAME);
            {
                let tier = misa_config::detect_tier();
                eprintln!("detected hardware tier: {:?}", tier);
                // Only apply capture defaults (video_quality, power_mode) for truly fresh installs.
                // Existing config without tier = upgrade — just set the tier for DB/channel tuning.
                let is_fresh = !config_path.exists() && !loaded_from_store;
                if is_fresh {
                    misa_config::apply_tier_defaults(&mut settings, tier);

                    // Restore CLI audio engine — user's explicit -a/--audio-transcription-engine
                    // must win over tier defaults
                    settings.audio_transcription_engine =
                        cli_engine_to_str(&self.audio_transcription_engine).to_string();

                    // Restore CLI monitor flags — user's explicit --use-all-monitors or -m
                    // must win over tier defaults.
                    // Explicit `--monitor-id` implies `use_all_monitors=false`
                    // so privacy-motivated filtering actually takes effect.
                    if !cli_monitor_ids.is_empty() {
                        settings.use_all_monitors = false;
                        settings.monitor_ids =
                            cli_monitor_ids.iter().map(|id| id.to_string()).collect();
                    } else if cli_use_all_monitors {
                        settings.use_all_monitors = true;
                        settings.monitor_ids = vec![];
                    }
                }
                settings.device_tier = Some(tier.as_str().to_string());
            }
        }

        let mut config =
            crate::recording_config::RecordingConfig::from_settings(&settings, data_dir, None);

        config.encrypt_secrets = self.encrypt_secrets;
        // A bad config.toml stops misa here, with the file and the reason.
        let user_config =
            misa_config::load_user_config(&config.data_dir).map_err(anyhow::Error::msg)?;
        config.apply_user_config(user_config, sources.port);

        if !loaded_from_store || sources.has_recording_override() {
            persist_recording_settings_to_store(
                &config.data_dir,
                &settings,
                sources.encrypt_secrets && cli_encryption_ready,
            )?;
        }

        Ok(config)
    }

    /// Settings for this run: the stored settings, or Misa's defaults on a
    /// fresh install, with only the flags actually passed applied on top.
    /// Command-line defaults are never a second source of defaults, because
    /// they once differed (keyboard and clipboard capture on) and a fresh
    /// install then stored typed text and clipboard contents.
    fn initial_settings(
        &self,
        persisted: Option<misa_config::RecordingSettings>,
        sources: &RecordArgSources,
    ) -> misa_config::RecordingSettings {
        let mut settings = persisted.unwrap_or_default();
        self.apply_explicit_overrides(&mut settings, sources);
        settings
    }

    fn apply_explicit_overrides(
        &self,
        settings: &mut misa_config::RecordingSettings,
        sources: &RecordArgSources,
    ) {
        if sources.audio_chunk_duration {
            settings.audio_chunk_duration = self.audio_chunk_duration as i32;
        }
        if sources.port {
            settings.port = self.port;
        }
        if sources.disable_audio {
            settings.disable_audio = self.disable_audio;
        }
        if sources.audio_device {
            settings.audio_devices = self.audio_device.clone();
            settings.use_system_default_audio = false;
        }
        if sources.use_system_default_audio {
            settings.use_system_default_audio = self.use_system_default_audio;
        }
        // An explicit --audio-device or --use-system-default-audio means the
        // user wants audio on, so it clears a persisted disable_audio:true.
        // An explicit --disable-audio on the same command still
        // wins, which the guard preserves.
        if (sources.audio_device || sources.use_system_default_audio) && !sources.disable_audio {
            if settings.disable_audio {
                tracing::warn!(
                    "audio was disabled in the persisted store; an explicit audio-input flag re-enabled it"
                );
            }
            settings.disable_audio = false;
        }
        if sources.experimental_coreaudio_system_audio {
            settings.experimental_coreaudio_system_audio = self.experimental_coreaudio_system_audio;
        }
        if sources.windows_input_aec_enabled {
            settings.windows_input_aec_enabled = self.windows_input_aec_enabled;
        }
        if sources.macos_input_vpio_enabled {
            settings.macos_input_vpio_enabled = self.macos_input_vpio_enabled;
        }
        if sources.audio_transcription_engine {
            settings.audio_transcription_engine =
                cli_engine_to_str(&self.audio_transcription_engine).to_string();
        }
        if sources.monitor_id {
            settings.monitor_ids = self.monitor_id.iter().map(|id| id.to_string()).collect();
            settings.use_all_monitors = false;
        } else if sources.use_all_monitors {
            settings.use_all_monitors = self.use_all_monitors;
            if self.use_all_monitors {
                settings.monitor_ids.clear();
            }
        }
        if sources.language {
            settings.languages = self
                .language
                .iter()
                .map(|l| l.as_lang_code().to_string())
                .collect();
        }
        if sources.async_pii_redaction {
            settings.async_pii_redaction = self.async_pii_redaction;
        }
        if sources.pii_redaction_labels {
            settings.pii_redaction_labels = self.pii_redaction_labels.clone();
        }
        if sources.filter_music {
            settings.filter_music = self.filter_music;
        }
        if sources.disable_vision {
            settings.disable_vision = self.disable_vision;
        }
        // An explicit --monitor-id or --use-all-monitors means the user wants
        // vision on, so it clears a persisted disable_vision:true (the same
        // rule as for audio: otherwise the monitor is set but vision
        // stays off). An explicit --disable-vision on the same command still
        // wins, which the guard preserves.
        if (sources.monitor_id || sources.use_all_monitors) && !sources.disable_vision {
            if settings.disable_vision {
                tracing::warn!(
                    "vision was disabled in the persisted store; an explicit monitor flag re-enabled it"
                );
            }
            settings.disable_vision = false;
        }
        if sources.ignored_windows {
            settings.ignored_windows = self.ignored_windows.clone();
        }
        if sources.included_windows {
            settings.included_windows = self.included_windows.clone();
        }
        if sources.ignored_urls {
            settings.ignored_urls = self.ignored_urls.clone();
        }
        if sources.ignored_meeting_apps {
            settings.ignored_meeting_apps = self.ignored_meeting_apps.clone();
        }
        if sources.transcription_mode {
            settings.transcription_mode = match self.transcription_mode {
                CliTranscriptionMode::Realtime => "realtime".to_string(),
                CliTranscriptionMode::Batch => "batch".to_string(),
            };
        }
        if sources.video_quality {
            settings.video_quality = self.video_quality.clone();
        }
        if sources.pause_on_drm_content {
            settings.pause_on_drm_content = self.pause_on_drm_content;
        }
        if sources.disable_clipboard_capture {
            settings.disable_clipboard_capture = self.disable_clipboard_capture;
        }
        if sources.disable_keyboard_capture {
            settings.disable_keyboard_capture = self.disable_keyboard_capture;
        }
        if sources.disable_snapshot_compaction {
            settings.disable_snapshot_compaction = self.disable_snapshot_compaction;
        }
        if sources.disable_meeting_detector {
            settings.disable_meeting_detector = self.disable_meeting_detector;
        }
        if sources.schedule_enabled {
            settings.schedule_enabled = self.schedule_enabled;
        }
        if sources.schedule_rules {
            settings.schedule_rules = self.schedule_rules.clone();
            // Supplying rules on the CLI implies turning the schedule on.
            if !self.schedule_rules.is_empty() {
                settings.schedule_enabled = true;
            }
        }
    }
}

fn load_recording_settings_from_store(
    data_dir: &Path,
) -> anyhow::Result<Option<misa_config::RecordingSettings>> {
    let path = store_file::store_path_for(data_dir);
    if !path.exists() {
        return Ok(None);
    }

    let store = store_file::read_store_for(data_dir).map_err(|e| {
        e.context(format!(
            "reading shared app settings from {}",
            path.display()
        ))
    })?;
    let Some(settings_value) = store.get("settings") else {
        return Ok(None);
    };
    if settings_value.is_null() {
        return Ok(None);
    }

    let settings = serde_json::from_value(settings_value.clone())
        .map_err(|e| anyhow::anyhow!("parsing recording settings from {}: {e}", path.display()))?;
    Ok(Some(settings))
}

/// The speech engine names `misa record -a` accepts, in the same order.
pub(crate) fn speech_engine_names() -> Vec<&'static str> {
    CliAudioTranscriptionEngine::value_variants().iter().map(cli_engine_to_str).collect()
}

/// The speech choices whose model file is already downloaded on this Mac.
pub(crate) fn speech_engines_on_mac() -> Vec<&'static str> {
    speech_engines_with(|engine| misa_audio::transcription::whisper::model::get_cached_whisper_model_path(engine).is_some())
}

fn speech_engines_with(on_mac: impl Fn(&CoreAudioTranscriptionEngine) -> bool) -> Vec<&'static str> {
    CliAudioTranscriptionEngine::value_variants()
        .iter()
        .filter(|engine| !matches!(engine, CliAudioTranscriptionEngine::Disabled))
        .filter(|engine| on_mac(&CoreAudioTranscriptionEngine::from((*engine).clone())))
        .map(cli_engine_to_str)
        .collect()
}

#[cfg(test)]
mod speech_on_mac_tests {
    use super::*;

    #[test]
    fn engines_on_the_mac_are_named_as_the_choices_and_disabled_is_never_one() {
        let only_tiny = speech_engines_with(|engine| matches!(engine, CoreAudioTranscriptionEngine::WhisperTiny));
        assert_eq!(only_tiny, vec!["whisper-tiny"]);
        let all = speech_engines_with(|_| true);
        assert!(!all.contains(&"disabled"));
        assert!(all.iter().all(|name| speech_engine_names().contains(name)));
    }
}

/// The speech engine Misa uses from its next start: the stored one, else the
/// default for this Mac.
pub(crate) fn stored_speech_engine(data_dir: &Path) -> anyhow::Result<String> {
    Ok(load_recording_settings_from_store(data_dir)?.map_or_else(
        || misa_config::best_engine_for_platform(misa_config::detect_tier()).to_string(),
        |settings| settings.audio_transcription_engine,
    ))
}

/// Stores the speech engine for the next start, the value `-a` writes. Only
/// the one key changes, under the store's lock.
pub(crate) fn save_speech_engine(data_dir: &Path, engine: &str) -> Result<(), String> {
    let names = speech_engine_names();
    if !names.contains(&engine) {
        return Err(format!("unknown speech engine; known engines: {}", names.join(", ")));
    }
    misa_config::with_lock(data_dir, ".store.bin.lock", || {
        let mut store = store_file::read_store_for(data_dir).map_err(|e| format!("{e:#}"))?;
        let Some(settings) = store.get_mut("settings").and_then(|v| v.as_object_mut()) else {
            return Err("store.bin has no saved settings yet; start Misa once, then try again".into());
        };
        settings.insert("audioTranscriptionEngine".into(), serde_json::json!(engine));
        store_file::write_store_for(data_dir, &store).map_err(|e| format!("{e:#}"))
    })
}

fn persist_recording_settings_to_store(
    data_dir: &Path,
    settings: &misa_config::RecordingSettings,
    enable_encryption: bool,
) -> anyhow::Result<()> {
    let mut store = store_file::read_store_for(data_dir)?;
    if !store.is_object() {
        store = serde_json::json!({});
    }

    let store_obj = store.as_object_mut().unwrap();
    let settings_entry = store_obj
        .entry("settings")
        .or_insert_with(|| serde_json::json!({}));
    if !settings_entry.is_object() {
        *settings_entry = serde_json::json!({});
    }

    let settings_obj = settings_entry.as_object_mut().unwrap();
    let recording_value = serde_json::to_value(settings)?;
    let recording_obj = recording_value
        .as_object()
        .ok_or_else(|| anyhow::anyhow!("recording settings did not serialize to an object"))?;
    for (key, value) in recording_obj {
        settings_obj.insert(key.clone(), value.clone());
    }
    if enable_encryption {
        settings_obj.insert("encryptStore".to_string(), serde_json::json!(true));
        misa_secrets::mark_encryption_enabled(data_dir)?;
    }

    store_file::write_store_for(data_dir, &store).map_err(|e| {
        e.context(format!(
            "writing shared app settings to {}",
            data_dir.display()
        ))
    })
}

// =============================================================================
// Backup subcommands
// =============================================================================

#[derive(Subcommand)]
pub enum DbCommand {
    /// Run PRAGMA quick_check on the live db.sqlite
    Check,
    /// Recover a corrupt db.sqlite via SQLite's `.recover` page-level scan.
    /// Snapshots the corrupt file aside, repairs into a sidecar, integrity-checks,
    /// and atomically swaps in the recovered db. Refuses to run while Misa
    /// is open (the desktop app would race the swap).
    Recover {
        /// Run even if the Misa HTTP server is reachable. Dangerous —
        /// quitting the app cleanly is preferred.
        #[arg(long)]
        force: bool,
    },
    /// List stale recovery/backup artifacts (db.sqlite.corrupt-*, db_corrupted.sqlite,
    /// db.sqlite.backup, db-recovery-* dirs, db-hotfix-* dirs, db.sqlite.pre-recover-*).
    /// Defaults to dry-run; pass `--apply` to actually delete. Never touches live
    /// db.sqlite, recordings under data/, pipes/, or settings.
    Cleanup {
        /// Actually delete (default is dry-run for safety).
        #[arg(long)]
        apply: bool,
        /// Run even if the Misa HTTP server is reachable.
        #[arg(long)]
        force: bool,
    },
    /// Write the database and every recorded file back without encryption,
    /// for going back to a build without it. Refuses while Misa runs. This
    /// build encrypts everything again the next time Misa starts.
    Decrypt,
    /// Force-clear the .db_recovery.lock file (escape hatch if a previous
    /// `misa db ...` run was killed without releasing the lock).
    Unlock {
        /// Remove the lock even if it appears alive — only do this if you're
        /// certain no real op is in progress.
        #[arg(long)]
        force: bool,
    },
}

#[derive(Subcommand)]
pub enum KeyCommand {
    /// Print the recovery code: the data key as 8 groups of 8 characters.
    /// Keep it somewhere safe; it opens all of Misa's data.
    RecoveryCode,
    /// Put a recovery code back in the login keychain, for example after the
    /// keychain was reset. Reads the code from standard input, never from an
    /// argument, and refuses a code that does not open Misa's data.
    Restore,
}

/// The reason shown in the Touch ID or password prompt for commands that
/// reveal Misa's data or its key, or take encryption off. None for the rest.
pub fn owner_confirmation_reason(command: &Command) -> Option<&'static str> {
    match command {
        Command::Export(_) => Some("export a Misa recording"),
        Command::Key { subcommand: KeyCommand::RecoveryCode } => Some("show Misa's recovery code"),
        Command::Key { subcommand: KeyCommand::Restore } => Some("restore Misa's data key"),
        Command::Db { subcommand: DbCommand::Decrypt } => Some("decrypt Misa's data"),
        _ => None,
    }
}

#[derive(Subcommand)]
pub enum BackupCommand {
    /// Flush WAL into the main database file so it can be safely copied
    Checkpoint,
    /// Create an atomic database snapshot (VACUUM INTO)
    Export {
        /// Output file path (default: <data_dir>/backup.sqlite)
        #[arg(short, long)]
        output: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum AuthCommand {
    /// Print the local API token stored in `<data dir>/token`
    Token {
        /// Data directory. Default to $HOME/.misa
        #[arg(long, value_hint = ValueHint::DirPath)]
        data_dir: Option<String>,
    },
}

// =============================================================================
// Search args
// =============================================================================

/// Filters shared by `misa search` and `misa timeline`. Both ask the running
/// Misa through the local API, the same path the MCP tools use.
#[derive(clap::Args, Clone, Debug)]
pub struct MomentFilterArgs {
    /// Start of the time range: ISO 8601, relative (`1h ago`), or local
    /// (`today`, `yesterday`, `2026-12-21`, `9am`, `14:30`).
    #[arg(long)]
    pub since: Option<String>,

    /// End of the time range. Same forms as `--since`.
    #[arg(long)]
    pub until: Option<String>,

    /// Only moments from this app, for example `Terminal`.
    #[arg(long)]
    pub app: Option<String>,

    /// Only `screen` text or only `audio` transcripts. Default: both.
    #[arg(long = "type", value_name = "screen|audio")]
    pub kind: Option<String>,

    /// Most results to return: 1 to 200, default 20.
    #[arg(long)]
    pub limit: Option<u32>,

    /// Print the API's JSON response instead of text.
    #[arg(long)]
    pub json: bool,

    /// Data directory. Default `$HOME/.misa`.
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub data_dir: Option<String>,

    /// Port of the running Misa. Default: `api_port` in config.toml, else 3131.
    #[arg(short = 'p', long)]
    pub port: Option<u16>,
}

#[derive(Parser, Clone, Debug)]
pub struct SearchArgs {
    /// Words to find in screen text and transcripts.
    #[arg(value_name = "QUERY")]
    pub query: String,

    #[command(flatten)]
    pub filter: MomentFilterArgs,
}

#[derive(Parser, Clone, Debug)]
pub struct TimelineArgs {
    /// `--since` defaults to the start of today and `--until` to now.
    #[command(flatten)]
    pub filter: MomentFilterArgs,
}

#[derive(Parser, Clone, Debug)]
pub struct McpArgs {
    /// Data directory. Default `$HOME/.misa`.
    #[arg(long, value_hint = ValueHint::DirPath)]
    pub data_dir: Option<String>,

    /// Port of the running Misa. Default: `api_port` in config.toml, else 3131.
    #[arg(short = 'p', long)]
    pub port: Option<u16>,

    /// Offer only these tools, comma-separated; any other call is refused.
    #[arg(long, value_delimiter = ',')]
    pub only: Option<Vec<String>>,

    /// The agent name Misa records and limits by, in place of the name the
    /// MCP client sends.
    #[arg(long)]
    pub agent: Option<String>,
}

#[derive(Parser, Clone, Debug)]
pub struct InstallSkillsArgs {
    /// Show where each agent's Misa skill is and whether it is installed.
    #[arg(long, conflicts_with = "remove")]
    pub list: bool,

    /// Delete the skill files Misa wrote. Files Misa did not write stay.
    #[arg(long)]
    pub remove: bool,

    /// Only this agent. Default: all three.
    #[arg(long, value_enum)]
    pub agent: Option<install_skills::Agent>,
}

// =============================================================================
// Other subcommands
// =============================================================================

#[derive(Subcommand)]
pub enum AudioCommand {
    /// List available audio devices
    List {
        /// Output format
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Text)]
        output: OutputFormat,
    },
}

#[derive(Subcommand)]
pub enum VisionCommand {
    /// List available monitors and vision devices
    List {
        /// Output format
        #[arg(short, long, value_enum, default_value_t = OutputFormat::Text)]
        output: OutputFormat,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;
    use clap::Parser;

    fn record_sources<const N: usize>(args: [&str; N]) -> RecordArgSources {
        let matches = Cli::command().try_get_matches_from(args).unwrap();
        RecordArgSources::from_cli_matches(&matches)
    }

    #[test]
    fn only_commands_that_reveal_or_unlock_data_ask_the_owner_first() {
        let reason = |args: &[&str]| {
            let cli = Cli::try_parse_from(args).unwrap();
            owner_confirmation_reason(&cli.command)
        };
        assert_eq!(reason(&["misa", "key", "recovery-code"]), Some("show Misa's recovery code"));
        assert_eq!(reason(&["misa", "key", "restore"]), Some("restore Misa's data key"));
        assert_eq!(reason(&["misa", "db", "decrypt"]), Some("decrypt Misa's data"));
        assert_eq!(reason(&["misa", "export", "--meeting-id", "1"]), Some("export a Misa recording"));
        assert_eq!(reason(&["misa", "status"]), None);
        assert_eq!(reason(&["misa", "db", "check"]), None);
    }

    #[test]
    fn test_pause_on_drm_content_default_false() {
        let cli = Cli::try_parse_from(["misa", "record"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                assert!(!args.pause_on_drm_content, "default should be false");
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_pause_on_drm_content_flag_sets_true() {
        let cli = Cli::try_parse_from(["misa", "record", "--pause-on-drm-content"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                assert!(args.pause_on_drm_content, "flag should set to true");
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_pause_on_drm_content_flows_to_recording_settings() {
        let cli = Cli::try_parse_from(["misa", "record", "--pause-on-drm-content"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                let settings = args.to_recording_settings();
                assert!(
                    settings.pause_on_drm_content,
                    "flag should propagate to RecordingSettings"
                );
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_pause_on_drm_content_absent_flows_false() {
        let cli = Cli::try_parse_from(["misa", "record"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                let settings = args.to_recording_settings();
                assert!(
                    !settings.pause_on_drm_content,
                    "absent flag should be false in settings"
                );
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_schedule_disabled_by_default() {
        let cli = Cli::try_parse_from(["misa", "record"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                assert!(!args.schedule_enabled);
                assert!(args.schedule_rules.is_empty());
                assert!(!args.to_recording_settings().schedule_enabled);
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_schedule_rules_parse_and_auto_enable() {
        let cli = Cli::try_parse_from([
            "misa",
            "record",
            "--schedule-rule",
            "0,09:00,18:00,all",
            "--schedule-rule",
            "4,08:30,12:00,screen_only",
        ])
        .unwrap();
        match cli.command {
            Command::Record(args) => {
                assert_eq!(args.schedule_rules.len(), 2);
                let settings = args.to_recording_settings();
                assert!(
                    settings.schedule_enabled,
                    "passing rules should auto-enable the schedule"
                );
                assert_eq!(settings.schedule_rules.len(), 2);
                assert_eq!(settings.schedule_rules[0].day_of_week, 0);
                assert_eq!(settings.schedule_rules[0].start_time, "09:00");
                assert_eq!(settings.schedule_rules[0].end_time, "18:00");
                assert_eq!(settings.schedule_rules[0].record_mode, "all");
                assert_eq!(settings.schedule_rules[1].day_of_week, 4);
                assert_eq!(settings.schedule_rules[1].record_mode, "screen_only");
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_schedule_rule_rejects_bad_input() {
        assert!(
            Cli::try_parse_from([
                "misa",
                "record",
                "--schedule-rule",
                "0,09:00,18:00,bogus"
            ])
            .is_err(),
            "invalid mode should fail to parse"
        );
        assert!(
            Cli::try_parse_from([
                "misa",
                "record",
                "--schedule-rule",
                "9,09:00,18:00,all"
            ])
            .is_err(),
            "day out of range should fail to parse"
        );
        assert!(
            Cli::try_parse_from(["misa", "record", "--schedule-rule", "0,9am,18:00,all"])
                .is_err(),
            "non HH:MM time should fail to parse"
        );
    }

    #[test]
    fn test_cli_trigger_sources_survive_sensitive_storage_opt_out() {
        let cli = Cli::try_parse_from([
            "misa",
            "record",
            "--capture-on-clipboard",
            "true",
            "--disable-keyboard-capture",
            "--disable-clipboard-capture",
        ])
        .unwrap();

        match cli.command {
            Command::Record(args) => {
                let ui = args.to_ui_recorder_config();
                assert!(ui.capture_window_focus);
                assert!(ui.capture_keystrokes);
                assert!(ui.capture_on_keystroke);
                assert!(ui.capture_clipboard);
                assert!(ui.capture_on_clipboard);
                assert!(!ui.capture_clipboard_content);
                assert!(!ui.capture_text);
                assert!(!ui.record_keyboard_events);
                assert!(!ui.record_clipboard_events);
            }
            _ => panic!("expected Record command"),
        }
    }

    /// `--monitor-id` must override the `--use-all-monitors=true` default so
    /// that users restricting capture for privacy actually get only the
    /// monitors they listed. Regression test for Francesco's report
    /// (Intercom 215473981910064, Windows 11, 3 monitors).
    #[test]
    fn test_monitor_id_disables_use_all_monitors_default() {
        let cli = Cli::try_parse_from([
            "misa",
            "record",
            "--monitor-id",
            "65539",
            "--monitor-id",
            "65541",
        ])
        .unwrap();
        match cli.command {
            Command::Record(args) => {
                // The flag itself still shows as true because that is clap's
                // default for the bool arg — but the resolved settings must
                // flip it off once the user supplies explicit monitor IDs.
                assert!(args.use_all_monitors);
                assert_eq!(args.monitor_id, vec![65539, 65541]);
                let settings = args.to_recording_settings();
                assert!(
                    !settings.use_all_monitors,
                    "`--monitor-id` must override default `use_all_monitors=true`"
                );
                assert_eq!(
                    settings.monitor_ids,
                    vec!["65539".to_string(), "65541".to_string()]
                );
            }
            _ => panic!("expected Record command"),
        }
    }

    /// Without `--monitor-id`, `use_all_monitors` keeps its `true` default
    /// so existing behaviour is unchanged.
    #[test]
    fn test_no_monitor_id_keeps_use_all_monitors_true() {
        let cli = Cli::try_parse_from(["misa", "record"]).unwrap();
        match cli.command {
            Command::Record(args) => {
                let settings = args.to_recording_settings();
                assert!(settings.use_all_monitors);
                assert!(settings.monitor_ids.is_empty());
            }
            _ => panic!("expected Record command"),
        }
    }

    #[test]
    fn test_record_arg_sources_only_mark_explicit_cli_args() {
        let matches = Cli::command()
            .try_get_matches_from(["misa", "record", "--port", "4040"])
            .unwrap();
        let sources = RecordArgSources::from_cli_matches(&matches);

        assert!(sources.port);
        assert!(!sources.disable_audio);
        assert!(!sources.filter_music);
        assert!(!sources.audio_transcription_engine);
    }

    #[test]
    fn redaction_bind_and_auth_have_no_off_switch() {
        for flag in [
            "--use-pii-removal=false",
            "--listen-on-lan",
            "--api-auth=false",
        ] {
            assert!(
                Cli::try_parse_from(["misa", "record", flag]).is_err(),
                "{flag} must not be accepted"
            );
        }
    }

    #[test]
    fn test_explicit_cli_overrides_preserve_app_settings_for_absent_defaults() {
        let cli =
            Cli::try_parse_from(["misa", "record", "--port", "4040", "--disable-audio"])
                .unwrap();
        let sources = record_sources(["misa", "record", "--port", "4040", "--disable-audio"]);
        let mut settings = misa_config::RecordingSettings {
            port: misa_config::DEFAULT_API_PORT,
            disable_audio: false,
            filter_music: true,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert_eq!(settings.port, 4040);
        assert!(settings.disable_audio);
        assert!(
            settings.filter_music,
            "absent CLI defaults must not overwrite app settings"
        );
    }

    #[test]
    fn test_audio_device_flag_enables_audio_over_persisted_disable() {
        // passing --audio-device must override a persisted
        // disable_audio:true, otherwise the device is set but audio stays off.
        let args = [
            "misa",
            "record",
            "--audio-device",
            "MacBook Pro Microphone (input)",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_audio: true,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            !settings.disable_audio,
            "an explicit --audio-device must re-enable audio"
        );
        assert_eq!(
            settings.audio_devices,
            vec!["MacBook Pro Microphone (input)".to_string()]
        );
        assert!(!settings.use_system_default_audio);
    }

    #[test]
    fn test_explicit_disable_audio_wins_over_audio_device() {
        // An explicit --disable-audio on the same invocation still wins.
        let args = [
            "misa",
            "record",
            "--audio-device",
            "mic",
            "--disable-audio",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_audio: false,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            settings.disable_audio,
            "explicit --disable-audio must override the implicit enable"
        );
    }

    #[test]
    fn test_no_audio_flags_preserve_persisted_disable_audio() {
        // Without any audio flag, a persisted disable_audio:true is untouched.
        let args = ["misa", "record", "--port", "4040"];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_audio: true,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            settings.disable_audio,
            "absent audio flags must not flip a persisted disable_audio"
        );
    }

    #[test]
    fn test_monitor_id_flag_enables_vision_over_persisted_disable() {
        // Same rule as for audio: passing --monitor-id must override a
        // persisted disable_vision:true, otherwise the monitor is set but
        // screen capture stays off.
        let args = ["misa", "record", "--monitor-id", "5"];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_vision: true,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            !settings.disable_vision,
            "an explicit --monitor-id must re-enable vision"
        );
        assert_eq!(settings.monitor_ids, vec!["5".to_string()]);
        assert!(!settings.use_all_monitors);
    }

    #[test]
    fn test_explicit_disable_vision_wins_over_monitor_id() {
        // An explicit --disable-vision on the same invocation still wins.
        let args = [
            "misa",
            "record",
            "--monitor-id",
            "5",
            "--disable-vision",
        ];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_vision: false,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            settings.disable_vision,
            "explicit --disable-vision must override the implicit enable"
        );
    }

    #[test]
    fn test_no_vision_flags_preserve_persisted_disable_vision() {
        // Without any monitor flag, a persisted disable_vision:true is untouched.
        let args = ["misa", "record", "--port", "4040"];
        let cli = Cli::try_parse_from(args).unwrap();
        let sources = record_sources(args);
        let mut settings = misa_config::RecordingSettings {
            disable_vision: true,
            ..Default::default()
        };

        match cli.command {
            Command::Record(args) => {
                args.apply_explicit_overrides(&mut settings, &sources);
            }
            _ => panic!("expected Record command"),
        }

        assert!(
            settings.disable_vision,
            "absent vision flags must not flip a persisted disable_vision"
        );
    }
}

#[cfg(test)]
mod fresh_install_settings_tests {
    use super::*;
    use clap::Parser;
    use clap::CommandFactory;

    fn record_args(argv: &[&str]) -> (RecordArgs, RecordArgSources) {
        let matches = Cli::command().try_get_matches_from(argv).unwrap();
        let sources = RecordArgSources::from_cli_matches(&matches);
        let Command::Record(args) = Cli::try_parse_from(argv).unwrap().command else {
            panic!("expected record")
        };
        (args, sources)
    }

    #[test]
    fn fresh_install_without_flags_uses_misa_defaults() {
        let (args, sources) = record_args(&["misa", "record"]);
        let settings = args.initial_settings(None, &sources);
        assert_eq!(settings, misa_config::RecordingSettings::default());
        assert!(settings.disable_keyboard_capture, "typed text must not be stored");
        assert!(settings.disable_clipboard_capture, "clipboard must not be stored");
    }

    #[test]
    fn fresh_install_applies_flags_that_were_passed() {
        let (args, sources) = record_args(&["misa", "record", "--disable-audio"]);
        let settings = args.initial_settings(None, &sources);
        assert!(settings.disable_audio);
        assert!(settings.disable_keyboard_capture);
    }
}
