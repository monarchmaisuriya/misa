//! Concrete redactor implementations.
//!
//! - [`regex`] — pure on-device, deterministic, free, fast (sub-ms).
//!   Catches structural PII (emails, cards, phones, JWTs, connection
//!   strings, common API key shapes, private-key block markers).
//! - [`national_id`] — checksum validators for structured national IDs,
//!   used by the regex pass.

pub mod national_id;
pub mod regex;
