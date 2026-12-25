//! Rules for Misa's writing help. Every decision about a key press, a
//! suggestion, a snippet or an action is made here as plain Rust, so it is
//! tested without a Mac permission. The macOS parts in `misa-engine` only
//! carry out what these rules return.

pub mod actions;
pub mod clean;
pub mod emoji;
pub mod extension;
pub mod keys;
pub mod learn;
pub mod math;
pub mod rules;
pub mod settings;
pub mod snippet;
pub mod stats;
pub mod suggest;
pub mod transform;
pub mod typo;
