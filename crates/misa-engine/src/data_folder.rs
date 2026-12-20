//! Rules for the data folder: it is readable by its owner only, and only
//! one recorder uses it at a time.
//!
//! Two recorders would write the same database and fight over the API port.
//! The lock is an advisory `flock` on `<data dir>/misa.lock`. The kernel drops
//! it when the process exits, even on a crash, so a stale file never blocks
//! the next start. The file holds the owner's pid for the error message.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::os::unix::io::AsRawFd;
use std::path::Path;

pub const LOCK_FILE_NAME: &str = "misa.lock";

/// Sets the folder to mode 0700. The folder holds the database and the API
/// token, so other users on the Mac must not list or read it.
pub fn make_private(data_dir: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(data_dir, std::fs::Permissions::from_mode(0o700))
}

/// Held for the life of the recorder; dropping it releases the lock.
pub struct InstanceLock {
    _file: File,
}

pub fn acquire_instance_lock(data_dir: &Path) -> Result<InstanceLock, String> {
    let path = data_dir.join(LOCK_FILE_NAME);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&path)
        .map_err(|e| format!("failed to open {}: {}", path.display(), e))?;

    // SAFETY: flock only reads the descriptor, which `file` keeps open.
    let locked = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0;
    if !locked {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(libc::EWOULDBLOCK) {
            return Err(format!("failed to lock {}: {}", path.display(), error));
        }
        let mut owner = String::new();
        let _ = file.read_to_string(&mut owner);
        return Err(match owner.trim().parse::<u32>() {
            Ok(pid) => format!("misa is already running (pid {})", pid),
            Err(_) => "misa is already running".to_string(),
        });
    }

    file.set_len(0)
        .and_then(|_| file.rewind())
        .and_then(|_| write!(file, "{}", std::process::id()))
        .map_err(|e| format!("failed to write {}: {}", path.display(), e))?;
    Ok(InstanceLock { _file: file })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_data_folder_becomes_owner_only() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        make_private(dir.path()).unwrap();
        let mode = std::fs::metadata(dir.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }

    #[test]
    fn a_second_start_names_the_running_pid() {
        let dir = tempfile::tempdir().unwrap();
        let first = acquire_instance_lock(dir.path()).unwrap();
        let message = acquire_instance_lock(dir.path()).err().unwrap();
        assert_eq!(message, format!("misa is already running (pid {})", std::process::id()));

        drop(first);
        assert!(acquire_instance_lock(dir.path()).is_ok());
    }
}
