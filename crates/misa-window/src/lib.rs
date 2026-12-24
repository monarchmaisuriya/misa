//! The timeline window: one recorded day, its pictures and its calls.
//!
//! A program of its own. It reads what Misa recorded and cannot change it, so
//! it works while Misa is stopped and cannot disturb a recording.

mod cli;
mod controls;
mod day;
pub mod fonts;
mod local_api;
mod markdown;
mod picture;
pub mod popup;
mod recorder;
mod search;
mod sections;
pub mod shell;
mod sound;
mod speech;
mod text_field;
mod theme;
mod window;
mod window_prefs;

pub use recorder::reopen_with_key;
pub use sound::{microphone_in_use, Sound, Speakers};
pub use theme::{Icons, WINDOW_BUTTONS_LEFT, WINDOW_BUTTONS_TOP, WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};
pub use window::{keys, MicrophoneCheck, Quit, Timeline};
