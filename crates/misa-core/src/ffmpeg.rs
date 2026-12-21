use log::{debug, error};
use once_cell::sync::Lazy;
use std::path::PathBuf;
use which::which;

#[cfg(not(windows))]
const EXECUTABLE_NAME: &str = "ffmpeg";

#[cfg(windows)]
const EXECUTABLE_NAME: &str = "ffmpeg.exe";

static FFMPEG_PATH: Lazy<Option<PathBuf>> = Lazy::new(find_ffmpeg_path_internal);

pub fn find_ffmpeg_path() -> Option<PathBuf> {
    FFMPEG_PATH.as_ref().map(|p| p.clone())
}

/// Create a `std::process::Command` for ffmpeg with `CREATE_NO_WINDOW` on Windows.
pub fn ffmpeg_cmd(path: impl AsRef<std::ffi::OsStr>) -> std::process::Command {
    #[cfg(not(windows))]
    {
        std::process::Command::new(path)
    }

    #[cfg(windows)]
    {
        let mut cmd = std::process::Command::new(path);
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        cmd
    }
}

/// Create a `tokio::process::Command` for ffmpeg with `CREATE_NO_WINDOW` on Windows.
pub fn ffmpeg_cmd_async(path: impl AsRef<std::ffi::OsStr>) -> tokio::process::Command {
    #[cfg(not(windows))]
    {
        tokio::process::Command::new(path)
    }

    #[cfg(windows)]
    {
        let mut cmd = tokio::process::Command::new(path);
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        cmd
    }
}

/// True when a usable ffprobe exists next to the given ffmpeg binary, OR
/// somewhere on PATH. Frame extraction requires both — if we return an
/// ffmpeg path without a matching ffprobe we get runtime 500s from
/// `get_ffprobe_path`. Callers should fall through to the next discovery
/// source when this returns false.
fn has_matching_ffprobe(ffmpeg_path: &std::path::Path) -> bool {
    #[cfg(windows)]
    let sibling_names = ["ffprobe.exe", "ffprobe"];
    #[cfg(not(windows))]
    let sibling_names = ["ffprobe"];

    for name in sibling_names {
        if ffmpeg_path.with_file_name(name).exists() {
            return true;
        }
    }

    #[cfg(not(windows))]
    let probe_name = "ffprobe";
    #[cfg(windows)]
    let probe_name = "ffprobe.exe";
    which(probe_name).is_ok()
}

fn find_ffmpeg_path_internal() -> Option<PathBuf> {
    let found = find_ffmpeg_in(&ffmpeg_candidates());
    if found.is_none() {
        error!(
            "ffmpeg and ffprobe not found next to Misa, on PATH, or in /opt/homebrew/bin or /usr/local/bin; install them with: brew install ffmpeg"
        );
    }
    found
}

/// Places to look for ffmpeg, in order. Misa never downloads ffmpeg and never
/// edits shell files: an app opened from Finder may not have Homebrew on PATH,
/// so Homebrew's fixed folders are listed after PATH.
fn ffmpeg_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe_path) = std::env::current_exe() {
        if let Some(exe_folder) = exe_path.parent() {
            candidates.push(exe_folder.join(EXECUTABLE_NAME));
            candidates.push(exe_folder.join("../Resources").join(EXECUTABLE_NAME));
        }
    }
    if let Ok(path) = which(EXECUTABLE_NAME) {
        candidates.push(path);
    }
    candidates.push(PathBuf::from("/opt/homebrew/bin").join(EXECUTABLE_NAME));
    candidates.push(PathBuf::from("/usr/local/bin").join(EXECUTABLE_NAME));
    candidates
}

/// First candidate that exists and has an ffprobe beside it or on PATH.
/// Frame extraction needs both programs.
fn find_ffmpeg_in(candidates: &[PathBuf]) -> Option<PathBuf> {
    for candidate in candidates {
        if candidate.is_file() && has_matching_ffprobe(candidate) {
            debug!("found ffmpeg: {:?}", candidate);
            return Some(candidate.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_needs_an_ffprobe_beside_it() {
        let only_ffmpeg = tempfile::tempdir().unwrap();
        let both = tempfile::tempdir().unwrap();
        std::fs::write(only_ffmpeg.path().join("ffmpeg"), b"").unwrap();
        std::fs::write(both.path().join("ffmpeg"), b"").unwrap();
        std::fs::write(both.path().join("ffprobe"), b"").unwrap();
        let missing = PathBuf::from("/nonexistent-misa-test/ffmpeg");
        let candidates = vec![missing, both.path().join("ffmpeg")];
        assert_eq!(find_ffmpeg_in(&candidates), Some(both.path().join("ffmpeg")));
        if which("ffprobe").is_err() {
            assert_eq!(find_ffmpeg_in(&[only_ffmpeg.path().join("ffmpeg")]), None);
        }
    }

    #[test]
    fn homebrew_folders_are_searched_after_path() {
        let candidates = ffmpeg_candidates();
        let n = candidates.len();
        assert_eq!(candidates[n - 2], PathBuf::from("/opt/homebrew/bin/ffmpeg"));
        assert_eq!(candidates[n - 1], PathBuf::from("/usr/local/bin/ffmpeg"));
    }
}
