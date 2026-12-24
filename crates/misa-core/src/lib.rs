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

/// The name of the timeline window's app. The recorder leaves its windows out
/// by this name, so the window must use it too.
pub const TIMELINE_APP_NAME: &str = "Misa Timeline";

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
