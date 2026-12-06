//! RExt plugin backend (spec §3 / §5.2 / §6 / §7 / §9).
//!
//! Protocol layer: manifest parsing, version compatibility rules and
//! `.rextpkg` package validation. Installed state and scanning: `plugins.yaml`
//! persistence, game directory state derivation, Workshop package discovery.

pub mod compat;
pub mod manifest;
pub mod package;
pub mod scanner;
pub mod state;
