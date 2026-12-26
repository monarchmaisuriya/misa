//! Sealed files: how Misa encrypts the pictures, videos and audio it records.
//!
//! A sealed file is `MISASEAL`, a version byte and a 32-byte random salt,
//! then the content in segments of up to 64 KiB, each encrypted with
//! ChaCha20-Poly1305 and followed by its 16-byte tag. Each file gets its own
//! key, derived from the data key and the file's salt with HKDF-SHA256. The
//! segment nonce counts segments and marks the last one, so a reordered,
//! truncated or extended file fails to open instead of opening short.
//!
//! A process that never set a data key (every test) writes plain files.
//! Readers accept both, so files recorded before encryption stay readable.

use crate::data_file::data_key;
use crate::DataKey;
use chacha20poly1305::aead::stream::{DecryptorBE32, EncryptorBE32};
use chacha20poly1305::aead::KeyInit;
use chacha20poly1305::ChaCha20Poly1305;
use hkdf::Hkdf;
use rand::RngCore;
use sha2::Sha256;
use std::fs;
use std::io::{self, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

/// The first bytes of every sealed file.
pub const SEAL_MAGIC: &[u8; 8] = b"MISASEAL";
const VERSION: u8 = 1;
const SALT_LEN: usize = 32;
const HEADER_LEN: usize = SEAL_MAGIC.len() + 1 + SALT_LEN;
const SEGMENT: usize = 64 * 1024;
const TAG: usize = 16;
const KEY_INFO: &[u8] = b"misa sealed file v1";

/// True when `bytes` starts like a sealed file.
pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.starts_with(SEAL_MAGIC)
}

fn file_cipher(key: &DataKey, salt: &[u8]) -> ChaCha20Poly1305 {
    let mut file_key = [0u8; 32];
    Hkdf::<Sha256>::new(Some(salt), key)
        .expand(KEY_INFO, &mut file_key)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    ChaCha20Poly1305::new(&file_key.into())
}

fn sealing_failed() -> io::Error {
    io::Error::other("could not encrypt a recorded file")
}

fn cannot_open() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "sealed file is damaged or was sealed with another key")
}

/// Disk space a new sealed file needs, including its final authentication tag.
pub fn sealed_size(len: usize) -> usize {
    HEADER_LEN + len + len.div_ceil(SEGMENT).max(1) * TAG
}

/// Encrypts `plain` into a sealed file's bytes.
pub fn seal(key: &DataKey, plain: &[u8]) -> io::Result<Vec<u8>> {
    let mut salt = [0u8; SALT_LEN];
    rand::rngs::OsRng.fill_bytes(&mut salt);
    let mut out = Vec::with_capacity(HEADER_LEN + plain.len() + (plain.len() / SEGMENT + 1) * TAG);
    out.extend_from_slice(SEAL_MAGIC);
    out.push(VERSION);
    out.extend_from_slice(&salt);
    let mut sealer = EncryptorBE32::from_aead(file_cipher(key, &salt), &Default::default());
    let mut segments = plain.chunks(SEGMENT).peekable();
    if segments.peek().is_none() {
        out.extend(sealer.encrypt_last(&[][..]).map_err(|_| sealing_failed())?);
        return Ok(out);
    }
    while let Some(segment) = segments.next() {
        if segments.peek().is_some() {
            out.extend(sealer.encrypt_next(segment).map_err(|_| sealing_failed())?);
        } else {
            out.extend(sealer.encrypt_last(segment).map_err(|_| sealing_failed())?);
            break;
        }
    }
    Ok(out)
}

/// Decrypts a sealed file's bytes. Fails on a damaged, cut or extended file
/// and on the wrong key.
pub fn unseal(key: &DataKey, sealed: &[u8]) -> io::Result<Vec<u8>> {
    if sealed.len() < HEADER_LEN + TAG || !is_sealed(sealed) {
        return Err(cannot_open());
    }
    if sealed[SEAL_MAGIC.len()] != VERSION {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "sealed file has an unknown version"));
    }
    let salt = &sealed[SEAL_MAGIC.len() + 1..HEADER_LEN];
    let body = &sealed[HEADER_LEN..];
    let mut opener = DecryptorBE32::from_aead(file_cipher(key, salt), &Default::default());
    let mut out = Vec::with_capacity(body.len());
    let mut segments = body.chunks(SEGMENT + TAG).peekable();
    while let Some(segment) = segments.next() {
        if segments.peek().is_some() {
            out.extend(opener.decrypt_next(segment).map_err(|_| cannot_open())?);
        } else {
            out.extend(opener.decrypt_last(segment).map_err(|_| cannot_open())?);
            break;
        }
    }
    Ok(out)
}

/// Reads a recorded file's content: decrypted when it is sealed, as is when
/// it is plain. A sealed file without this process's data key is an error.
pub fn read_data_file(path: &Path) -> io::Result<Vec<u8>> {
    let bytes = fs::read(path)?;
    if !is_sealed(&bytes) {
        return Ok(bytes);
    }
    unseal_data(&bytes)
}

/// Decrypt an already opened file without accepting unsealed content.
pub fn unseal_data(bytes: &[u8]) -> io::Result<Vec<u8>> {
    let key = data_key().ok_or_else(|| {
        io::Error::new(io::ErrorKind::PermissionDenied, "this recorded file is encrypted and Misa's data key is not loaded")
    })?;
    unseal(key, bytes)
}

/// Reads a recorded text file, such as a note or a saved chat, as UTF-8.
pub fn read_data_text(path: &Path) -> io::Result<String> {
    String::from_utf8(read_data_file(path)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

/// Writes a recorded file: sealed when this process has a data key, plain
/// otherwise. The content goes to a temporary file that is flushed to disk
/// and then renamed over `path`, so a crash never leaves half a file. It
/// holds the path lock, so `seal_in_place` can never rename an older copy
/// over this write.
///
/// The folder is not flushed after the rename. Recordings are written many
/// times a second, a folder flush costs about 5 ms each, and a new file had
/// no folder flush before encryption either: after a power cut the newest
/// files may be missing, but none is ever half written.
pub fn write_data_file(path: &Path, content: &[u8]) -> io::Result<()> {
    let _held = lock_path(path);
    match data_key() {
        Some(key) => write_through_temporary(path, &seal(key, content)?, FolderFlush::Skip),
        None => write_through_temporary(path, content, FolderFlush::Skip),
    }
}

/// Writes `bytes` to `path` through a temporary file in the same folder,
/// readable only by this user, then flushes the folder so the rename itself
/// survives a power cut.
pub fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_through_temporary(path, bytes, FolderFlush::After)
}

#[derive(Clone, Copy, PartialEq)]
enum FolderFlush {
    After,
    Skip,
}

fn write_through_temporary(path: &Path, bytes: &[u8], folder_flush: FolderFlush) -> io::Result<()> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let result = (|| {
        // A temporary file left by a crash may have any mode, so it is
        // removed and created fresh rather than reused.
        match fs::remove_file(&temporary) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&temporary)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        if folder_flush == FolderFlush::After {
            if let Some(folder) = path.parent() {
                fs::File::open(folder)?.sync_all()?;
            }
        }
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

static WORK_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sets the folder, readable only by this user, where sealed files are
/// decrypted into files with no name for tools such as ffmpeg. Set once at
/// startup next to the data key; the first call wins.
pub fn set_work_dir(dir: PathBuf) {
    let _ = WORK_DIR.set(dir);
}

fn work_dir() -> io::Result<&'static Path> {
    WORK_DIR.get().map(PathBuf::as_path).ok_or_else(|| io::Error::other("Misa's work folder for encrypted files is not set"))
}

/// The work folder set by [`set_work_dir`].
pub fn work_folder() -> io::Result<PathBuf> {
    work_dir().map(Path::to_path_buf)
}

/// True when this process writes sealed files.
pub fn seals_new_files() -> bool {
    data_key().is_some()
}

/// Gives `file` to the program `command` starts as file descriptor
/// `child_fd`, for ffmpeg's `-fd <child_fd>` option. The child reads from
/// the start of the file: a handed-over file shares its read position with
/// this process, so an earlier tool's reads would otherwise move it.
pub fn give_to_child(command: &mut std::process::Command, file: &fs::File, child_fd: i32) {
    use std::os::fd::AsRawFd;
    use std::os::unix::process::CommandExt;
    let raw = file.as_raw_fd();
    // SAFETY: the closure runs in the child between fork and exec and only
    // calls dup2, fcntl and lseek, which are async-signal-safe.
    unsafe {
        command.pre_exec(move || {
            if raw == child_fd {
                let flags = libc::fcntl(raw, libc::F_GETFD);
                if flags < 0 || libc::fcntl(raw, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(io::Error::last_os_error());
                }
            } else if libc::dup2(raw, child_fd) < 0 {
                return Err(io::Error::last_os_error());
            }
            if libc::lseek(child_fd, 0, libc::SEEK_SET) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// A recorded file made ready for a tool such as ffmpeg that reads by path.
pub enum ToolInput {
    /// A plain file the tool reads in place.
    Path(PathBuf),
    /// A sealed file's content in a temporary file with no name, which only
    /// this open handle reaches. Hand it to the tool as a file descriptor.
    Unnamed(fs::File),
}

impl ToolInput {
    /// The ffmpeg input arguments for this file, given as `child_fd` when
    /// it has no name. Call [`ToolInput::attach`] on the same command.
    pub fn ffmpeg_input_args(&self, child_fd: i32) -> Vec<std::ffi::OsString> {
        match self {
            ToolInput::Path(path) => vec!["-i".into(), path.into()],
            ToolInput::Unnamed(_) => vec!["-fd".into(), child_fd.to_string().into(), "-i".into(), "fd:".into()],
        }
    }

    /// Hands a file with no name to `command` as `child_fd`.
    pub fn attach(&self, command: &mut std::process::Command, child_fd: i32) {
        if let ToolInput::Unnamed(file) = self {
            give_to_child(command, file, child_fd);
        }
    }

    /// The file name a tool such as ffprobe takes as its last argument:
    /// the path, or `fd:` after `-fd <child_fd>`.
    pub fn probe_args(&self, child_fd: i32) -> Vec<std::ffi::OsString> {
        match self {
            ToolInput::Path(path) => vec![path.into()],
            ToolInput::Unnamed(_) => vec!["-fd".into(), child_fd.to_string().into(), "fd:".into()],
        }
    }
}

/// Prepares `path` for a tool. A sealed file is decrypted into a file with
/// no name in the work folder set by [`set_work_dir`].
pub fn tool_input(path: &Path) -> io::Result<ToolInput> {
    tool_input_in(path, work_dir)
}

fn tool_input_in(path: &Path, work_dir: impl FnOnce() -> io::Result<&'static Path>) -> io::Result<ToolInput> {
    let mut magic = [0u8; SEAL_MAGIC.len()];
    let starts_sealed = {
        use std::io::Read;
        let mut file = fs::File::open(path)?;
        file.read_exact(&mut magic).is_ok() && &magic == SEAL_MAGIC
    };
    if !starts_sealed {
        return Ok(ToolInput::Path(path.to_path_buf()));
    }
    let content = read_data_file(path)?;
    let mut file = unnamed_file(work_dir()?)?;
    file.write_all(&content)?;
    file.flush()?;
    file.rewind()?;
    Ok(ToolInput::Unnamed(file))
}

/// A temporary file with no name in `work_dir`, which is created readable
/// only by this user.
pub fn unnamed_file(work_dir: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new().recursive(true).mode(0o700).create(work_dir)?;
    fs::set_permissions(work_dir, fs::Permissions::from_mode(0o700))?;
    tempfile::tempfile_in(work_dir)
}

/// A private folder for plain copies a task needs by name, such as an
/// export's frames. It holds a lock on a file inside while it exists, so
/// [`remove_abandoned_work`] removes only folders whose task ended without
/// cleaning up (a crash or a kill), never one another process still uses.
pub struct WorkFolder {
    dir: tempfile::TempDir,
    _held: fs::File,
}

impl AsRef<Path> for WorkFolder {
    fn as_ref(&self) -> &Path {
        self.dir.path()
    }
}

const WORK_FOLDER_PREFIX: &str = "work-";
const HELD_FILE: &str = ".held";

/// Makes a [`WorkFolder`] in `work_dir`, after removing abandoned ones.
pub fn new_work_folder(work_dir: &Path) -> io::Result<WorkFolder> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    fs::DirBuilder::new().recursive(true).mode(0o700).create(work_dir)?;
    fs::set_permissions(work_dir, fs::Permissions::from_mode(0o700))?;
    remove_abandoned_work(work_dir);
    let dir = tempfile::Builder::new().prefix(WORK_FOLDER_PREFIX).tempdir_in(work_dir)?;
    let held = fs::OpenOptions::new().create(true).write(true).mode(0o600).open(dir.path().join(HELD_FILE))?;
    // SAFETY: flock only reads the descriptor, which `held` keeps open.
    if unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(WorkFolder { dir, _held: held })
}

/// Removes work folders whose lock no process holds, and returns how many.
/// A folder without its lock file yet is being made, so it is kept.
pub fn remove_abandoned_work(work_dir: &Path) -> usize {
    use std::os::fd::AsRawFd;
    let Ok(entries) = fs::read_dir(work_dir) else { return 0 };
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        let is_work_folder = entry.file_name().to_string_lossy().starts_with(WORK_FOLDER_PREFIX)
            && fs::symlink_metadata(&path).is_ok_and(|m| m.is_dir());
        if !is_work_folder {
            continue;
        }
        let Ok(held) = fs::OpenOptions::new().write(true).open(path.join(HELD_FILE)) else { continue };
        // SAFETY: flock only reads the descriptor, which `held` keeps open.
        let free = unsafe { libc::flock(held.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
        if free && fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

static LOCKED_PATHS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static PATH_UNLOCKED: std::sync::Condvar = std::sync::Condvar::new();

/// Held while one task changes a recorded file. Dropping it lets the next
/// task with the same path go on.
pub struct PathLock(PathBuf);

/// Waits until no other task holds `path`, then holds it. Everything that
/// deletes or replaces an existing recorded file takes this lock, and so does
/// the task that seals older files, from its read until its rename. So a file
/// is never sealed from content another task has just replaced, and a deleted
/// file never comes back.
pub fn lock_path(path: &Path) -> PathLock {
    let mut locked = LOCKED_PATHS.lock().unwrap_or_else(|e| e.into_inner());
    while locked.iter().any(|p| p == path) {
        locked = PATH_UNLOCKED.wait(locked).unwrap_or_else(|e| e.into_inner());
    }
    locked.push(path.to_path_buf());
    PathLock(path.to_path_buf())
}

impl Drop for PathLock {
    fn drop(&mut self) {
        let mut locked = LOCKED_PATHS.lock().unwrap_or_else(|e| e.into_inner());
        locked.retain(|p| p != &self.0);
        PATH_UNLOCKED.notify_all();
    }
}

/// Deletes a recorded file while holding its lock, so a sealing task cannot
/// write it back.
pub fn remove_data_file(path: &Path) -> io::Result<()> {
    let _held = lock_path(path);
    fs::remove_file(path)
}

/// True when `path` holds bytes that `seal_in_place` would seal: it is not
/// empty and does not start like a sealed file.
pub fn is_unsealed_file(path: &Path) -> io::Result<bool> {
    use std::io::Read;
    let mut start = Vec::with_capacity(SEAL_MAGIC.len());
    fs::File::open(path)?.take(SEAL_MAGIC.len() as u64).read_to_end(&mut start)?;
    Ok(!start.is_empty() && !is_sealed(&start))
}

/// Seals `path` in place when it is a plain file and a data key is set.
/// Returns whether it sealed the file. A file deleted meanwhile is skipped.
pub fn seal_in_place(path: &Path) -> io::Result<bool> {
    let Some(key) = data_key() else { return Ok(false) };
    let _held = lock_path(path);
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if content.is_empty() || is_sealed(&content) {
        return Ok(false);
    }
    write_atomically(path, &seal(key, &content)?)?;
    Ok(true)
}

/// Writes a sealed file back as plain bytes, under the same lock as
/// `seal_in_place`. Returns whether the file was changed: a missing, empty
/// or already plain file is left alone. For going back to a build without
/// encryption.
pub fn unseal_in_place(path: &Path) -> io::Result<bool> {
    let Some(key) = data_key() else { return Ok(false) };
    let _held = lock_path(path);
    let content = match fs::read(path) {
        Ok(content) => content,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    if !is_sealed(&content) {
        return Ok(false);
    }
    write_atomically(path, &unseal(key, &content)?)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: DataKey = [7; 32];

    #[test]
    fn content_of_every_size_comes_back_unchanged() {
        for len in [0, 1, SEGMENT - 1, SEGMENT, SEGMENT + 1, 3 * SEGMENT, 3 * SEGMENT + 17] {
            let plain: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let sealed = seal(&KEY, &plain).unwrap();
            assert!(is_sealed(&sealed));
            assert_eq!(unseal(&KEY, &sealed).unwrap(), plain, "length {len}");
        }
    }

    #[test]
    fn the_content_does_not_appear_in_the_sealed_bytes() {
        let plain = b"a password typed on screen".repeat(100);
        let sealed = seal(&KEY, &plain).unwrap();
        assert!(!sealed.windows(26).any(|w| w == b"a password typed on screen"));
    }

    #[test]
    fn the_same_content_seals_differently_each_time() {
        assert_ne!(seal(&KEY, b"same").unwrap(), seal(&KEY, b"same").unwrap());
    }

    #[test]
    fn a_wrong_key_cannot_open_it() {
        let sealed = seal(&KEY, b"recorded").unwrap();
        assert!(unseal(&[8; 32], &sealed).is_err());
    }

    #[test]
    fn a_changed_byte_is_refused() {
        let mut sealed = seal(&KEY, &vec![1u8; 2 * SEGMENT]).unwrap();
        let last = sealed.len() - 1;
        sealed[HEADER_LEN + 5] ^= 1;
        assert!(unseal(&KEY, &sealed).is_err());
        sealed[HEADER_LEN + 5] ^= 1;
        sealed[last] ^= 1;
        assert!(unseal(&KEY, &sealed).is_err());
    }

    #[test]
    fn a_file_cut_at_a_segment_boundary_is_refused() {
        let sealed = seal(&KEY, &vec![1u8; 3 * SEGMENT]).unwrap();
        let two_segments = HEADER_LEN + 2 * (SEGMENT + TAG);
        assert!(unseal(&KEY, &sealed[..two_segments]).is_err());
        assert!(unseal(&KEY, &sealed[..sealed.len() - 3]).is_err());
    }

    #[test]
    fn a_file_with_a_segment_added_is_refused() {
        let mut sealed = seal(&KEY, &vec![1u8; SEGMENT]).unwrap();
        let first = sealed[HEADER_LEN..HEADER_LEN + SEGMENT + TAG].to_vec();
        sealed.extend_from_slice(&first);
        assert!(unseal(&KEY, &sealed).is_err());
    }

    #[test]
    fn a_header_only_file_is_refused() {
        let sealed = seal(&KEY, b"").unwrap();
        assert!(unseal(&KEY, &sealed[..HEADER_LEN]).is_err());
    }

    #[test]
    fn plain_files_are_read_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.jpg");
        fs::write(&path, b"\xFF\xD8plain jpeg").unwrap();
        assert_eq!(read_data_file(&path).unwrap(), b"\xFF\xD8plain jpeg");
    }

    #[test]
    fn writing_leaves_no_temporary_file_and_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        write_atomically(&path, b"content").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"content");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_plain_file_goes_to_a_tool_by_its_path() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("old.mp4");
        fs::write(&path, b"plain").unwrap();
        let no_work_dir = || Err(io::Error::other("a plain file needs no work folder"));
        assert!(matches!(tool_input_in(&path, no_work_dir).unwrap(), ToolInput::Path(p) if p == path));
    }

    #[test]
    fn the_unnamed_file_leaves_nothing_in_the_work_folder() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("tmp");
        let mut file = unnamed_file(&work).unwrap();
        file.write_all(b"x").unwrap();
        assert_eq!(fs::read_dir(&work).unwrap().count(), 0);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&work).unwrap().permissions().mode() & 0o777, 0o700);
    }
}
