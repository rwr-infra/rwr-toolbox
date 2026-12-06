//! RExt plugin backend (spec §3 / §5.2 / §6 / §7 / §9).
//!
//! Protocol layer: manifest parsing, version compatibility rules and
//! `.rextpkg` package validation. Installed state and scanning: `plugins.yaml`
//! persistence, game directory state derivation, Workshop package discovery.
//! Install transactions: staging / backup / journal rollback plus sub-plugin
//! install, enable, disable and uninstall (spec §9.3, §9.8–§9.13).
//! Tauri command layer: thin scan / mutation commands plus the game-running
//! lock and the serializable error shape.

pub mod commands;
pub mod compat;
pub mod installer;
pub mod manifest;
pub mod package;
pub mod scanner;
pub mod state;
