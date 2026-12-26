//! Weapons directory scanner module
//!
//! Scans RWR game directory for weapon XML files, parses them with template inheritance resolution,
//! and returns structured weapon data to the frontend.

mod icons;
mod models;
mod parse;
mod scan;

pub use icons::{
    __cmd__get_texture_path, __cmd__get_weapon_icon_base64, __cmd__open_file_in_editor,
    __tauri_command_name_get_texture_path, __tauri_command_name_get_weapon_icon_base64,
    __tauri_command_name_open_file_in_editor, get_texture_path, get_weapon_icon_base64,
    open_file_in_editor,
};
// Re-exported so the original `weapons::*` public paths stay valid. The module
// itself is private under `lib.rs`, so the compiler considers these re-exports
// unused within the crate.
#[allow(unused_imports)]
pub use models::{ScanError, StanceAccuracy, ValidationResult, Weapon, WeaponScanResult};
pub use scan::{
    __cmd__scan_weapons, __cmd__scan_weapons_collect, __cmd__validate_game_path,
    __tauri_command_name_scan_weapons, __tauri_command_name_scan_weapons_collect,
    __tauri_command_name_validate_game_path, scan_weapons, scan_weapons_collect,
    validate_game_path,
};
