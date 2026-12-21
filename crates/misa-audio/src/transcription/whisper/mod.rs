pub mod batch;
mod detect_language;
mod language_parts;
pub use detect_language::detect_language;
pub mod model;
#[cfg(target_os = "macos")]
pub mod quit;
