//! The local API tokens, one file each in the data directory.
//!
//! `token` is the agent token: the server, `misa auth token` and any other
//! local client read the same file, so they always agree on it.
//! `control-token` is the control token: only the Misa window reads it, and
//! only `/control/*` routes accept it. Agents never read it, so they cannot
//! change settings or stop recording.
//! Each file holds 32 bytes from the operating system's random source,
//! hex-encoded (64 characters), and is created with mode 0600.

use anyhow::{bail, Context, Result};
use rand::RngCore;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq;

const TOKEN_FILE_NAME: &str = "token";
const CONTROL_TOKEN_FILE_NAME: &str = "control-token";
const TOKEN_BYTES: usize = 32;

pub fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TOKEN_FILE_NAME)
}

pub fn control_token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(CONTROL_TOKEN_FILE_NAME)
}

/// Read the token for `data_dir`, creating the file first if it is missing.
/// Used by the server at start-up.
pub fn load_or_create_token(data_dir: &Path) -> Result<String> {
    load_or_create_at(&token_path(data_dir), "API token")
}

/// Read the token for `data_dir`. Fails when the file is missing or does
/// not hold a 64-character hex token. Used by clients of a running server.
pub fn read_token(data_dir: &Path) -> Result<String> {
    read_at(&token_path(data_dir), "API token")
}

/// Read the control token for `data_dir`, creating the file first if it is
/// missing. Used by the server at start-up.
pub fn load_or_create_control_token(data_dir: &Path) -> Result<String> {
    load_or_create_at(&control_token_path(data_dir), "control token")
}

/// Read the control token for `data_dir`. Used only by the Misa window.
pub fn read_control_token(data_dir: &Path) -> Result<String> {
    read_at(&control_token_path(data_dir), "control token")
}

fn load_or_create_at(path: &Path, name: &str) -> Result<String> {
    match create_token_file(path) {
        Ok(token) => Ok(token),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => read_at(path, name),
        Err(e) => Err(e).with_context(|| format!("creating {name} file {}", path.display())),
    }
}

fn read_at(path: &Path, name: &str) -> Result<String> {
    let contents = match std::fs::read_to_string(path) {
        Ok(c) => c,
        Err(e) if e.kind() == ErrorKind::NotFound => bail!(
            "no {name} at {}. Start Misa once with this data directory to create it.",
            path.display()
        ),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let token = contents.trim();
    if token.len() != TOKEN_BYTES * 2 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "{} does not hold a valid {name}. Delete it and start Misa to create a new one.",
            path.display()
        );
    }
    Ok(token.to_string())
}

/// Constant-time comparison of a presented token with the expected one.
/// An empty token never matches, even when the expected token is empty.
pub fn token_matches(expected: &str, presented: &str) -> bool {
    if expected.is_empty() || presented.is_empty() {
        return false;
    }
    expected.as_bytes().ct_eq(presented.as_bytes()).into()
}

fn create_token_file(path: &Path) -> std::io::Result<String> {
    let mut bytes = [0u8; TOKEN_BYTES];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(token.as_bytes())?;
    file.sync_all()?;
    Ok(token)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn creates_a_64_char_hex_token_with_owner_only_mode() {
        let dir = tempfile::tempdir().unwrap();
        let token = load_or_create_token(dir.path()).unwrap();
        assert_eq!(token.len(), 64);
        assert!(token.bytes().all(|b| b.is_ascii_hexdigit()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn second_load_and_read_return_the_same_token() {
        let dir = tempfile::tempdir().unwrap();
        let first = load_or_create_token(dir.path()).unwrap();
        assert_eq!(load_or_create_token(dir.path()).unwrap(), first);
        assert_eq!(read_token(dir.path()).unwrap(), first);
    }

    #[test]
    fn each_data_dir_gets_its_own_token() {
        let a = tempfile::tempdir().unwrap();
        let b = tempfile::tempdir().unwrap();
        assert_ne!(
            load_or_create_token(a.path()).unwrap(),
            load_or_create_token(b.path()).unwrap()
        );
    }

    #[test]
    fn read_fails_when_the_token_file_is_missing() {
        let dir = tempfile::tempdir().unwrap();
        let err = read_token(dir.path()).unwrap_err().to_string();
        assert!(err.contains("no API token"), "{err}");
    }

    #[test]
    fn read_rejects_an_empty_token_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(token_path(dir.path()), "").unwrap();
        assert!(read_token(dir.path()).is_err());
        assert!(load_or_create_token(dir.path()).is_err());
    }

    #[test]
    fn the_control_token_is_its_own_owner_only_file() {
        let dir = tempfile::tempdir().unwrap();
        let agent = load_or_create_token(dir.path()).unwrap();
        let control = load_or_create_control_token(dir.path()).unwrap();
        assert_ne!(agent, control);
        assert_eq!(read_control_token(dir.path()).unwrap(), control);
        assert_eq!(load_or_create_control_token(dir.path()).unwrap(), control);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(control_token_path(dir.path()))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn empty_tokens_never_match() {
        assert!(!token_matches("", ""));
        assert!(!token_matches("abc", ""));
        assert!(!token_matches("", "abc"));
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "abcd"));
    }
}
