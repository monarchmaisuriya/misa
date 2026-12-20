//! Re-export of the encoder helpers. The real implementation lives in
//! `misa_core::video` now so downstream consumers (the commercial
//! `@misa/sdk`) can use the same x265 pipeline without pulling the
//! engine's full dep tree. Internal callers here
//! (`snapshot_compaction`, `routes::frames`) keep the old
//! `misa_engine::video::*` import path thanks to this re-export.

pub use misa_core::video::*;
