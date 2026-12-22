//! The timeline window: one recorded day, its pictures and its calls.
//!
//! A program of its own. It reads what Misa recorded and cannot change it, so
//! it works while Misa is stopped and cannot disturb a recording.

mod day;
mod picture;
mod search;
mod sound;
mod text_field;
mod theme;
mod window;

pub use sound::{microphone_in_use, Sound, Speakers};
pub use theme::Icons;
pub use window::{keys, MicrophoneCheck, Quit, Timeline};
