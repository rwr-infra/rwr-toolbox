//! RExt plugin backend (spec §3 / §5.2 / §6 / §7 / §9).
//!
//! Protocol layer: manifest parsing, version compatibility rules and
//! `.rextpkg` package validation. Installed state and scanning: `plugins.yaml`
//! persistence, game directory state derivation, Workshop package discovery.
//! Install transactions: staging / backup / journal rollback plus sub-plugin
//! install, enable, disable and uninstall (spec §9.3, §9.8–§9.13).
//! Tauri command layer: thin scan / mutation commands plus the game-running
//! lock and the serializable error shape.
//! PE layer: minimal header / section table reading, the §8.3 section
//! fingerprint, the §8.4 VERSIONINFO tag reader and §8.5 EXE identification.
//! `.rextpkg` packager: deterministic sub-plugin packaging (spec §9.14).
//! EXE write layer: §8.2 fixed-length FOA patch application and §8.4
//! VERSIONINFO resource building / insertion, both on byte buffers only.

pub mod commands;
pub mod compat;
pub mod installer;
pub mod manifest;
pub mod pack;
pub mod package;
pub mod patch;
pub mod pe;
pub mod scanner;
pub mod state;
pub mod versioninfo;
