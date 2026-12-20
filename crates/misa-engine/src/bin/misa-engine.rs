// Heap profiling (opt-in via --features heap-prof)
#[cfg(feature = "heap-prof")]
#[global_allocator]
static ALLOC: dhat::Alloc = dhat::Alloc;

use clap::{CommandFactory, FromArgMatches};
#[allow(unused_imports)]
use colored::Colorize;
use futures::pin_mut;
use port_check::is_local_ipv4_port_free;
#[cfg(target_os = "macos")]
use misa_audio::core::device::{
    get_cpal_device_and_config, AudioDevice, DeviceType, MACOS_OUTPUT_AUDIO_DEVICE_NAME,
};
use misa_audio::{
    core::device::resolve_audio_devices_for_capture, meeting_detector::MeetingDetector,
};
use misa_core::find_ffmpeg_path;
use misa_core::paths;
use misa_db::DatabaseManager;
use misa_engine::{
    cli::{
        audio::handle_audio_command,
        search::{handle_mcp_command, handle_search_command, handle_timeline_command},
        status::handle_status_command,
        vision::handle_vision_command,
        Cli, Command, RecordArgSources,
    },
    crash_log,
    high_fps_controller::HighFpsController,
    hot_frame_cache::HotFrameCache,
    start_meeting_watcher, start_power_manager, start_sleep_monitor, start_speaker_identification,
    start_ui_recording,
    vision_manager::{start_monitor_watcher, stop_monitor_watcher, VisionManager},
    watch_pid, ResourceMonitor, SCServer,
};
use misa_screen::monitor::list_monitors;
use std::{
    env, fs,
    ops::Deref,
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use tokio::{runtime::Handle, signal, sync::broadcast};
use tracing::{debug, error, info, warn};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{fmt, EnvFilter};
use tracing_subscriber::{prelude::__tracing_subscriber_SubscriberExt, Layer};

#[cfg(target_os = "macos")]
use tracing_oslog::OsLogger;

/// Set the file descriptor limit for the process.
/// This helps prevent "Too many open files" errors during heavy WebSocket/video usage.
#[cfg(unix)]
fn set_fd_limit() {
    use nix::libc;
    use std::env;

    // Check if a custom limit was set via environment variable
    let desired_limit: u64 = env::var("MISA_FD_LIMIT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8192); // Default to 8192 if not set

    // Get current limits
    let mut rlim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };

    unsafe {
        if libc::getrlimit(libc::RLIMIT_NOFILE, &mut rlim) == 0 {
            let current_soft = rlim.rlim_cur;
            let current_hard = rlim.rlim_max;

            // Only increase if current limit is lower than desired
            if current_soft < desired_limit {
                // Set new soft limit (capped by hard limit)
                let new_soft = std::cmp::min(desired_limit, current_hard);
                rlim.rlim_cur = new_soft;

                if libc::setrlimit(libc::RLIMIT_NOFILE, &rlim) == 0 {
                    eprintln!(
                        "increased file descriptor limit from {} to {} (hard limit: {})",
                        current_soft, new_soft, current_hard
                    );
                } else {
                    eprintln!(
                        "warning: failed to increase file descriptor limit (current: {}, requested: {})",
                        current_soft, new_soft
                    );
                }
            } else {
                // already sufficient — no need to log
            }
        } else {
            eprintln!("warning: failed to get current file descriptor limits");
        }
    }
}

#[cfg(not(unix))]
fn set_fd_limit() {
    // On Windows, file handle limits work differently and are generally not an issue
    // No action needed
}

#[cfg(target_os = "macos")]
async fn doctor_check_system_audio_capture() -> bool {
    let device = AudioDevice::new(
        MACOS_OUTPUT_AUDIO_DEVICE_NAME.to_string(),
        DeviceType::Output,
    );

    match get_cpal_device_and_config(&device).await {
        Ok(_) => {
            eprintln!("  system audio capture: ok");
            true
        }
        Err(e) => {
            let terminal = misa_core::permissions::detect_terminal();
            eprintln!("  system audio capture: failed");
            eprintln!("    ScreenCaptureKit could not open System Audio for this CLI session.");
            eprintln!(
                "    macOS grants CLI capture through the terminal app, not the misa app."
            );
            eprintln!(
                "    grant or re-toggle \"{}\" in System Settings > Privacy & Security > Screen & System Audio Recording, then fully restart it.",
                terminal
            );
            eprintln!(
                "    if you only need a workaround: misa record --experimental-coreaudio-system-audio"
            );
            eprintln!("    underlying error: {e}");
            false
        }
    }
}

#[cfg(not(target_os = "macos"))]
async fn doctor_check_system_audio_capture() -> bool {
    true
}

const DISPLAY: &str = r"
                                            _          
   __________________  ___  ____     ____  (_____  ___ 
  / ___/ ___/ ___/ _ \/ _ \/ __ \   / __ \/ / __ \/ _ \
 (__  / /__/ /  /  __/  __/ / / /  / /_/ / / /_/ /  __/
/____/\___/_/   \___/\___/_/ /_/  / .___/_/ .___/\___/ 
                                 /_/     /_/           

";

fn get_base_dir(custom_path: &Option<String>) -> anyhow::Result<PathBuf> {
    let default_path = paths::default_misa_data_dir();

    let base_dir = custom_path
        .as_ref()
        .map(PathBuf::from)
        .unwrap_or(default_path);
    let data_dir = base_dir.join("data");

    fs::create_dir_all(&data_dir)?;
    paths::ensure_spotlight_excluded(&base_dir);
    Ok(base_dir)
}

fn setup_logging(local_data_dir: &PathBuf, debug: bool) -> anyhow::Result<WorkerGuard> {
    let file_appender = misa_engine::logging::SizedRollingWriter::builder()
        .directory(local_data_dir)
        .prefix("misa")
        .suffix("log")
        .max_file_size(50 * 1024 * 1024) // 50 MB per file
        .max_total_size(200 * 1024 * 1024) // 200 MB total across all log files
        .build()?;

    let (file_writer, guard) = tracing_appender::non_blocking(file_appender);

    let make_env_filter = || {
        let filter = EnvFilter::from_default_env()
            .add_directive("tokio=debug".parse().unwrap())
            .add_directive("runtime=debug".parse().unwrap())
            .add_directive("info".parse().unwrap())
            .add_directive("tokenizers=error".parse().unwrap())
            .add_directive("rusty_tesseract=error".parse().unwrap())
            .add_directive("symphonia=error".parse().unwrap())
            .add_directive("hf_hub=error".parse().unwrap())
            .add_directive("whisper_rs=error".parse().unwrap())
            .add_directive("audiopipe=warn".parse().unwrap())
            // ORT (ONNX Runtime) is extremely chatty at INFO — emits hundreds
            // of "Reserving memory in BFCArena", "GraphTransformer modified",
            // "Saving initialized tensors" lines per session init. Suppress
            // unless the user asks for real issues (warn+) or overrides via
            // MISA_LOG=ort=info.
            .add_directive("ort=warn".parse().unwrap());

        // xcap probes stale monitor / window IDs on every refresh and emits
        // ERROR-level lines for IDs that don't exist (e.g. ImplMonitor::new(8)
        // failed after a display was unplugged). Hundreds per session, all
        // benign, and they crowd out real errors in user feedback logs.
        // Silence on every platform — was previously windows-only, but the
        // same spam happens on macOS (Core Graphics display IDs persist after
        // disconnect) and on Linux X11.
        let filter = filter
            .add_directive("xcap::platform::impl_window=off".parse().unwrap())
            .add_directive("xcap::platform::impl_monitor=off".parse().unwrap())
            .add_directive("xcap::platform::utils=off".parse().unwrap());

        let filter = env::var("MISA_LOG")
            .unwrap_or_default()
            .split(',')
            .filter(|s| !s.is_empty())
            .fold(filter, |filter, module_directive| {
                match module_directive.parse() {
                    Ok(directive) => filter.add_directive(directive),
                    Err(e) => {
                        eprintln!(
                            "warning: invalid log directive '{}': {}",
                            module_directive, e
                        );
                        filter
                    }
                }
            });

        if debug {
            filter.add_directive("misa=debug".parse().unwrap())
        } else {
            filter
        }
    };

    let timer =
        tracing_subscriber::fmt::time::ChronoLocal::new("%Y-%m-%dT%H:%M:%S%.6fZ".to_string());

    let tracing_registry = tracing_subscriber::registry()
        .with(
            fmt::layer()
                .with_writer(std::io::stdout)
                .with_timer(timer.clone())
                .with_filter(make_env_filter()),
        )
        .with(
            fmt::layer()
                .with_writer(file_writer)
                .with_timer(timer)
                .with_filter(make_env_filter()),
        );

    #[cfg(target_os = "macos")]
    let tracing_registry = tracing_registry.with(OsLogger::new("dev.misa.app", "server"));

    #[cfg(feature = "debug-console")]
    let tracing_registry = tracing_registry.with(
        console_subscriber::spawn().with_filter(
            EnvFilter::from_default_env()
                .add_directive("tokio=trace".parse().unwrap())
                .add_directive("runtime=trace".parse().unwrap()),
        ),
    );

    tracing_registry.init();

    Ok(guard)
}

fn main() -> anyhow::Result<()> {
    // dhat heap profiler — must be the first thing in main.
    // Writes dhat-heap.json on drop (Ctrl+C / graceful exit).
    #[cfg(feature = "heap-prof")]
    let _profiler = dhat::Profiler::new_heap();

    // Set file descriptor limit early, before any resources are allocated
    set_fd_limit();

    let args = misa_engine::tray_menu::launch_args(env::args_os().collect());
    let matches = Cli::command().get_matches_from(args);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    // AppKit must own the main thread, so with the menu bar the recorder runs
    // on another thread, and the process ends when the recorder does.
    #[cfg(target_os = "macos")]
    if let Some(data_dir) = menu_bar_data_dir(&matches)? {
        std::thread::spawn(move || {
            let code = match runtime.block_on(run(matches)) {
                Ok(()) => 0,
                Err(e) => {
                    eprintln!("Error: {:?}", e);
                    1
                }
            };
            std::process::exit(code);
        });
        misa_engine::menu_bar::run(data_dir);
        return Ok(());
    }

    runtime.block_on(run(matches))
}

#[cfg(target_os = "macos")]
fn menu_bar_data_dir(matches: &clap::ArgMatches) -> anyhow::Result<Option<PathBuf>> {
    match Cli::from_arg_matches(matches)?.command {
        Command::Record(ref args) if args.menu_bar => Ok(Some(get_base_dir(&args.data_dir)?)),
        _ => Ok(None),
    }
}

#[tracing::instrument(skip(matches))]
async fn run(matches: clap::ArgMatches) -> anyhow::Result<()> {
    debug!("starting misa server");
    let record_arg_sources = RecordArgSources::from_cli_matches(&matches);
    let cli = Cli::from_arg_matches(&matches)?;

    // Dispatch subcommands — non-recording commands return early
    let record_args = match cli.command {
        Command::Status {
            json,
            ref data_dir,
            port,
        } => {
            let local_data_dir = get_base_dir(data_dir)?;
            let _log_guard = Some(setup_logging(&local_data_dir, false)?);
            handle_status_command(json, data_dir, port).await?;
            return Ok(());
        }
        Command::Search(ref args) => {
            handle_search_command(args).await?;
            return Ok(());
        }
        Command::Timeline(ref args) => {
            handle_timeline_command(args).await?;
            return Ok(());
        }
        // Stdout carries only MCP messages, so no logging is set up here.
        Command::Mcp(ref args) => {
            handle_mcp_command(args).await?;
            return Ok(());
        }
        Command::InstallSkills(ref args) => {
            misa_engine::cli::install_skills::handle_install_skills_command(args)?;
            return Ok(());
        }
        Command::Audio { ref subcommand } => {
            handle_audio_command(subcommand).await?;
            return Ok(());
        }
        Command::Vision { ref subcommand } => {
            handle_vision_command(subcommand).await?;
            return Ok(());
        }
        Command::Auth { ref subcommand } => {
            misa_engine::cli::auth::handle_auth_command(subcommand).await?;
            return Ok(());
        }
        Command::Db { ref subcommand } => {
            misa_engine::cli::db::handle_db_command(subcommand).await?;
            return Ok(());
        }
        Command::Backup {
            ref subcommand,
            ref data_dir,
        } => {
            misa_engine::cli::backup::handle_backup_command(subcommand, data_dir).await?;
            return Ok(());
        }
        Command::Export(ref args) => {
            misa_engine::cli::export::handle_export_command(args).await?;
            return Ok(());
        }
        Command::Doctor { ref data_dir, port } => {
            // Not get_base_dir: the doctor reports on the folder and must not
            // create it.
            let local_data_dir = data_dir
                .as_ref()
                .map(PathBuf::from)
                .unwrap_or_else(paths::default_misa_data_dir);
            let port = match port {
                Some(port) => port,
                None => misa_engine::local_api_client::resolve_api_port(&local_data_dir, None)
                    .unwrap_or(misa_config::DEFAULT_API_PORT),
            };
            eprintln!("misa doctor ({})", local_data_dir.display());
            eprintln!("=================");
            let facts = misa_engine::cli::doctor::gather_doctor_facts(
                &local_data_dir,
                port,
                &misa_engine::recorder_permissions::SystemPermissions,
            )
            .await;
            let (lines, facts_ok) = misa_engine::cli::doctor::render_doctor(&facts);
            for line in lines {
                eprintln!("{}", line);
            }
            let system_audio_ok = doctor_check_system_audio_capture().await;
            eprintln!();

            if facts_ok && system_audio_ok {
                eprintln!("all checks passed — ready to record");
            } else {
                eprintln!("some checks failed — fix the issues above before running misa");
                std::process::exit(1);
            }
            return Ok(());
        }
        Command::Record(args) => args,
    };

    let local_data_dir = get_base_dir(&record_args.data_dir)?;
    let local_data_dir_clone = local_data_dir.clone();
    #[cfg(unix)]
    let _instance_lock = {
        misa_engine::data_folder::make_private(&local_data_dir)?;
        misa_engine::data_folder::acquire_instance_lock(&local_data_dir).map_err(anyhow::Error::msg)?
    };

    // Build unified RecordingConfig from shared app settings plus explicit CLI args.
    let config = record_args
        .clone()
        .into_recording_config(local_data_dir.clone(), &record_arg_sources)
        .await?;

    // Store the guard in a variable that lives for the entire main function
    let _log_guard = Some(setup_logging(&local_data_dir, record_args.debug)?);

    // From here the menu bar reads and changes the running config.
    let live_config_rx = misa_engine::live_settings::publish_config(config.user_config.clone());
    misa_engine::live_settings::set_microphone_required(!config.disable_audio);

    // Crash diagnostics. Integrators embed this binary as a child process
    // inside their own wrapper (e.g. an Electron app) and, when it dies, see
    // only the exit code — never *why*. Install a panic hook that writes the
    // message + backtrace to last-panic.log so the parent can read the cause
    // after the process exits. Installed only on the Record path (the
    // long-running server; subcommands return earlier). Mirrors the desktop app's hook in
    // apps/misa-app-tauri/src-tauri/src/main.rs.
    {
        // Write to the resolved data dir (honors --data-dir) so the crash log
        // sits next to misa.log, and an embedder running with its own
        // --data-dir doesn't collide with the desktop app's
        // ~/.misa/last-panic.log (the app runs its engine in-process and
        // owns that file).
        let panic_dir = local_data_dir.clone();
        // A relaunch right after a crash is the common case: rotate last run's
        // log to .prev so we don't truncate the message we most need.
        crash_log::rotate_panic_log(&panic_dir);

        let default_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            // stderr first — the embedding parent usually pipes the child's
            // stderr, and unwinding into an extern "C" frame can turn into
            // panic_cannot_unwind → abort() and drop everything after this.
            eprintln!("PANIC: {}", info);

            let thread = std::thread::current();
            let thread_name = thread.name().unwrap_or("<unnamed>");
            let payload = if let Some(s) = info.payload().downcast_ref::<&str>() {
                s.to_string()
            } else if let Some(s) = info.payload().downcast_ref::<String>() {
                s.clone()
            } else {
                "unknown panic payload".to_string()
            };
            let location = info
                .location()
                .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
                .unwrap_or_default();

            // Orderly-shutdown noise: a background task (redact workers, etc.)
            // caught mid-poll while the tokio runtime tears down on quit. Not a
            // crash — don't record it where it would skew crash dashboards or
            // mislead the embedder into thinking the binary is unstable.
            if payload.contains("Tokio 1.x context was found, but it is being shutdown") {
                eprintln!(
                    "(suppressed tokio shutdown-time panic on thread '{}' at {})",
                    thread_name, location
                );
                return;
            }

            // force_capture ignores RUST_BACKTRACE — we always want the trace.
            let backtrace = std::backtrace::Backtrace::force_capture();
            let timestamp = chrono::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
            let record = format!(
                "[{}] PANIC on thread '{}' at {}: {}\n\nBacktrace:\n{}",
                timestamp, thread_name, location, payload, backtrace
            );

            eprintln!("{}", record);
            crash_log::write_panic_log(&panic_dir, &record);

            // Default hook last (prints the standard panic output).
            default_hook(info);
        }));
    }

    // Only require ffmpeg when audio recording is enabled. Vision-only recording
    // should not attempt network installs (important for offline / locked-down
    // Windows environments).
    if !config.disable_audio {
        let ffmpeg_path = find_ffmpeg_path();
        if ffmpeg_path.is_none() {
            // Try one more time, which might trigger the installation
            let ffmpeg_path = find_ffmpeg_path();
            if ffmpeg_path.is_none() {
                eprintln!(
                    "ffmpeg not found and installation failed. please install ffmpeg manually."
                );
                std::process::exit(1);
            }
        }
    } else {
        debug!("audio disabled; skipping ffmpeg preflight");
    }

    // Pre-flight permission check (macOS: trigger native prompts + poll until granted)
    {
        use misa_core::permissions;

        let need_screen = !config.disable_vision;
        let need_audio = !config.disable_audio;

        eprintln!("checking permissions...");

        // On macOS, trigger native OS permission prompts and poll until granted
        #[cfg(target_os = "macos")]
        {
            use cidre::av;

            // Trigger native prompts for undetermined permissions
            if need_screen {
                #[link(name = "CoreGraphics", kind = "framework")]
                extern "C" {
                    fn CGRequestScreenCaptureAccess() -> bool;
                }
                unsafe {
                    CGRequestScreenCaptureAccess();
                }
            }
            if need_audio {
                if let Ok(status) =
                    av::CaptureDevice::authorization_status_for_media_type(av::MediaType::audio())
                {
                    if status == av::AuthorizationStatus::NotDetermined {
                        // Fire-and-forget: triggers the native "Allow microphone" dialog
                        let mut block = cidre::blocks::SendBlock::new1(|_granted: bool| {});
                        let _ = av::CaptureDevice::request_access_for_media_type_ch(
                            av::MediaType::audio(),
                            &mut block,
                        );
                    }
                }
            }

            // Poll until required permissions are granted (timeout 120s)
            let start = std::time::Instant::now();
            let timeout = std::time::Duration::from_secs(120);
            let mut printed_waiting = false;

            loop {
                let perms = permissions::check_permissions();
                let screen_ok = !need_screen || perms.screen_recording.is_granted();
                let audio_ok = !need_audio || perms.microphone.is_granted();

                if screen_ok && audio_ok {
                    if need_screen {
                        eprintln!("  screen recording: ok");
                    }
                    if need_audio {
                        eprintln!("  microphone: ok");
                    }
                    if perms.accessibility.is_granted() {
                        eprintln!("  accessibility: ok");
                    } else {
                        eprintln!("  accessibility: missing (input capture disabled)");
                    }
                    break;
                }

                // With the menu bar the icon shows "needs permission", so
                // keep waiting rather than quit the app.
                if !record_args.menu_bar && start.elapsed() > timeout {
                    eprintln!("timed out waiting for permissions.");
                    if !permissions::preflight_check(need_screen, need_audio) {
                        std::process::exit(1);
                    }
                    break;
                }

                if !printed_waiting {
                    printed_waiting = true;
                    let terminal = permissions::detect_terminal();
                    if !screen_ok {
                        eprintln!(
                            "  screen recording: waiting — grant access to \"{}\"",
                            terminal
                        );
                    }
                    if !audio_ok {
                        eprintln!("  microphone: waiting — grant access to \"{}\"", terminal);
                    }
                    eprintln!("  (will continue automatically once permissions are granted)");
                }

                std::thread::sleep(std::time::Duration::from_secs(2));
            }
        }

        // Non-macOS: just do the standard check
        #[cfg(not(target_os = "macos"))]
        {
            if !permissions::preflight_check(need_screen, need_audio) {
                std::process::exit(1);
            }
        }
    }

    if !is_local_ipv4_port_free(config.port) {
        error!(
            "you're likely already running misa instance in a different environment, e.g. terminal/ide, close it and restart or use different port"
        );
        return Err(anyhow::anyhow!("port already in use"));
    }

    // Only enumerate monitors when vision is enabled — on macOS, calling
    // SCK's ShareableContent::current() triggers the "Currently Sharing"
    // indicator in Control Center even if we never capture a frame (#2897).
    let all_monitors = if config.disable_vision {
        Vec::new()
    } else {
        list_monitors().await
    };

    let audio_devices = if config.disable_audio {
        Vec::new()
    } else {
        resolve_audio_devices_for_capture(&config.audio_devices, config.use_system_default_audio)
            .await
    };

    if !config.disable_audio && audio_devices.is_empty() {
        warn!("no audio devices available.");
    }

    let audio_devices_clone = audio_devices.clone();

    let resource_monitor = ResourceMonitor::new();
    resource_monitor.start_monitoring(Duration::from_secs(30));

    let db = Arc::new(
        DatabaseManager::new(
            &format!("{}/db.sqlite", local_data_dir.to_string_lossy()),
            config.db_config.clone(),
        )
        .await
        .map_err(|e| {
            eprintln!("failed to initialize database: {:?}", e);
            e
        })?,
    );

    // Start sleep/wake monitor (macOS only)
    // This tracks sleep/wake events and checks if recording is degraded after wake
    // NOTE: must be started AFTER database init — the monitor spawns background
    // threads with ObjC run loops that segfault during process teardown if an
    // earlier init step (like DB) fails and the process exits.
    start_sleep_monitor(misa_engine::sleep_monitor::LocalHealthCheck {
        data_dir: local_data_dir.clone(),
        port: config.port,
    });

    // Start the permission monitor — polls OS permission state and emits
    // `permission_lost` / `permission_restored` on the shared event bus.
    // Capture modules emit loss events eagerly on OS errors; this task covers
    // accessibility transitions and confirms restorations across all three.
    let _permission_monitor_handle = misa_engine::permission_monitor::start();

    let db_server = db.clone();

    let warning_audio_transcription_engine_clone =
        format!("{:?}", config.audio_transcription_engine);
    let monitor_ids: Vec<u32> = if config.use_all_monitors || config.monitor_ids.is_empty() {
        all_monitors.iter().map(|m| m.id()).collect::<Vec<_>>()
    } else if config.monitor_ids == vec!["default"] {
        // "default" means primary monitor only — show all for display, VisionManager filters
        all_monitors.iter().map(|m| m.id()).collect::<Vec<_>>()
    } else {
        config
            .monitor_ids
            .iter()
            .filter_map(|s| s.parse::<u32>().ok())
            .collect()
    };

    let languages = config.languages.clone();

    let (shutdown_tx, _) = broadcast::channel::<()>(1);

    // Reset schedule pause flag before (optionally) starting the monitor.
    // Ensures a clean state on every startup.
    misa_engine::schedule_monitor::reset_schedule_paused();

    // Start work-hours schedule monitor if enabled
    if config.schedule_enabled {
        misa_engine::schedule_monitor::start_schedule_monitor(
            config.schedule_rules.clone(),
            shutdown_tx.subscribe(),
        );
        info!("work-hours schedule monitor started");
    }

    let vision_handle = Handle::current();

    let db_clone = Arc::clone(&db);
    let output_path_clone = Arc::new(local_data_dir.join("data").to_string_lossy().into_owned());
    let shutdown_tx_clone = shutdown_tx.clone();

    let ignored_windows_clone = config.ignored_windows.clone();
    let included_windows_clone = config.included_windows.clone();
    // Create UI recorder config early before cli is moved
    let ui_recorder_config = config.to_ui_recorder_config();

    // Meeting detection uses app focus + audio RMS only (no transcription needed).
    // It still needs audio capture enabled; otherwise the UI scanner has no useful
    // consumer and can add idle CPU.
    let meeting_detector: Option<Arc<MeetingDetector>> = if config.disable_audio {
        info!("meeting detector disabled because audio capture is disabled");
        None
    } else if config.disable_meeting_detector {
        info!("meeting detector disabled via --disable-meeting-detector");
        None
    } else {
        let detector = Arc::new(MeetingDetector::new());
        info!("meeting detector enabled — independent of transcription mode");
        Some(detector)
    };

    let mut audio_manager_builder = config.to_audio_manager_builder(
        PathBuf::from(output_path_clone.clone().to_string()),
        audio_devices,
    );

    if let Some(ref detector) = meeting_detector {
        audio_manager_builder = audio_manager_builder.meeting_detector(detector.clone());
    }

    // Create shared hot frame cache for zero-DB timeline reads.
    // Created BEFORE audio manager so we can wire up the transcription callback.
    let hot_frame_cache = Arc::new(HotFrameCache::new());

    let audio_manager = match audio_manager_builder.build(db.clone()).await {
        Ok(mut manager) => {
            // Wire up audio → hot cache: push new transcriptions so the WS
            // streaming handler can attach audio to live frames. Skipped when the
            // timeline is disabled (the cache is only read by the timeline).
            if !config.disable_timeline {
                let cache = hot_frame_cache.clone();
                let rt = tokio::runtime::Handle::current();
                // Use the actual capture time (when audio was recorded), not Utc::now().
                // In smart/batch mode, transcription can be deferred by minutes — using
                // Utc::now() would place audio far from the frames it belongs to.
                manager.set_on_transcription_insert(std::sync::Arc::new(move |info| {
                    let cache = cache.clone();
                    let ts = chrono::DateTime::from_timestamp(info.capture_timestamp as i64, 0)
                        .unwrap_or_else(chrono::Utc::now);
                    rt.spawn(async move {
                        use misa_engine::hot_frame_cache::HotAudio;
                        cache
                            .push_audio(HotAudio {
                                audio_chunk_id: info.audio_chunk_id,
                                timestamp: ts,
                                transcription: info.transcription.into(),
                                device_name: info.device_name.into(),
                                is_input: info.is_input,
                                audio_file_path: info.audio_file_path.into(),
                                duration_secs: info.duration_secs,
                                start_time: info.start_time,
                                end_time: info.end_time,
                                speaker_id: info.speaker_id,
                                speaker_name: None,
                            })
                            .await;
                    });
                }));
            }
            Arc::new(manager)
        }
        Err(e) => {
            error!("{e}");
            return Ok(());
        }
    };

    // Create shared pipeline metrics (used by recording + health endpoint)
    let vision_metrics = Arc::new(misa_screen::PipelineMetrics::new());

    // Start power manager — polls battery/thermal state and broadcasts profile changes
    let power_manager = start_power_manager();

    // Start background snapshot compaction (JPEG → MP4) unless explicitly disabled.
    // Skipping the worker avoids the ffmpeg H.265 encoding load for users who don't
    // need the MP4 timeline UI (task-mining tools, headless analysis pipelines, etc.).
    if !config.disable_snapshot_compaction {
        misa_engine::start_snapshot_compaction(
            db.clone(),
            config.video_quality.clone(),
            shutdown_tx.subscribe(),
            power_manager.clone(),
            Some(hot_frame_cache.clone()),
        );
    } else {
        info!("snapshot compaction disabled via --disable-snapshot-compaction");
    }

    // Build the shared high-FPS controller once. Same instance feeds the
    // VisionManager (so each capture loop reacts on the next tick) and the
    // SCServer (so HTTP toggles, the tray menu, and pipes can all hit it
    // without an engine restart). Seed from the persisted RecordingSettings
    // so a user who already toggled the auto-mode preference keeps it.
    let high_fps_controller = Arc::new(HighFpsController::new(
        meeting_detector.clone(),
        config.hd_recording_default,
        config.hd_recording_interval_ms,
    ));

    // Wire `meeting_ended` → controller.handle_meeting_ended so a
    // meeting-bound session auto-stops when the call ends. Without this,
    // the only safety net is the 4-hour hard cap.
    {
        let controller = high_fps_controller.clone();
        tokio::spawn(async move {
            use futures::StreamExt;
            let mut sub =
                misa_events::subscribe_to_event::<serde_json::Value>("meeting_ended");
            while let Some(event) = sub.next().await {
                let meeting_id = event
                    .data
                    .get("meeting_id")
                    .and_then(|v| v.as_i64())
                    .or_else(|| event.data.get("id").and_then(|v| v.as_i64()));
                if let Some(id) = meeting_id {
                    controller.handle_meeting_ended(id);
                }
            }
        });
    }

    // On every `meeting_started`:
    //   1. Always upgrade any active PrewarmPending session to Meeting{id}
    //      so the user gets full call coverage instead of the 1hr clip.
    //      Safe regardless of default_mode — only PrewarmPending sessions
    //      are upgraded; explicit timers and existing meeting bindings
    //      are left alone.
    //   2. If default_mode = Always AND no session is pending an upgrade,
    //      auto-start a meeting-bound session.
    //   Ask mode is handled by the desktop shell (it adds a "+ HD" action
    //   to the existing notification).
    {
        let controller = high_fps_controller.clone();
        tokio::spawn(async move {
            use futures::StreamExt;
            let mut sub =
                misa_events::subscribe_to_event::<serde_json::Value>("meeting_started");
            while let Some(event) = sub.next().await {
                let meeting_id = event
                    .data
                    .get("meeting_id")
                    .and_then(|v| v.as_i64())
                    .or_else(|| event.data.get("id").and_then(|v| v.as_i64()));
                let Some(id) = meeting_id else { continue };

                // Step 1: prewarm-pending upgrade is universal.
                controller.try_upgrade_pending_to_meeting(id);

                // Step 2: auto-start only for Always mode AND only if the
                // upgrade above didn't already bind a session.
                let snap = controller.snapshot();
                if !matches!(
                    snap.default_mode,
                    misa_engine::high_fps_controller::DefaultMode::Always
                ) {
                    continue;
                }
                let already_bound = matches!(
                    snap.kind,
                    Some(misa_engine::high_fps_controller::SessionKind::Meeting { .. })
                );
                if !already_bound {
                    controller.start_meeting_session(id);
                }
            }
        });
    }

    // Create VisionManager for event-driven capture on all monitors
    let (handle, capture_trigger_tx, input_activity, linker_tx) = if !config.disable_vision {
        let vision_config =
            config.to_vision_manager_config(output_path_clone.to_string(), vision_metrics.clone());
        // Hot frame cache is only consumed by the timeline streaming endpoint;
        // skip frame buffering when the timeline is disabled.
        let hot_cache_for_capture = if config.disable_timeline {
            None
        } else {
            Some(hot_frame_cache.clone())
        };
        let vision_manager = Arc::new(
            VisionManager::new(vision_config, db_clone.clone(), vision_handle.clone())
                .with_hot_frame_cache(hot_cache_for_capture)
                .with_power_profile(power_manager.subscribe())
                .with_high_fps_controller(high_fps_controller.clone()),
        );

        // Get the broadcast trigger sender BEFORE moving the VisionManager into
        // the spawned task. This sender is passed to start_ui_recording so UI
        // events (clicks, app switches, clipboard) trigger captures.
        let trigger_tx = vision_manager.trigger_sender();
        // Same idea for the frame-linker channel: shared between the
        // recorder (sends EventPersisted after batch flush) and each
        // capture loop (sends FrameCaptured after a successful capture).
        let linker_tx = vision_manager.linker_sender();
        let input_activity = vision_manager.input_activity();

        let vm_clone = vision_manager.clone();
        let audio_manager_for_drm = if !config.disable_audio {
            Some((*audio_manager).clone())
        } else {
            None
        };
        let shutdown_tx_clone2 = shutdown_tx_clone.clone();
        let runtime = &tokio::runtime::Handle::current();
        let h = runtime.spawn(async move {
            let mut shutdown_rx = shutdown_tx_clone2.subscribe();

            // Start VisionManager
            if let Err(e) = vm_clone.start().await {
                error!("Failed to start VisionManager: {:?}", e);
                return;
            }

            // Start MonitorWatcher for dynamic detection (with audio DRM pause support)
            if let Err(e) = start_monitor_watcher(vm_clone.clone(), audio_manager_for_drm).await {
                error!("Failed to start monitor watcher: {:?}", e);
            }

            // Wait for shutdown signal
            let _ = shutdown_rx.recv().await;
            info!("received shutdown signal for VisionManager");

            // Stop monitor watcher and VisionManager
            let _ = stop_monitor_watcher().await;
            if let Err(e) = vm_clone.shutdown().await {
                error!("Error shutting down VisionManager: {:?}", e);
            }
        });
        (h, Some(trigger_tx), Some(input_activity), Some(linker_tx))
    } else {
        // Vision disabled — spawn a pending task so `handle` never completes
        // (otherwise the no-op future wins the tokio::select! race and shuts down the server)
        (tokio::spawn(std::future::pending::<()>()), None, None, None)
    };

    // Manual meeting lock read by the meeting persister; a manually started
    // meeting suppresses auto-detection transitions.
    let manual_meeting: std::sync::Arc<tokio::sync::RwLock<Option<i64>>> =
        std::sync::Arc::new(tokio::sync::RwLock::new(None));

    let api_token = misa_engine::api_token::load_or_create_token(&local_data_dir)?;
    info!(
        "API server listening on 127.0.0.1:{} (localhost only); `misa auth token` prints the token",
        config.port
    );

    let mut server = SCServer::new(
        db_server,
        config.port,
        config.disable_vision,
        config.disable_audio,
        audio_manager.clone(),
        api_token,
    );
    server.vision_metrics = vision_metrics;
    server.audio_metrics = audio_manager.metrics.clone();

    let encryption_requested =
        config.encrypt_secrets || misa_secrets::is_encryption_requested(&local_data_dir);

    // print misa in gradient
    println!("\n\n{}", DISPLAY.truecolor(147, 112, 219).bold());
    println!(
        "\n{}",
        "power AI by everything you've seen, said or heard"
            .bright_yellow()
            .italic()
    );
    println!(
        "{}\n\n",
        "open source | runs locally | developer friendly".bright_green()
    );

    println!("┌────────────────────────┬────────────────────────────────────┐");
    println!("│ setting                │ value                              │");
    println!("├────────────────────────┼────────────────────────────────────┤");
    println!(
        "│ audio chunk duration   │ {:<34} │",
        format!("{} seconds", config.audio_chunk_duration)
    );
    println!("│ port                   │ {:<34} │", config.port);
    println!("│ audio disabled         │ {:<34} │", config.disable_audio);
    println!("│ vision disabled        │ {:<34} │", config.disable_vision);
    println!(
        "│ pause on DRM content   │ {:<34} │",
        config.pause_on_drm_content
    );
    println!(
        "│ audio engine           │ {:<34} │",
        format!("{:?}", warning_audio_transcription_engine_clone)
    );
    println!("│ vad engine             │ {:<34} │", "Silero");
    println!(
        "│ data directory         │ {:<34} │",
        local_data_dir_clone.display()
    );
    println!("│ debug mode             │ {:<34} │", record_args.debug);
    println!(
        "│ use all monitors       │ {:<34} │",
        config.use_all_monitors
    );
    println!(
        "│ ignored windows        │ {:<34} │",
        format_cell(&format!("{:?}", &ignored_windows_clone), VALUE_WIDTH)
    );
    println!(
        "│ included windows       │ {:<34} │",
        format_cell(&format!("{:?}", &included_windows_clone), VALUE_WIDTH)
    );
    println!(
        "│ auto-destruct pid      │ {:<34} │",
        record_args.auto_destruct_pid.unwrap_or(0)
    );
    println!(
        "│ encrypt secrets        │ {:<34} │",
        if encryption_requested {
            "enabled (--encrypt-secrets)"
        } else {
            "disabled"
        }
    );
    let keep_days = |days: Option<u32>| days.map_or("forever".to_string(), |d| format!("{d} days"));
    println!(
        "│ keep media             │ {:<34} │",
        keep_days(config.user_config.keep_media_days.days())
    );
    println!(
        "│ keep text              │ {:<34} │",
        keep_days(config.user_config.keep_text_days.days())
    );

    const VALUE_WIDTH: usize = 34;

    // Function to truncate and pad strings
    fn format_cell(s: &str, width: usize) -> String {
        if s.len() > width {
            let mut max_pos = 0;
            for (i, c) in s.char_indices() {
                if i + c.len_utf8() > width - 3 {
                    break;
                }
                max_pos = i + c.len_utf8();
            }

            format!("{}...", &s[..max_pos])
        } else {
            format!("{:<width$}", s, width = width)
        }
    }

    // Add languages section
    println!("├────────────────────────┼────────────────────────────────────┤");
    println!("│ languages              │                                    │");
    const MAX_ITEMS_TO_DISPLAY: usize = 5;

    if config.languages.is_empty() {
        println!("│ {:<22} │ {:<34} │", "", "all languages");
    } else {
        let total_languages = config.languages.len();
        for (_, language) in languages.iter().enumerate().take(MAX_ITEMS_TO_DISPLAY) {
            let language_str = format!("id: {}", language);
            let formatted_language = format_cell(&language_str, VALUE_WIDTH);
            println!("│ {:<22} │ {:<34} │", "", formatted_language);
        }
        if total_languages > MAX_ITEMS_TO_DISPLAY {
            println!(
                "│ {:<22} │ {:<34} │",
                "",
                format!("... and {} more", total_languages - MAX_ITEMS_TO_DISPLAY)
            );
        }
    }

    // Add monitors section
    println!("├────────────────────────┼────────────────────────────────────┤");
    println!("│ monitors               │                                    │");

    if config.disable_vision {
        println!("│ {:<22} │ {:<34} │", "", "vision disabled");
    } else if monitor_ids.is_empty() {
        println!("│ {:<22} │ {:<34} │", "", "no monitors available");
    } else {
        let total_monitors = monitor_ids.len();
        for (_, monitor) in monitor_ids.iter().enumerate().take(MAX_ITEMS_TO_DISPLAY) {
            let monitor_str = format!("id: {}", monitor);
            let formatted_monitor = format_cell(&monitor_str, VALUE_WIDTH);
            println!("│ {:<22} │ {:<34} │", "", formatted_monitor);
        }
        if total_monitors > MAX_ITEMS_TO_DISPLAY {
            println!(
                "│ {:<22} │ {:<34} │",
                "",
                format!("... and {} more", total_monitors - MAX_ITEMS_TO_DISPLAY)
            );
        }
    }

    // Audio devices section
    println!("├────────────────────────┼────────────────────────────────────┤");
    println!("│ audio devices          │                                    │");

    if config.disable_audio {
        println!("│ {:<22} │ {:<34} │", "", "disabled");
    } else if audio_devices_clone.is_empty() {
        println!("│ {:<22} │ {:<34} │", "", "no devices available");
    } else {
        let total_devices = audio_devices_clone.len();
        for (_, device) in audio_devices_clone
            .iter()
            .enumerate()
            .take(MAX_ITEMS_TO_DISPLAY)
        {
            let device_str = device.deref().to_string();
            let formatted_device = format_cell(&device_str, VALUE_WIDTH);

            println!("│ {:<22} │ {:<34} │", "", formatted_device);
        }
        if total_devices > MAX_ITEMS_TO_DISPLAY {
            println!(
                "│ {:<22} │ {:<34} │",
                "",
                format!("... and {} more", total_devices - MAX_ITEMS_TO_DISPLAY)
            );
        }
    }
    println!("└────────────────────────┴────────────────────────────────────┘");

    println!(
        "{}",
        "you are using local processing. all your data stays on your computer.\n".bright_green()
    );

    // Add changelog link
    println!(
        "\n{}",
        "check latest changes here: https://github.com/misa/misa/releases"
            .bright_blue()
            .italic()
    );

    // Audio is recorded only during calls: the gate starts audio capture when
    // the meeting detector reports a call and stops it when the call ends or
    // recording is paused.
    if let (false, Some(detector)) = (config.disable_audio, meeting_detector.clone()) {
        let capture = misa_engine::call_audio_gate::AudioCapture {
            audio_manager: audio_manager.clone(),
            pause_on_drm_content: config.pause_on_drm_content,
        };
        tokio::spawn(misa_engine::call_audio_gate::run_call_audio_gate(
            detector,
            capture,
            misa_engine::call_audio_gate::CALL_CHECK_INTERVAL,
            misa_engine::live_settings::recording_paused,
        ));
    } else if !config.disable_audio {
        info!("audio stays off: it records only during calls and the meeting detector is disabled");
    }

    // Start UI event recording (database recording of accessibility events)
    let ui_recorder_handle = {
        if ui_recorder_config.enabled {
            info!("starting UI event capture");
            match start_ui_recording(
                db.clone(),
                ui_recorder_config,
                capture_trigger_tx,
                input_activity,
                linker_tx,
                config.ignored_windows.clone(),
                true, // CLI: show native TCC dialogs for accessibility + input monitoring
            )
            .await
            {
                Ok(handle) => Some(handle),
                Err(e) => {
                    error!("failed to start UI event recording: {}", e);
                    None
                }
            }
        } else {
            debug!("UI event capture is disabled");
            None
        }
    };

    // Start v2 meeting detection (UI scanning for call controls) when audio is enabled.
    let _meeting_watcher_handle = if let Some(meeting_detector) = meeting_detector.clone() {
        let v2_in_meeting = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        Some(start_meeting_watcher(
            db.clone(),
            v2_in_meeting,
            manual_meeting.clone(),
            shutdown_tx.subscribe(),
            Some(meeting_detector),
            true,
            config.ignored_meeting_apps.clone(),
        ))
    } else {
        info!("meeting watcher skipped because audio capture is disabled");
        None
    };

    // Start calendar-assisted speaker identification
    let _speaker_id_handle = start_speaker_identification(db.clone(), config.user_name.clone());

    // Periodic WAL checkpoint to prevent unbounded WAL growth
    db.start_wal_maintenance();

    let server_future = server.start();
    pin_mut!(server_future);

    let retention_limits =
        misa_engine::retention::RetentionLimits::from_user_config(&config.user_config);
    info!("local retention: {:?}", retention_limits);
    misa_engine::retention::start_retention(db.clone(), live_config_rx);

    let notes_runner = config.user_config.notes_runner;
    if notes_runner == misa_config::NotesRunner::None {
        info!("note jobs: off (notes runner none)");
    } else {
        let records = misa_engine::daily_records::DailyRecords(
            misa_engine::local_api_client::LocalApiClient::over_http(
                local_data_dir.clone(),
                config.port,
            )?,
        );
        let _note_jobs = misa_jobs::start(
            misa_jobs::JobSettings {
                data_dir: local_data_dir.clone(),
                config_runner: notes_runner,
                programs: misa_jobs::RunnerPrograms::default(),
                timeout: misa_jobs::RUNNER_TIMEOUT,
            },
            Arc::new(records),
        );
    }

    // Spawn the async PII reconciliation worker (issue #3185).
    // Off by default — only runs when `--async-pii-redaction` is set.
    // The capture path is unaffected either way.
    if !config.async_pii_redaction {
        info!(
            "text-PII worker skipped at startup — async_pii_redaction=false"
        );
    }
    if config.async_pii_redaction {
        use misa_redact::{
            pipeline::Pipeline,
            worker::{Worker, WorkerConfig, ALL_TARGET_TABLES},
            Redactor, TextRedactionPolicy,
        };
        use std::sync::Arc;

        info!("starting async PII reconciliation worker (destructive overwrite of source columns)");

        // Pattern rules only. The model-based text redactors were left out:
        // their licences or model sources do not allow an MIT release.
        let pool = db.pool.clone();
        let labels = config.pii_redaction_labels.clone();
        tokio::spawn(async move {
            let policy = TextRedactionPolicy::from_labels(&labels);
            let pipeline = Pipeline::regex_only_with_policy(policy);
            let pipeline_arc = Arc::new(pipeline) as Arc<dyn Redactor>;

            let worker_cfg = WorkerConfig {
                tables: ALL_TARGET_TABLES.to_vec(),
                ..Default::default()
            };
            let _worker_handle = Worker::new(pool, pipeline_arc, worker_cfg).spawn();
            // The worker runs for the lifetime of the engine. We don't
            // join its handle — when the process exits the runtime
            // tears down the task. If we ever want graceful shutdown
            // (drain in-flight HTTP calls), wire `_worker_handle` into
            // the shutdown_tx flow.
        });
    }

    // Add auto-destruct watcher
    if let Some(pid) = record_args.auto_destruct_pid {
        info!("watching pid {} for auto-destruction", pid);
        let shutdown_tx_clone = shutdown_tx.clone();
        tokio::spawn(async move {
            // sleep for 1 seconds
            tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            if watch_pid(pid).await {
                info!("Watched pid ({}) has stopped, initiating shutdown", pid);
                let _ = shutdown_tx_clone.send(());
            }
        });
    }

    let stop_requested = async {
        tokio::select! {
            _ = signal::ctrl_c() => "ctrl+c",
            _ = misa_engine::live_settings::quit_requested() => "quit from the menu bar",
        }
    };
    pin_mut!(stop_requested);

    tokio::select! {
        _ = handle => info!("recording completed"),
        result = &mut server_future => {
            match result {
                Ok(_) => info!("server stopped normally"),
                Err(e) => error!("server stopped with error: {:?}", e),
            }
        }
        reason = stop_requested => {
            info!("received {}, initiating shutdown", reason);
            audio_manager.shutdown().await?;
            // Stop UI recorder if running
            if let Some(ref handle) = ui_recorder_handle {
                info!("stopping UI event capture");
                handle.stop();
            }
            let _ = shutdown_tx.send(());
        }
    }

    // Wait for UI recorder to finish
    if let Some(handle) = ui_recorder_handle {
        handle.join().await;
    }

    tokio::task::block_in_place(|| {
        drop(audio_manager);
    });

    info!("shutdown complete");

    Ok(())
}
