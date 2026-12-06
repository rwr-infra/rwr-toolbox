//! RExt plugin protocol layer (spec §3 / §6 / §7).
//!
//! Checkpoint 1 covers manifest parsing, version compatibility rules and
//! `.rextpkg` package validation.

pub mod compat;
pub mod manifest;
pub mod package;
