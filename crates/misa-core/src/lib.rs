pub mod ffmpeg;
pub mod paths;
pub mod permissions;
pub mod strings;
pub mod window_pattern;
// Thin ffmpeg encoder helpers — moved out of misa-engine so that
// downstream consumers (including the commercial @misa/sdk in
// misa/sdk) can reuse the x265 pipeline without pulling the full
// engine dep tree (db, connect, a11y, etc.).
pub mod video;
pub use ffmpeg::{ffmpeg_cmd, ffmpeg_cmd_async, find_ffmpeg_path};

/// The window's name: its title, and its name in the Dock and the app menu.
pub const WINDOW_APP_NAME: &str = "Misa";

/// The window's app folder, inside `Contents/Helpers` of the main app.
pub const WINDOW_HELPER_APP: &str = "Misa.app";

/// The rule that keeps Misa's own windows out of the recording: any app whose
/// name contains "misa".
pub const WINDOW_NEVER_RECORDED: &str = "Misa::";

/// The window's app, given the main app's `Contents` folder.
pub fn window_helper_in(contents: &std::path::Path) -> std::path::PathBuf {
    contents.join("Helpers").join(WINDOW_HELPER_APP)
}

/// The window's program, given its app folder.
pub fn window_program_in(helper_app: &std::path::Path) -> std::path::PathBuf {
    helper_app.join("Contents").join("MacOS").join(TIMELINE_PROGRAM)
}

/// The window's bundle identifier, as its Info.plist sets it.
pub const TIMELINE_BUNDLE_ID: &str = "dev.misa.app.timeline";

/// The window's program inside its app, as its Info.plist names it.
pub const TIMELINE_PROGRAM: &str = "misa-timeline";

/// Tells the window that the recorder that started it writes the data key to
/// its input, so the window never reads the keychain.
pub const WINDOW_KEY_FROM_INPUT: &str = "--key-from-input";

mod language;
#[cfg(feature = "security")]
pub mod pii_removal;

#[cfg(feature = "security")]
pub use pii_removal::*;

pub use language::{Language, TESSERACT_LANGUAGES};
