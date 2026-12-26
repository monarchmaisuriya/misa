pub mod agent_reads;
pub mod assist;
pub mod assist_control;
pub mod assist_overlay;
pub mod assist_provider;
pub mod api_token;
mod auto_destruct;
pub mod calendar_speaker_id;
pub mod call_audio_gate;
pub mod chat;
pub mod cli;
pub mod core;
pub mod crash_log;
pub mod drm_detector;
pub mod event_driven_capture;
pub mod focus_aware_controller;
pub mod focus_tracker;
pub mod frame_linker;
pub mod frame_linker_actor;
pub mod hot_frame_cache;
#[cfg(unix)]
pub mod daily_records;
pub mod data_folder;
#[cfg(target_os = "macos")]
pub mod data_facts;
pub mod data_unlock;
#[cfg(target_os = "macos")]
pub mod seal_old_files;
#[cfg(target_os = "macos")]
pub mod user_presence;
pub mod notifications;
pub mod call_summary;
pub mod goals;
pub mod objectives;
pub mod followup;
pub mod memory_notes;
pub mod skill_draft;
pub mod live_settings;
pub mod local_api_client;
#[cfg(target_os = "macos")]
pub mod login_item;
pub mod logging;
pub mod mcp_server;
pub mod meaning_process;
pub mod meaning_worker;
pub mod meeting_detector;
pub mod meeting_export;
pub mod meeting_persister;
pub mod meeting_watcher;
#[cfg(target_os = "macos")]
pub mod menu_bar;
pub mod permission_monitor;
pub mod voice;
#[cfg(target_os = "macos")]
pub mod voice_routing;
#[cfg(target_os = "macos")]
mod voice_providers;
pub mod shortcuts;
pub mod clipboard;
pub mod selection;
pub mod snippets;
pub mod popups;
pub mod writing;
pub mod permission_watch;
pub mod outside_plugins;
pub mod plugins;
pub mod power;
pub mod recorder_permissions;
pub mod recording_config;
mod resource_monitor;
pub mod retention;
pub mod routes;
pub mod schedule_monitor;
pub mod server;
pub mod shared_meaning_model;
pub mod sleep_monitor;
pub mod snapshot_compaction;
pub mod tray_menu;
pub mod window_launch;
pub mod ui_recorder;
// Exposed publicly so the commercial `misa-sdk` (misa/sdk repo)
// can wrap `start_ffmpeg_process` / `write_frame_to_ffmpeg` /
// `finish_ffmpeg_process` without re-implementing the encoder pipeline.
pub mod video;
pub mod video_cache;
pub mod video_utils;
pub mod vision_manager;
pub use auto_destruct::watch_pid;
pub use axum::Json as JsonResponse;
pub use cli::Cli;
pub use recording_config::RecordingConfig;

pub use calendar_speaker_id::start_speaker_identification;
pub use meeting_watcher::start_meeting_watcher;
pub use power::{start_power_manager, start_power_manager_with_pref, PowerManagerHandle};
pub use resource_monitor::{ResourceMonitor, RestartSignal};
pub use misa_core::Language;
pub use server::health_check_handler as health_check;
pub use server::AppState;
pub use server::ContentItem;
pub use server::HealthCheckResponse;
pub use server::PaginatedResponse;
pub use server::SCServer;
pub use sleep_monitor::start_sleep_monitor;
pub use snapshot_compaction::start_snapshot_compaction;
pub use ui_recorder::{start_ui_recording, UiRecorderConfig, UiRecorderHandle};
pub use video::{video_quality_to_crf, video_quality_to_jpeg_q, video_quality_to_preset};
pub mod voice_history;
