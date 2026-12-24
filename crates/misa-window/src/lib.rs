//! The Misa window: chat, the recorded day, calls, notes and settings.
//!
//! A program of its own, drawn as a web page by Dioxus. It reads what Misa
//! recorded and cannot change it, so it works while Misa is stopped and
//! cannot disturb a recording.

pub mod app;
mod cli;
mod day;
#[cfg(test)]
mod fake_misa;
#[allow(dead_code, unused)]
mod hooks;
mod local_api;
mod markdown;
pub mod open;
pub mod page;
mod pages;
mod picture;
mod pictures;
#[allow(dead_code)]
mod parts;
pub mod readers;
mod recorder;
mod search;
mod sidebar;
mod sound;
mod speech;
#[allow(dead_code, unused)]
mod ui;
mod window_prefs;

pub use recorder::reopen_with_key;
pub use sound::{microphone_in_use, Sound, Speakers};
