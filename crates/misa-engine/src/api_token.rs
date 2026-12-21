//! The local API token: one file, `<data dir>/token`, read by every client.
//!
//! The server, `misa auth token` and any other local client read the same
//! file for the data directory in use, so they always agree on the token.
//! The file holds 32 bytes from the operating system's random source,
//! hex-encoded (64 characters), and is created with mode 0600.

use anyhow::{bail, Context, Result};
use rand::RngCore;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use subtle::ConstantTimeEq;

const TOKEN_FILE_NAME: &str = "token";
const TOKEN_BYTES: usize = 32;

pub fn token_path(data_dir: &Path) -> PathBuf {
    data_dir.join(TOKEN_FILE_NAME)
}

/// Read the token for `data_dir`, creating the file first if it is missing.
/// Used by the server at start-up.
pub fn load_or_create_token(data_dir: &Path) -> Result<String> {
    let path = token_path(data_dir);
    match create_token_file(&path) {
        Ok(token) => Ok(token),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => read_token(data_dir),
        Err(e) => Err(e).with_context(|| format!("creating API token file {}", path.display())),
    }
}

/// Read the token for `data_dir`. Fails when the file is missing or does
/// not hold a 64-character hex token. Used by clients of a running server.
pub fn read_token(data_dir: &Path) -> Result<String> {
    let path = token_path(data_dir);
    let contents = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) if e.kind() == ErrorKind::NotFound => bail!(
            "no API token at {}. Start Misa once with this data directory to create it.",
            path.display()
        ),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let token = contents.trim();
    if token.len() != TOKEN_BYTES * 2 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!(
            "{} does not hold a valid API token. Delete it and start Misa to create a new one.",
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
    fn empty_tokens_never_match() {
        assert!(!token_matches("", ""));
        assert!(!token_matches("abc", ""));
        assert!(!token_matches("", "abc"));
        assert!(token_matches("abc", "abc"));
        assert!(!token_matches("abc", "abd"));
        assert!(!token_matches("abc", "abcd"));
    }
}
