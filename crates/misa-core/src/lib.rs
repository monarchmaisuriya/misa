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

mod language;
#[cfg(feature = "security")]
pub mod pii_removal;

#[cfg(feature = "security")]
pub use pii_removal::*;

pub use language::{Language, TESSERACT_LANGUAGES};
