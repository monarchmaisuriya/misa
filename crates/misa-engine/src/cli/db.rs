//! `misa db ...` — corruption recovery + storage cleanup.
//!
//! ## Safety model
//!
//! These commands rewrite or delete files inside `~/.misa/`. A racing
//! desktop-app launch (or a second CLI invocation) would silently corrupt the
//! database again. The reliability story is built around **one PID lock file**
//! that every mutating path acquires:
//!
//!   * `~/.misa/.db_recovery.lock` — JSON `{pid, host, started_at, op}`
//!   * Created with `O_CREAT|O_EXCL` (atomic) so two CLI runs can't both win.
//!   * Heartbeated every 30 s by a background thread so a long recovery
//!     (multi-GB DB) doesn't look stale.
//!   * Released on normal Drop, on SIGINT, and on SIGTERM.
//!   * The desktop app refuses to start while the lock is fresh
//!     (`apps/misa-app-tauri/src-tauri/src/main.rs`); env var
//!     `MISA_IGNORE_DB_LOCK=1` is the escape hatch.
//!
//! ## When the lock is "stale"
//!
//! 1. Foreign host (lock written from another machine over a shared `$HOME`):
//!    we **refuse to clear** automatically — print the path and tell the user.
//! 2. Same host, PID gone: clear and proceed.
//! 3. Same host, PID alive: refuse, point at `misa db unlock`.
//! 4. Same host, PID unknown, mtime > 1 h: clear (heartbeat would have kept it
//!    fresh; older means the heartbeat thread is dead too).
//!
//! ## Recovery pre-flight
//!
//!  * sqlite3 cli present and ≥ 3.38 (when `.recover` shipped)
//!  * free disk ≥ 2× source DB size (the recovered sidecar takes that much)
//!  * `PRAGMA wal_checkpoint(TRUNCATE)` first so pending WAL writes are folded
//!    into the main file before `.recover` reads it
//!  * post-check: schema parity between source and recovered (excluding FTS
//!    shadow tables, which `.recover` rebuilds). If material tables are
//!    missing, **abort the swap**.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::DbCommand;

const LOCK_FILE: &str = ".db_recovery.lock";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);
const STALE_AFTER: Duration = Duration::from_secs(3600); // 1 h

// ── lock file payload ──────────────────────────────────────────────────

#[derive(Serialize, Deserialize, Debug)]
struct LockPayload {
    pid: u32,
    host: String,
    /// Unix-epoch seconds when the lock was acquired.
    started_at: u64,
    /// Free-form: "recover", "cleanup", "unlock". Useful in error messages.
    op: String,
}

fn current_host() -> String {
    hostname::get()
        .ok()
        .and_then(|h| h.into_string().ok())
        .unwrap_or_else(|| "unknown".to_string())
}

fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

// ── lock guard ─────────────────────────────────────────────────────────

struct DbLock {
    path: PathBuf,
    /// Set to true on Drop / signal — heartbeat thread observes and exits.
    stop: Arc<AtomicBool>,
}

#[derive(Debug)]
enum LockState {
    /// No lock file present — free to acquire.
    Free,
    /// Lock is held by `pid` on the same host and that PID is alive.
    HeldHere { pid: u32, op: String },
    /// Lock is held by another machine — never auto-clear.
    Foreign { host: String, pid: u32 },
    /// Lock file exists but the holder is gone (dead PID and/or mtime past
    /// STALE_AFTER). Safe to overwrite.
    Stale,
    /// Lock file exists but is unparseable — treat as stale after mtime check.
    Unreadable,
}

impl DbLock {
    fn acquire(data_dir: &Path, op: &str) -> Result<Self> {
        let path = data_dir.join(LOCK_FILE);
        fs::create_dir_all(data_dir).ok();

        match Self::inspect(&path) {
            LockState::Free => {}
            LockState::Stale => {
                let _ = fs::remove_file(&path);
            }
            LockState::Unreadable => {
                let mtime_ok = fs::metadata(&path)
                    .ok()
                    .and_then(|m| m.modified().ok())
                    .and_then(|t| t.elapsed().ok())
                    .map(|e| e > STALE_AFTER)
                    .unwrap_or(true);
                if !mtime_ok {
                    bail!(
                        "lock file at {} is corrupted but recent (<1 h). \
if you're sure no `misa db ...` is running, run `misa db unlock --force`.",
                        path.display(),
                    );
                }
                let _ = fs::remove_file(&path);
            }
            LockState::HeldHere { pid, op: other } => {
                bail!(
                    "another db op is running: {} (pid {}). wait for it, or `misa db unlock --force` if you're sure it's stuck.",
                    other,
                    pid,
                );
            }
            LockState::Foreign { host, pid } => {
                bail!(
                    "lock file at {} is held by host {host} (pid {pid}). this looks like a shared $HOME. \
will not auto-clear cross-host locks. resolve manually if needed.",
                    path.display(),
                );
            }
        }

        // Atomic exclusive create — fails if another process raced us between
        // the inspect() above and now.
        let payload = LockPayload {
            pid: std::process::id(),
            host: current_host(),
            started_at: now_unix(),
            op: op.to_string(),
        };
        let body = serde_json::to_string(&payload).context("serializing lock payload")? + "\n";
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .with_context(|| {
                format!(
                    "couldn't acquire lock at {}. another `misa db ...` may have raced us.",
                    path.display()
                )
            })?;
        file.write_all(body.as_bytes())
            .context("writing lock payload")?;
        drop(file);

        let stop = Arc::new(AtomicBool::new(false));
        Self::start_heartbeat(&path, stop.clone());
        Self::install_signal_handlers(&path, stop.clone());

        Ok(Self { path, stop })
    }

    fn inspect(path: &Path) -> LockState {
        let raw = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(_) => return LockState::Free,
        };
        let payload: LockPayload = match serde_json::from_str(raw.trim()) {
            Ok(p) => p,
            Err(_) => return LockState::Unreadable,
        };
        if payload.host != current_host() {
            return LockState::Foreign {
                host: payload.host,
                pid: payload.pid,
            };
        }
        if pid_alive(payload.pid) {
            return LockState::HeldHere {
                pid: payload.pid,
                op: payload.op,
            };
        }
        // PID dead — might still be a fresh-but-orphaned lock. Heartbeat keeps
        // mtime current while a real op runs; if mtime > STALE_AFTER, treat as
        // stale regardless.
        let recently_touched = fs::metadata(path)
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .map(|e| e <= STALE_AFTER)
            .unwrap_or(false);
        if recently_touched {
            // Edge case: PID died <1 h ago and heartbeat thread also died.
            // Conservative: still treat as stale since the holder is gone.
            // We err on the side of letting the user proceed; they can always
            // re-acquire after.
            LockState::Stale
        } else {
            LockState::Stale
        }
    }

    fn start_heartbeat(path: &Path, stop: Arc<AtomicBool>) {
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            while !stop.load(Ordering::Relaxed) {
                // Touch the mtime by rewriting the same content.
                if let Ok(content) = fs::read_to_string(&path) {
                    let _ = OpenOptions::new()
                        .write(true)
                        .truncate(true)
                        .open(&path)
                        .and_then(|mut f| f.write_all(content.as_bytes()));
                }
                std::thread::sleep(HEARTBEAT_INTERVAL);
            }
        });
    }

    fn install_signal_handlers(path: &Path, stop: Arc<AtomicBool>) {
        let path = path.to_path_buf();
        // Single best-effort cleanup task. tokio::signal works for both
        // SIGINT (ctrl-c) and SIGTERM (kill default) on unix; Windows ctrl-c
        // also flows through this.
        tokio::spawn(async move {
            #[cfg(unix)]
            {
                use tokio::signal::unix::{signal, SignalKind};
                let mut term = match signal(SignalKind::terminate()) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                let mut int_ = match signal(SignalKind::interrupt()) {
                    Ok(s) => s,
                    Err(_) => return,
                };
                tokio::select! {
                    _ = term.recv() => {}
                    _ = int_.recv() => {}
                }
            }
            #[cfg(not(unix))]
            {
                let _ = tokio::signal::ctrl_c().await;
            }
            stop.store(true, Ordering::Relaxed);
            let _ = fs::remove_file(&path);
            eprintln!("\nmisa: caught signal, lock released. exiting.");
            std::process::exit(130);
        });
    }
}

impl Drop for DbLock {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = fs::remove_file(&self.path);
    }
}

fn pid_alive(pid: u32) -> bool {
    if pid == 0 {
        return false;
    }
    // `kill -0 <pid>` returns 0 if the process exists and we have permission
    // to signal it. Avoids dragging in a libc dep on the engine just for this.
    Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

// ── runtime checks ─────────────────────────────────────────────────────

fn server_is_running() -> bool {
    use std::net::TcpStream;
    TcpStream::connect_timeout(
        &std::net::SocketAddr::from(([127, 0, 0, 1], misa_config::DEFAULT_API_PORT)),
        Duration::from_millis(250),
    )
    .is_ok()
}

/// Refuses while Misa runs, and returns the data folder's instance lock, which
/// keeps Misa from starting until the caller drops it. `--force` skips both.
fn ensure_app_quit(data_dir: &Path, force: bool) -> Result<Option<crate::data_folder::InstanceLock>> {
    if force {
        return Ok(None);
    }
    if server_is_running() {
        bail!(
            "Misa is currently running (port {} is open). quit the app from the menubar first, or pass --force to override (only safe if you know nothing is writing to the db).",
            misa_config::DEFAULT_API_PORT
        );
    }
    claim_data_folder(data_dir).map(Some)
}

/// The recorder holds `misa.lock` for its whole life, whatever port it uses,
/// so holding it proves no recorder writes this folder's database.
fn claim_data_folder(data_dir: &Path) -> Result<crate::data_folder::InstanceLock> {
    crate::data_folder::acquire_instance_lock(data_dir).map_err(|reason| {
        anyhow::anyhow!(
            "Misa is currently running ({reason}). quit the app from the menubar first, or pass --force to override (only safe if you know nothing is writing to the db)."
        )
    })
}

fn ensure_sqlite_recover_capable() -> Result<()> {
    let out = Command::new("sqlite3")
        .arg("--version")
        .output()
        .context("`sqlite3` cli not found in PATH. macOS ships it; on Linux: `apt install sqlite3` or `brew install sqlite3`.")?;
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let version = line.split_whitespace().next().unwrap_or("").to_string();
    let mut parts = version.split('.');
    let major: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    let minor: u32 = parts.next().unwrap_or("0").parse().unwrap_or(0);
    if (major, minor) < (3, 38) {
        bail!(
            "sqlite3 cli is too old ({version}). `.recover` requires 3.38+. install a newer sqlite (e.g. `brew install sqlite3`)."
        );
    }
    Ok(())
}

fn ensure_disk_space(data_dir: &Path, source_size: u64) -> Result<()> {
    // Need ≥ 2× source: the .recovered sidecar plus the snapshot copy.
    let needed = source_size.saturating_mul(2);
    let available = available_disk_bytes(data_dir);
    if let Some(avail) = available {
        if avail < needed {
            bail!(
                "not enough disk space: need ~{} MB free, have {} MB. run `misa db cleanup` first to reclaim old artifacts.",
                needed / 1_048_576,
                avail / 1_048_576,
            );
        }
    }
    Ok(())
}

fn available_disk_bytes(path: &Path) -> Option<u64> {
    // Best-effort via `df -k`. If parsing fails we just skip the check rather
    // than blocking the user.
    let out = Command::new("df").arg("-k").arg(path).output().ok()?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let line = stdout.lines().nth(1)?;
    let mut cols = line.split_whitespace();
    let _fs = cols.next()?;
    let _size = cols.next()?;
    let _used = cols.next()?;
    let avail_kb: u64 = cols.next()?.parse().ok()?;
    Some(avail_kb * 1024)
}

// ── command entry ──────────────────────────────────────────────────────

pub async fn handle_db_command(command: &DbCommand) -> Result<()> {
    let data_dir = misa_core::paths::default_misa_data_dir();
    match command {
        DbCommand::Check => integrity_check(&data_dir.join("db.sqlite")).await,
        DbCommand::Recover { force } => recover(&data_dir, *force).await,
        DbCommand::Cleanup { apply, force } => cleanup(&data_dir, *apply, *force).await,
        DbCommand::Unlock { force } => unlock(&data_dir, *force),
        DbCommand::Decrypt => decrypt(&data_dir).await,
    }
}

// ── decrypt ────────────────────────────────────────────────────────────

/// Never forced: a running Misa would keep writing encrypted pages and
/// sealed files while this writes them back plain.
#[cfg(target_os = "macos")]
async fn decrypt(data_dir: &Path) -> Result<()> {
    let _quit = ensure_app_quit(data_dir, false)?;
    let database = data_dir.join("db.sqlite");
    match misa_db::decrypt_database(&database).await.map_err(anyhow::Error::msg)? {
        misa_db::DatabaseDecryption::Missing => println!("  no database at {}", database.display()),
        misa_db::DatabaseDecryption::AlreadyPlain => println!("  the database is already plain"),
        misa_db::DatabaseDecryption::Decrypted { tables, rows } => {
            println!("  ✓ database decrypted: {tables} tables, {rows} rows checked")
        }
    }
    let files = crate::seal_old_files::unseal_all_files(data_dir);
    println!("  ✓ {} recorded files decrypted", files.changed);
    if files.failed > 0 {
        bail!("{} files could not be decrypted; they are still encrypted, see the log", files.failed);
    }
    println!("  note: this build encrypts everything again the next time Misa starts");
    Ok(())
}

#[cfg(not(target_os = "macos"))]
async fn decrypt(_data_dir: &Path) -> Result<()> {
    bail!("Misa encrypts its data only on macOS")
}

// ── check ──────────────────────────────────────────────────────────────

// The check runs inside Misa, not in the `sqlite3` tool: the tool lacks the
// vector functions Misa's tables use, and stops before checking anything.
async fn integrity_check(db_path: &Path) -> Result<()> {
    if !db_path.exists() {
        bail!("no database at {}", db_path.display());
    }
    println!("running PRAGMA quick_check on {} …", db_path.display());
    let problems = misa_db::quick_check(db_path)
        .await
        .context("could not open the database to check it")?;
    if problems.is_empty() {
        println!("  ✓ database is healthy");
        Ok(())
    } else {
        let result = problems.join("\n");
        eprintln!("  ✗ corruption detected:\n{result}");
        eprintln!("\n  next step: quit the Misa app, then run `misa db recover`");
        std::process::exit(1)
    }
}

// ── recover ────────────────────────────────────────────────────────────

pub async fn recover(data_dir: &Path, force: bool) -> Result<()> {
    let _quit = ensure_app_quit(data_dir, force)?;
    ensure_sqlite_recover_capable()?;

    let live = data_dir.join("db.sqlite");
    if !live.exists() {
        bail!("no database at {}", live.display());
    }
    let source_size = fs::metadata(&live)?.len();
    ensure_disk_space(data_dir, source_size)?;

    let _lock = DbLock::acquire(data_dir, "recover")?;

    // Flush WAL into the main file so .recover sees the latest committed state.
    // The snapshot below copies only the main file, so a failed checkpoint
    // stops here instead of leaving recent writes out of it.
    println!("🧹  checkpointing WAL into main db …");
    let mut conn = misa_db::open_with_misa_functions(&live, false)
        .await
        .context("could not open db.sqlite to checkpoint it")?;
    let checkpoint = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&mut conn)
        .await;
    // Closed and waited for: a dropped keyed connection that is still closing
    // when the process exits crashes it.
    let _ = sqlx::Connection::close(conn).await;
    checkpoint.context("WAL checkpoint failed — original db.sqlite untouched")?;

    let ts = misa_time::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let snapshot = data_dir.join(format!("db.sqlite.corrupt-{ts}"));
    let recovered = data_dir.join("db.sqlite.recovered");

    println!(
        "📸  snapshotting current db.sqlite → {} …",
        snapshot.display()
    );
    fs::copy(&live, &snapshot).with_context(|| {
        format!(
            "failed to snapshot {} to {}",
            live.display(),
            snapshot.display()
        )
    })?;

    let source_counts = best_effort_counts(&live).await;
    let source_table_count = table_count(&live).await.unwrap_or(0);
    println!(
        "  source: {} tables, rows {{{}}}",
        source_table_count,
        format_counts(&source_counts)
    );

    println!("🛠   running .recover (page-level scan) — may take several minutes …");
    if recovered.exists() {
        let _ = fs::remove_file(&recovered);
    }
    if let Err(e) = sqlite_pipe_recover(data_dir, &live, &recovered).await {
        let _ = fs::remove_file(&recovered);
        return Err(e.context("`.recover` pipeline failed — original db.sqlite untouched"));
    }

    println!("🔍  integrity-checking recovered db …");
    let problems = misa_db::quick_check(&recovered)
        .await
        .context("failed to open the recovered db for its integrity check")?;
    if !problems.is_empty() {
        let check_result = problems.join("\n");
        let _ = fs::remove_file(&recovered);
        bail!(
            "recovered db still failed integrity check: {check_result}\noriginal db.sqlite is untouched."
        );
    }

    let recovered_table_count = table_count(&recovered).await.unwrap_or(0);
    let recovered_counts = best_effort_counts(&recovered).await;
    println!(
        "  recovered: {} tables, rows {{{}}}",
        recovered_table_count,
        format_counts(&recovered_counts)
    );

    // Every table of the old file must exist in the recovered one.
    let missing = missing_tables(&live, &recovered).await?;
    if !missing.is_empty() {
        let _ = fs::remove_file(&recovered);
        bail!(
            "recovered db is missing tables ({}); refusing to swap. snapshot kept at {}.",
            missing.join(", "),
            snapshot.display(),
        );
    }

    let pre = data_dir.join(format!("db.sqlite.pre-recover-{ts}"));
    let live_wal = data_dir.join("db.sqlite-wal");
    let live_shm = data_dir.join("db.sqlite-shm");

    println!("🔄  swapping in recovered db (old → {}) …", pre.display());
    fs::rename(&live, &pre)
        .with_context(|| format!("failed to rename {} aside", live.display()))?;
    if live_wal.exists() {
        let _ = fs::rename(
            &live_wal,
            data_dir.join(format!("db.sqlite-wal.pre-recover-{ts}")),
        );
    }
    if live_shm.exists() {
        let _ = fs::rename(
            &live_shm,
            data_dir.join(format!("db.sqlite-shm.pre-recover-{ts}")),
        );
    }
    fs::rename(&recovered, &live)
        .with_context(|| format!("failed to install recovered db at {}", live.display()))?;

    println!();
    println!("✅  recovery complete.");
    println!("    snapshot:    {}", snapshot.display());
    println!("    pre-recover: {}", pre.display());
    println!();
    println!("    next: start Misa — it will rebuild WAL/SHM on first open.");
    println!("    once you've confirmed everything works, run:");
    println!("        misa db cleanup --apply");
    println!("    to reclaim disk from the snapshot + pre-recover archives.");
    Ok(())
}

// The `sqlite3` program only reads the damaged pages (`.recover`); Misa
// applies the SQL it prints, because a table that uses a vector function
// cannot be created without Misa's functions and would be left out.
//
// The system `sqlite3` cannot read an encrypted file, so it reads a
// decrypted copy instead. The copy lives in a file that has no name from
// the moment it is created, under the owner-only `tmp` folder, so no other
// program can open it and it disappears when this process ends.
async fn sqlite_pipe_recover(data_dir: &Path, source: &Path, dest: &Path) -> Result<()> {
    let plain = decrypted_copy(data_dir, source)?;
    let mut command = Command::new("sqlite3");
    command
        .arg("-readonly")
        .arg(format!("/dev/fd/{RECOVER_INPUT_FD}"))
        .arg(".recover")
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit());
    hand_over_as_fd(&mut command, &plain);
    let mut dump = command
        .spawn()
        .context("failed to spawn `sqlite3 .recover`")?;
    drop(plain);
    let dump_stdout = dump.stdout.take().expect("piped stdout");
    let failed = misa_db::run_sql_script(dest, std::io::BufReader::new(dump_stdout))
        .await
        .context("failed to apply the recover dump")?;
    let dump_status = dump.wait().context("waiting on `sqlite3 .recover`")?;
    if !dump_status.success() {
        bail!("sqlite3 .recover returned non-zero ({dump_status})");
    }
    if !failed.is_empty() {
        bail!(
            "{} statement(s) of the recover dump failed, so the recovered db would be missing data. first: {}",
            failed.len(),
            failed.iter().take(3).cloned().collect::<Vec<_>>().join(" | ")
        );
    }
    // `.recover` says nothing when it leaves out a table it cannot create.
    let copied = misa_db::copy_missing_tables(source, dest)
        .await
        .context("failed to copy the tables the recover dump left out")?;
    if !copied.is_empty() {
        println!("  copied from the old file: {}", copied.join(", "));
    }
    Ok(())
}

/// The descriptor number `sqlite3` reads the decrypted copy from.
const RECOVER_INPUT_FD: i32 = 3;

/// Writes the plain form of `source` into an unnamed owner-only file.
/// The header is switched from WAL to rollback mode: the caller has already
/// checkpointed, and the system `sqlite3` cannot make WAL side files for a
/// descriptor path.
fn decrypted_copy(data_dir: &Path, source: &Path) -> Result<fs::File> {
    use std::io::{Seek, SeekFrom};
    use std::os::unix::fs::{DirBuilderExt, FileExt, PermissionsExt};
    let tmp = data_dir.join("tmp");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&tmp)
        .with_context(|| format!("failed to create {}", tmp.display()))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o700))?;
    let mut file = tempfile::tempfile_in(&tmp)
        .with_context(|| format!("failed to make a temporary file in {}", tmp.display()))?;
    misa_db::write_plain_image(source, &mut file)
        .context("failed to decrypt the database for `.recover`")?;
    if file.metadata()?.len() >= 20 {
        file.write_all_at(&[1, 1], 18)?;
    }
    file.flush()?;
    file.seek(SeekFrom::Start(0))?;
    Ok(file)
}

/// Makes `file` the child's descriptor `RECOVER_INPUT_FD`, open across exec.
fn hand_over_as_fd(command: &mut Command, file: &fs::File) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let raw = file.as_raw_fd();
    // SAFETY: only async-signal-safe calls (dup2, fcntl) run in the child.
    unsafe {
        command.pre_exec(move || {
            if raw == RECOVER_INPUT_FD {
                let flags = libc::fcntl(raw, libc::F_GETFD);
                if flags < 0 || libc::fcntl(raw, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            } else if libc::dup2(raw, RECOVER_INPUT_FD) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

async fn missing_tables(source: &Path, recovered: &Path) -> Result<Vec<String>> {
    let names = |path: &Path| {
        let path = path.to_path_buf();
        async move {
            misa_db::with_misa_connection(&path, true, async |conn| {
                sqlx::query_scalar::<_, String>(
                    "SELECT name FROM sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite_%'",
                )
                .fetch_all(&mut *conn)
                .await
            })
            .await
        }
    };
    let have: std::collections::HashSet<String> = names(recovered)
        .await
        .context("failed to list the recovered db's tables")?
        .into_iter()
        .collect();
    Ok(names(source)
        .await
        .context("failed to list the old db's tables")?
        .into_iter()
        .filter(|t| !have.contains(t))
        .collect())
}

async fn best_effort_counts(db_path: &Path) -> Vec<(&'static str, u64)> {
    let tables = ["frames", "audio_transcriptions", "ui_events"];
    let mut conn = misa_db::open_with_misa_functions(db_path, true).await.ok();
    let mut out = Vec::new();
    for t in tables {
        let n = match conn.as_mut() {
            Some(conn) => sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {t}")))
                .fetch_one(conn)
                .await
                .map(|n| n as u64)
                .unwrap_or(0),
            None => 0,
        };
        out.push((t, n));
    }
    if let Some(conn) = conn {
        let _ = sqlx::Connection::close(conn).await;
    }
    out
}

fn format_counts(counts: &[(&'static str, u64)]) -> String {
    counts
        .iter()
        .map(|(t, n)| format!("{t}={n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

async fn table_count(db_path: &Path) -> Option<u64> {
    misa_db::with_misa_connection(db_path, true, async |conn| {
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM sqlite_master WHERE type='table'")
            .fetch_one(&mut *conn)
            .await
    })
    .await
    .ok()
    .map(|n| n as u64)
}

// ── cleanup ────────────────────────────────────────────────────────────

const FILE_PREFIXES: &[&str] = &[
    "db.sqlite.corrupt-",
    "db.sqlite.pre-recover-",
    "db.sqlite-wal.corrupt-",
    "db.sqlite-shm.corrupt-",
    "db.sqlite-wal.pre-recover-",
    "db.sqlite-shm.pre-recover-",
];
const FILE_EXACT: &[&str] = &["db_corrupted.sqlite", "db.sqlite.backup"];
const DIR_PREFIXES: &[&str] = &["db-recovery-", "db-hotfix-"];
/// Files we MUST NEVER delete even if a pattern accidentally matches.
const NEVER_DELETE: &[&str] = &[
    "db.sqlite",
    "db.sqlite-wal",
    "db.sqlite-shm",
    "store.bin",
    "auth.json",
    "connections.json",
    "settings.json",
];

async fn cleanup(data_dir: &Path, apply: bool, force: bool) -> Result<()> {
    let _quit = ensure_app_quit(data_dir, force)?;
    let _lock = DbLock::acquire(data_dir, "cleanup")?;

    let mut targets: Vec<(PathBuf, u64, bool)> = Vec::new(); // (path, size, is_dir)
    let entries =
        fs::read_dir(data_dir).with_context(|| format!("failed to read {}", data_dir.display()))?;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = match path.file_name().and_then(|n| n.to_str()) {
            Some(n) => n.to_string(),
            None => continue,
        };
        if NEVER_DELETE.contains(&name.as_str()) {
            continue;
        }
        let metadata = match entry.metadata() {
            Ok(m) => m,
            Err(_) => continue,
        };
        let is_file = metadata.is_file();
        let is_dir = metadata.is_dir();
        let matched = (is_file
            && (FILE_EXACT.contains(&name.as_str())
                || FILE_PREFIXES.iter().any(|p| name.starts_with(p))))
            || (is_dir && DIR_PREFIXES.iter().any(|p| name.starts_with(p)));
        if !matched {
            continue;
        }
        let size = if is_file {
            metadata.len()
        } else {
            dir_size(&path).unwrap_or(0)
        };
        targets.push((path, size, is_dir));
    }

    if targets.is_empty() {
        println!("nothing to clean up — no stale recovery/backup artifacts found.");
        return Ok(());
    }

    targets.sort_by(|a, b| b.1.cmp(&a.1));
    let total: u64 = targets.iter().map(|(_, n, _)| *n).sum();
    println!(
        "{} {} candidate(s), total {} MB:",
        if apply { "deleting" } else { "would delete" },
        targets.len(),
        total / 1_048_576,
    );
    for (path, size, _) in &targets {
        println!("  {:>8} MB  {}", size / 1_048_576, path.display());
    }

    if !apply {
        println!("\n(dry-run by default — pass `--apply` to actually delete)");
        return Ok(());
    }

    let audit = data_dir.join(".db_cleanup.log");
    let mut log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&audit)
        .ok();
    let ts = misa_time::Local::now().to_rfc3339();
    let mut failures = 0usize;
    let mut freed = 0u64;
    for (path, size, is_dir) in &targets {
        let result = if *is_dir {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        };
        match result {
            Ok(()) => {
                freed += size;
                if let Some(l) = log.as_mut() {
                    let _ = writeln!(l, "{ts}\tdeleted\t{}\t{} bytes", path.display(), size);
                }
            }
            Err(e) => {
                failures += 1;
                eprintln!("  failed to delete {}: {e}", path.display());
                if let Some(l) = log.as_mut() {
                    let _ = writeln!(l, "{ts}\tfailed\t{}\t{e}", path.display());
                }
            }
        }
    }
    println!(
        "\n✓ reclaimed {} MB ({} ok, {} failed)",
        freed / 1_048_576,
        targets.len() - failures,
        failures
    );
    if failures > 0 {
        std::process::exit(1);
    }
    Ok(())
}

fn dir_size(path: &Path) -> Result<u64> {
    let mut total = 0u64;
    for entry in fs::read_dir(path)?.flatten() {
        let metadata = entry.metadata()?;
        if metadata.is_dir() {
            total += dir_size(&entry.path()).unwrap_or(0);
        } else {
            total += metadata.len();
        }
    }
    Ok(total)
}

// ── unlock ─────────────────────────────────────────────────────────────

fn unlock(data_dir: &Path, force: bool) -> Result<()> {
    let path = data_dir.join(LOCK_FILE);
    if !path.exists() {
        println!("no lock file present at {}.", path.display());
        return Ok(());
    }
    let state = DbLock::inspect(&path);
    println!("lock file: {}", path.display());
    println!("state: {:?}", state);
    let safe = matches!(state, LockState::Stale | LockState::Unreadable);
    if !safe && !force {
        bail!(
            "lock looks live ({state:?}). pass --force to remove anyway. you should only do this if you're certain no `misa db ...` is actually running."
        );
    }
    fs::remove_file(&path).context("failed to delete lock file")?;
    println!("✓ lock file removed.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repair_refuses_while_misa_holds_the_data_folder_on_any_port() {
        let dir = tempfile::tempdir().unwrap();
        let running = crate::data_folder::acquire_instance_lock(dir.path()).unwrap();
        let refused = claim_data_folder(dir.path()).err().unwrap().to_string();
        assert!(refused.contains("Misa is currently running"), "{refused}");
        drop(running);
    }

    #[test]
    fn misa_cannot_start_while_a_repair_holds_the_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        let repairing = claim_data_folder(dir.path()).unwrap();
        assert!(crate::data_folder::acquire_instance_lock(dir.path()).is_err());
        drop(repairing);
        assert!(crate::data_folder::acquire_instance_lock(dir.path()).is_ok());
    }
}
