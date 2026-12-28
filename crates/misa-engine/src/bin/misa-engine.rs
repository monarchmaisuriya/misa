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
    hot_frame_cache::HotFrameCache,
    plugins::{abort_when_stopped, run_until_stopped, start_service, AbortOnDrop, EngineRegistry, ServicePlugin},
    meaning_worker::start_meaning_worker,
    shared_meaning_model::{MeaningSearch, SharedMeaningModel},
    start_meeting_watcher, start_power_manager, start_sleep_monitor, start_speaker_identification,
    start_ui_recording,
    vision_manager::{
        run_until_shutdown, start_monitor_watcher, stop_monitor_watcher, VisionManager,
    },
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
                "    macOS grants CLI capture through the terminal app, not the Misa app."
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

fn get_base_dir(custom_path: &Option<String>) -> anyhow::Result<PathBuf> {
    let base_dir = paths::data_dir_from(custom_path.as_deref())?;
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
            .add_directive("rusty_tesseract=error".parse().unwrap())
            .add_directive("symphonia=error".parse().unwrap())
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

    let timer = LocalLogTime;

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

    #[cfg(target_os = "macos")]
    if env::args_os().nth(1).as_deref() == Some(misa_engine::voice_routing::MUTE_ARG.as_ref()) {
        return misa_engine::voice_routing::hold_mute();
    }

    if env::args_os().nth(1).as_deref() == Some(misa_engine::permission_watch::PRINT_MISSING_ARG.as_ref()) {
        misa_engine::permission_watch::print_missing();
        return Ok(());
    }

    if let Some(result) = misa_engine::meaning_process::run_job(&env::args_os().collect::<Vec<_>>()) {
        return result;
    }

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
            misa_audio::transcription::whisper::quit::set_exit_code(code);
            std::process::exit(code);
        });
        misa_engine::menu_bar::run(data_dir);
        return Ok(());
    }

    let result = runtime.block_on(run(matches));
    #[cfg(target_os = "macos")]
    if result.is_err() {
        misa_audio::transcription::whisper::quit::set_exit_code(1);
    }
    result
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
    debug!("starting Misa server");
    let record_arg_sources = RecordArgSources::from_cli_matches(&matches);
    let cli = Cli::from_arg_matches(&matches)?;

    #[cfg(target_os = "macos")]
    if let Some(reason) = misa_engine::cli::owner_confirmation_reason(&cli.command) {
        misa_engine::user_presence::confirm_owner(reason)?;
    }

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
        // It never reads the data key: every tool, get_note included, is
        // answered by the running Misa, so agent sessions cause no keychain
        // prompt.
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
        Command::Plugins { ref data_dir, port } => {
            let dir = data_dir.as_ref().map(PathBuf::from).unwrap_or_else(paths::default_misa_data_dir);
            misa_engine::cli::plugins_jobs::handle_plugins_command(&dir, port).await?;
            return Ok(());
        }
        Command::Jobs { failed, ref data_dir, port } => {
            let dir = data_dir.as_ref().map(PathBuf::from).unwrap_or_else(paths::default_misa_data_dir);
            misa_engine::cli::plugins_jobs::handle_jobs_command(&dir, port, failed).await?;
            return Ok(());
        }
        Command::Auth { ref subcommand } => {
            misa_engine::cli::auth::handle_auth_command(subcommand).await?;
            return Ok(());
        }
        Command::Key { ref subcommand } => {
            misa_engine::cli::key::handle_key_command(subcommand, &paths::default_misa_data_dir()).await?;
            return Ok(());
        }
        Command::Db { ref subcommand } => {
            #[cfg(target_os = "macos")]
            misa_engine::data_unlock::unlock_for_reading(&paths::default_misa_data_dir())?;
            misa_engine::cli::db::handle_db_command(subcommand).await?;
            return Ok(());
        }
        Command::Backup {
            ref subcommand,
            ref data_dir,
        } => {
            #[cfg(target_os = "macos")]
            misa_engine::data_unlock::unlock_for_reading(&paths::data_dir_from(data_dir.as_deref())?)?;
            misa_engine::cli::backup::handle_backup_command(subcommand, data_dir).await?;
            return Ok(());
        }
        Command::Export(ref args) => {
            #[cfg(target_os = "macos")]
            misa_engine::data_unlock::unlock_for_reading(&paths::default_misa_data_dir())?;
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
            // While Misa runs it reads the database facts with the key it
            // holds, so the doctor doesn't read the keychain and ask for the
            // login password. A keychain that cannot be read is a doctor
            // finding, not a reason to skip every other check.
            let key_dir = paths::data_dir_from(data_dir.as_deref())?;
            let unlock = || -> anyhow::Result<()> {
                #[cfg(target_os = "macos")]
                return misa_engine::data_unlock::unlock_for_reading(&key_dir);
                #[cfg(not(target_os = "macos"))]
                Ok(())
            };
            let (from_misa, key_read_error) =
                match misa_engine::data_facts::from_misa_or_unlock(&local_data_dir, port, unlock).await {
                    misa_engine::data_facts::Source::Misa(facts) => (Some(facts), None),
                    misa_engine::data_facts::Source::Here(unlocked) => (None, unlocked.err().map(|e| format!("{e:#}"))),
                };
            eprintln!("misa doctor ({})", local_data_dir.display());
            eprintln!("=================");
            let facts = misa_engine::cli::doctor::gather_doctor_facts(
                &local_data_dir,
                port,
                &misa_engine::recorder_permissions::SystemPermissions,
                key_read_error,
                from_misa,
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
                eprintln!("some checks failed — fix the issues above before running Misa");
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
    // After the lock, so only one recorder can create the key.
    #[cfg(target_os = "macos")]
    misa_engine::data_unlock::unlock_for_recording(&local_data_dir)?;

    // Build unified RecordingConfig from shared app settings plus explicit CLI args.
    let config = record_args
        .clone()
        .into_recording_config(local_data_dir.clone(), &record_arg_sources)
        .await?;

    // Store the guard in a variable that lives for the entire main function
    let _log_guard = Some(setup_logging(&local_data_dir, record_args.debug)?);

    // Before any pool opens, while the lock keeps other writers out. A
    // failure leaves the plain database as it was, and the recorder stops
    // rather than record into it unencrypted.
    #[cfg(target_os = "macos")]
    match misa_db::encrypt_plain_database(&local_data_dir.join("db.sqlite")).await {
        Ok(misa_db::DatabaseEncryption::Encrypted { tables, rows }) => {
            info!("encrypted the database: {tables} tables, {rows} rows")
        }
        Ok(_) => {}
        Err(e) => anyhow::bail!("{e}"),
    }
    #[cfg(target_os = "macos")]
    misa_engine::seal_old_files::start(&local_data_dir);

    // From here the menu bar reads and changes the running config.
    let live_config_rx = misa_engine::live_settings::publish_config(config.user_config.clone());
    misa_engine::live_settings::follow_excluded_apps(config.live_ignored.clone(), live_config_rx.clone());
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
            let timestamp = misa_time::Local::now().format("%Y-%m-%d %H:%M:%S%.3f");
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
            "you're likely already running Misa instance in a different environment, e.g. terminal/ide, close it and restart or use different port"
        );
        return Err(anyhow::anyhow!("port already in use"));
    }

    // Only enumerate monitors when vision is enabled — on macOS, calling
    // SCK's ShareableContent::current() triggers the "Currently Sharing"
    // indicator in Control Center even if we never capture a frame.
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

    // Every background service is a built-in plugin: the registry starts,
    // restarts and stops it. Each is added and started where it always
    // started, so the start order is unchanged.
    let (plugin_registry, mut plugin_exits) = EngineRegistry::new(
        misa_engine::plugins::EngineShared { db: db_server.clone() },
        config.user_config.plugins.clone(),
        misa_plugin::SupervisorTiming::default(),
    );
    let plugin_registry = Arc::new(plugin_registry);

    // Reset schedule pause flag before (optionally) starting the monitor.
    // Ensures a clean state on every startup.
    misa_engine::schedule_monitor::reset_schedule_paused();

    let schedule_rules = config.schedule_rules.clone();
    start_service(
        &plugin_registry,
        ServicePlugin::new("schedule-monitor", "Work-hours schedule", move |cx| {
            let rules = schedule_rules.clone();
            async move {
                let (stop, stopped) = broadcast::channel(1);
                let task = misa_engine::schedule_monitor::start_schedule_monitor(rules, stopped);
                info!("work-hours schedule monitor started");
                run_until_stopped(cx, task, move || drop(stop.send(()))).await
            }
        }),
        (!config.schedule_enabled).then_some("schedule_enabled is off"),
    );

    let vision_handle = Handle::current();

    let db_clone = Arc::clone(&db);
    let output_path_clone = Arc::new(local_data_dir.join("data").to_string_lossy().into_owned());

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
                    let ts = misa_time::DateTime::from_timestamp(info.capture_timestamp as i64, 0)
                        .unwrap_or_else(misa_time::Utc::now);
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
    // `--language` wins over the config file for the whole run.
    if config.languages.is_empty() {
        misa_engine::live_settings::follow_speech_languages(audio_manager.clone(), live_config_rx.clone());
    }
    // Hold-to-talk dictation and the chat mic share one recorder.
    #[cfg(target_os = "macos")]
    misa_engine::voice::start_service(audio_manager.clone(), tokio::runtime::Handle::current(), local_data_dir.clone());

    // Create shared pipeline metrics (used by recording + health endpoint)
    let vision_metrics = Arc::new(misa_screen::PipelineMetrics::new());

    // Start power manager — polls battery/thermal state and broadcasts profile changes
    let power_manager = start_power_manager();

    // Start background snapshot compaction (JPEG → MP4) unless explicitly disabled.
    // Skipping the worker avoids the ffmpeg H.265 encoding load for users who don't
    // need the MP4 timeline UI (task-mining tools, headless analysis pipelines, etc.).
    if config.disable_snapshot_compaction {
        info!("snapshot compaction disabled via --disable-snapshot-compaction");
    }
    let (compaction_db, video_quality, compaction_power, compaction_cache) =
        (db.clone(), config.video_quality.clone(), power_manager.clone(), hot_frame_cache.clone());
    start_service(
        &plugin_registry,
        ServicePlugin::new("snapshot-compaction", "Snapshot compaction", move |cx| {
            let (db, quality, power, cache) =
                (compaction_db.clone(), video_quality.clone(), compaction_power.clone(), compaction_cache.clone());
            async move {
                let (stop, stopped) = broadcast::channel(1);
                let task = misa_engine::start_snapshot_compaction(db, quality, stopped, power, Some(cache));
                run_until_stopped(cx, task, move || drop(stop.send(()))).await
            }
        }),
        config.disable_snapshot_compaction.then_some("--disable-snapshot-compaction"),
    );

    let meaning_model = Arc::new(SharedMeaningModel::in_own_process(
        env::current_exe()?,
        misa_meaning::default_model_dir()?,
    ));
    let (meaning_db, meaning_worker_model, meaning_config, meaning_power) =
        (db.clone(), meaning_model.clone(), live_config_rx.clone(), power_manager.clone());
    start_service(
        &plugin_registry,
        ServicePlugin::new("meaning-index", "Search by meaning", move |cx| {
            let (db, model, config, power) =
                (meaning_db.clone(), meaning_worker_model.clone(), meaning_config.clone(), meaning_power.clone());
            async move {
                let (stop, stopped) = broadcast::channel(1);
                let task = start_meaning_worker(db, model, config, power, stopped);
                run_until_stopped(cx, task, move || drop(stop.send(()))).await
            }
        }),
        None,
    );

    // Create VisionManager for event-driven capture on all monitors
    let (capture_trigger_tx, input_activity, linker_tx) = if !config.disable_vision {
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
                .with_power_profile(power_manager.subscribe()),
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

        let audio_manager_for_drm = if !config.disable_audio {
            Some((*audio_manager).clone())
        } else {
            None
        };
        // Misa stops when screen capture ends, and turning it on or off waits
        // for the next start: the manager cannot start again after shutdown.
        start_service(
            &plugin_registry,
            ServicePlugin::new("vision", "Screen capture", move |cx| {
                let (vm, drm) = (vision_manager.clone(), audio_manager_for_drm.clone());
                async move {
                    let (stop, stopped) = broadcast::channel(1);
                    let capture = vm.clone();
                    let task = tokio::spawn(async move {
                        run_until_shutdown(
                            capture.start(),
                            // Dynamic monitor detection (with audio DRM pause support)
                            start_monitor_watcher(capture.clone(), drm),
                            stopped,
                        )
                        .await;
                    });
                    let result = run_until_stopped(cx, task, move || drop(stop.send(()))).await;
                    // Stop monitor watcher and VisionManager
                    let _ = stop_monitor_watcher().await;
                    if let Err(e) = vm.shutdown().await {
                        error!("Error shutting down VisionManager: {:?}", e);
                    }
                    result
                }
            })
            .stops_misa()
            .switch_needs_restart(),
            None,
        );
        (Some(trigger_tx), Some(input_activity), Some(linker_tx))
    } else {
        (None, None, None)
    };

    // Manual meeting lock read by the meeting persister; a manually started
    // meeting suppresses auto-detection transitions.
    let manual_meeting: std::sync::Arc<tokio::sync::RwLock<Option<i64>>> =
        std::sync::Arc::new(tokio::sync::RwLock::new(None));

    let api_token = misa_engine::api_token::load_or_create_token(&local_data_dir)?;
    let control_token = misa_engine::api_token::load_or_create_control_token(&local_data_dir)?;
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
    misa_engine::assist::install(local_data_dir.clone());
    server.control_token = Some(control_token);
    server.data_dir = Some(local_data_dir.clone());
    server.registry = Some(plugin_registry.clone());
    // The server loads outside plugins after every built-in plugin; each stays
    // off until its `[plugins]` switch turns it on.
    server.load_outside_plugins = true;
    server.recorder_control = Some(misa_engine::server::RecorderControl {
        data_dir: local_data_dir.clone(),
        controls: Arc::new(misa_engine::tray_menu::LiveRecorder),
        runner_programs: misa_jobs::RunnerPrograms::default(),
    });
    server.vision_metrics = vision_metrics;
    server.audio_metrics = audio_manager.metrics.clone();
    server.meaning_search = Some(MeaningSearch {
        model: meaning_model,
        config: live_config_rx.clone(),
    });

    let encryption_requested =
        config.encrypt_secrets || misa_secrets::is_encryption_requested(&local_data_dir);

    // print misa in gradient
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
        "check latest changes here: https://github.com/monarchmaisuriya/misa/releases"
            .bright_blue()
            .italic()
    );

    // Audio saved before a restart or during an earlier call may still wait for
    // its transcript, so this worker runs from launch, not only from a call.
    if !config.disable_audio {
        audio_manager.start_transcription_sweep().await;
    }

    // Audio is recorded only during calls: the gate starts audio capture when
    // the meeting detector reports a call and stops it when the call ends or
    // recording is paused.
    if let (false, Some(detector)) = (config.disable_audio, meeting_detector.clone()) {
        let (call_audio, pause_on_drm_content) = (audio_manager.clone(), config.pause_on_drm_content);
        start_service(
            &plugin_registry,
            ServicePlugin::new("call-audio", "Call audio", move |cx| {
                let (detector, audio) = (detector.clone(), call_audio.clone());
                async move {
                    let capture = misa_engine::call_audio_gate::AudioCapture {
                        audio_manager: audio.clone(),
                        pause_on_drm_content,
                    };
                    // Wakes call detection as soon as another app opens the microphone,
                    // and keeps the last 30 s of microphone sound in memory meanwhile,
                    // except while recording is paused or the screen is locked.
                    let pre_roll_audio = audio.clone();
                    let mic_watcher = misa_audio::core::mic_watcher::spawn_mic_watcher(detector.clone(), move |onset| {
                        let audio = pre_roll_audio.clone();
                        let allowed = !misa_engine::live_settings::recording_paused()
                            && !misa_config::should_pause_audio_for_lock();
                        async move { audio.set_mic_takers(onset.filter(|_| allowed)).await }
                    })
                    .map(AbortOnDrop);
                    let task = tokio::spawn(async move {
                        let _mic_watcher = mic_watcher;
                        misa_engine::call_audio_gate::run_call_audio_gate(
                            detector,
                            capture,
                            misa_engine::call_audio_gate::CALL_CHECK_INTERVAL,
                            misa_engine::live_settings::recording_paused,
                        )
                        .await
                    });
                    abort_when_stopped(cx, task).await
                }
            }),
            None,
        );
    } else if !config.disable_audio {
        info!("audio stays off: it records only during calls and the meeting detector is disabled");
    }

    // Start UI event recording (database recording of accessibility events)
    if !ui_recorder_config.enabled {
        debug!("UI event capture is disabled");
    }
    let ui_recording_off = (!ui_recorder_config.enabled).then_some("UI event capture is disabled");
    let (ui_db, ui_ignored) = (db.clone(), config.base_ignored_windows.clone());
    start_service(
        &plugin_registry,
        ServicePlugin::new("ui-recording", "UI event capture", move |mut cx| {
            let (db, ui_config, ignored) = (ui_db.clone(), ui_recorder_config.clone(), ui_ignored.clone());
            let (trigger, input, linker) = (capture_trigger_tx.clone(), input_activity.clone(), linker_tx.clone());
            async move {
                info!("starting UI event capture");
                let handle = start_ui_recording(
                    db,
                    ui_config,
                    trigger,
                    input,
                    linker,
                    // Excluded apps arrive through the live list in the config.
                    ignored,
                    true, // CLI: show native TCC dialogs for accessibility + input monitoring
                )
                .await
                // As before plugins: a failed start (most often a missing
                // permission) is logged once, not retried, because each try
                // can show macOS permission prompts again.
                .map_err(|e| misa_plugin::RetryWontHelp(format!("failed to start UI event recording: {e}")))?;
                cx.stopped().await;
                info!("stopping UI event capture");
                handle.stop();
                handle.join().await;
                Ok(())
            }
        }),
        ui_recording_off,
    );

    // Start v2 meeting detection (UI scanning for call controls) when audio is enabled.
    if let Some(meeting_detector) = meeting_detector.clone() {
        let (watcher_db, watcher_manual, watcher_ignored) =
            (db.clone(), manual_meeting.clone(), config.ignored_meeting_apps.clone());
        start_service(
            &plugin_registry,
            ServicePlugin::new("meeting-watcher", "Meeting detection", move |cx| {
                let (db, manual, detector, ignored) =
                    (watcher_db.clone(), watcher_manual.clone(), meeting_detector.clone(), watcher_ignored.clone());
                async move {
                    let (stop, stopped) = broadcast::channel(1);
                    let v2_in_meeting = Arc::new(std::sync::atomic::AtomicBool::new(false));
                    let task = start_meeting_watcher(db, v2_in_meeting, manual, stopped, Some(detector), true, ignored);
                    run_until_stopped(cx, task, move || drop(stop.send(()))).await
                }
            }),
            None,
        );
    } else {
        info!("meeting watcher skipped because audio capture is disabled");
    }

    // Start calendar-assisted speaker identification
    let (speaker_db, user_name) = (db.clone(), config.user_name.clone());
    start_service(
        &plugin_registry,
        ServicePlugin::new("speaker-id", "Speaker identification", move |cx| {
            let task = start_speaker_identification(speaker_db.clone(), user_name.clone());
            abort_when_stopped(cx, task)
        }),
        None,
    );

    // Periodic WAL checkpoint to prevent unbounded WAL growth
    let wal_db = db.clone();
    start_service(
        &plugin_registry,
        ServicePlugin::new("wal-maintenance", "Database upkeep", move |cx| {
            abort_when_stopped(cx, wal_db.start_wal_maintenance())
        }),
        None,
    );

    // Note jobs are prepared before the API starts, because the notes plugin
    // the API adds runs them.
    if config.user_config.notes_runner == misa_config::NotesRunner::None {
        info!("note jobs: off (notes runner none)");
    }
    let job_queue = misa_jobs::queue::Queue::new(db.clone());
    let records = misa_engine::daily_records::DailyRecords(
        misa_engine::local_api_client::LocalApiClient::over_http(local_data_dir.clone(), config.port)?
            .named(misa_engine::agent_reads::MISA_NOTES),
    );
    let note_jobs = misa_jobs::prepare(
        misa_jobs::JobSettings {
            data_dir: local_data_dir.clone(),
            current_runner: Arc::new(misa_engine::live_settings::current_notes_runner),
            programs: misa_jobs::RunnerPrograms::default(),
            timeout: misa_jobs::note::NOTE_TIMEOUT,
        },
        Arc::new(records),
        Arc::new(misa_engine::live_settings::record_job_outcome),
    );
    server.note_jobs = Some(misa_engine::plugins::NotesJobs { jobs: Arc::new(note_jobs), queue: job_queue.clone() });
    server.job_queue = Some(job_queue.clone());

    let server_future = server.start();
    pin_mut!(server_future);

    let retention_limits =
        misa_engine::retention::RetentionLimits::from_user_config(&config.user_config);
    info!("local retention: {:?}", retention_limits);
    let retention_db = db.clone();
    start_service(
        &plugin_registry,
        ServicePlugin::new("retention", "Retention", move |cx| {
            let task = misa_engine::retention::start_retention(retention_db.clone(), live_config_rx.clone());
            abort_when_stopped(cx, task)
        }),
        None,
    );

    // The job worker runs the kinds the turned-on plugins offer, and looks
    // again whenever a plugin turns on or off.
    let wake = job_queue.wake_signal();
    plugin_registry.on_change(move || wake.notify_one());
    let kinds_registry = Arc::downgrade(&plugin_registry);
    start_service(
        &plugin_registry,
        ServicePlugin::new("jobs", "Background jobs", move |cx| {
            let (queue, kinds_registry) = (job_queue.clone(), kinds_registry.clone());
            async move {
                let mut worker = misa_jobs::worker::Worker::new(queue, misa_jobs::worker::WorkerTiming::default());
                worker.follow(Arc::new(move || {
                    kinds_registry.upgrade().map_or_else(Vec::new, |registry| {
                        registry.job_kinds().into_iter().map(|kind| (kind.spec, kind.handler)).collect()
                    })
                }));
                worker.run(cx.stop).await
            }
        }),
        None,
    );

    // Spawn the async PII reconciliation worker.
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
        start_service(
            &plugin_registry,
            ServicePlugin::new("pii-redaction", "Text redaction", move |cx| {
                let policy = TextRedactionPolicy::from_labels(&labels);
                let pipeline = Pipeline::regex_only_with_policy(policy);
                let pipeline_arc = Arc::new(pipeline) as Arc<dyn Redactor>;

                let worker_cfg = WorkerConfig {
                    tables: ALL_TARGET_TABLES.to_vec(),
                    ..Default::default()
                };
                abort_when_stopped(cx, Worker::new(pool.clone(), pipeline_arc, worker_cfg).spawn())
            }),
            None,
        );
    }

    // Add auto-destruct watcher
    if let Some(pid) = record_args.auto_destruct_pid {
        info!("watching pid {} for auto-destruction", pid);
        // Ending without a stop request asks Misa to stop.
        start_service(
            &plugin_registry,
            ServicePlugin::new("auto-destruct", "Stop with parent", move |cx| async move {
                let mut cx = cx;
                let watched = async {
                    tokio::time::sleep(std::time::Duration::from_secs(5)).await;
                    watch_pid(pid).await
                };
                tokio::select! {
                    _ = cx.stopped() => return Ok(()),
                    stopped = watched => if stopped {
                        info!("Watched pid ({}) has stopped, initiating shutdown", pid);
                        return Ok(());
                    },
                }
                cx.stopped().await;
                Ok(())
            })
            .stops_misa(),
            None,
        );
    }

    let stop_requested = async {
        tokio::select! {
            _ = signal::ctrl_c() => "ctrl+c",
            _ = misa_engine::live_settings::quit_requested() => "quit from the menu bar",
        }
    };
    pin_mut!(stop_requested);

    tokio::select! {
        Some(exit) = plugin_exits.recv() => info!("plugin {} ended: {}, initiating shutdown", exit.plugin, exit.reason),
        result = &mut server_future => {
            match result {
                Ok(_) => info!("server stopped normally"),
                Err(e) => error!("server stopped with error: {:?}", e),
            }
        }
        reason = stop_requested => info!("received {}, initiating shutdown", reason),
    }

    // The same stop order on every path: audio, then UI capture, then the
    // remaining services in reverse start order.
    if let Err(e) = audio_manager.shutdown().await {
        error!("audio shutdown failed: {e:#}");
    }
    plugin_registry.stop("ui-recording").await;
    plugin_registry.shutdown().await;

    tokio::task::block_in_place(|| {
        drop(audio_manager);
    });
    db.close().await;

    info!("shutdown complete");

    Ok(())
}

/// The time on each log line: local time in the pattern the logs have always used.
#[derive(Clone)]
struct LocalLogTime;

impl tracing_subscriber::fmt::time::FormatTime for LocalLogTime {
    fn format_time(&self, w: &mut tracing_subscriber::fmt::format::Writer<'_>) -> std::fmt::Result {
        write!(w, "{}", misa_time::Local::now().format("%Y-%m-%dT%H:%M:%S%.6fZ"))
    }
}
