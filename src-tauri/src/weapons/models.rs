//! Weapon data models and raw XML parsing structures.

use serde::{Deserialize, Serialize};

/// Main weapon structure with all attributes from XML
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")] // Apply camelCase to all fields by default
pub struct Weapon {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub name: String,
    /// Weapon type tag from <tag name="..."/> element (e.g., "assault", "smg")
    #[serde(rename = "tag")]
    pub tag: String,
    /// Weapon class numeric value from <specification class="..."/> attribute (e.g., 0, 1, 2)
    #[serde(rename = "class")]
    pub class: i32,
    /// Icon filename from <hud_icon filename="..."/> element (e.g., "hud_ak47.png")
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hud_icon: Option<String>,
    pub magazine_size: f64,
    pub kill_probability: f64,
    pub retrigger_time: f64,
    pub burst_shots: Option<f64>,
    pub spread_range: Option<f64>,
    pub sight_range_modifier: Option<f64>,
    pub projectile_speed: Option<f64>,
    pub barrel_offset: Option<f64>,
    pub projectiles_per_shot: Option<f64>,
    pub reload_time: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub accuracy_factor: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sustained_fire_grow_step: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sustained_fire_diminish_rate: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_shoot_standing: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_shoot_crouching: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commonness_value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_class: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub damage: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blast_radius: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blast_push: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_modifier: Option<f64>,
    pub encumbrance: Option<f64>,
    pub price: Option<f64>,
    pub suppressed: bool,
    pub can_respawn_with: bool,
    pub in_stock: bool,
    pub chain_variants: Vec<String>,
    pub stance_accuracies: Vec<StanceAccuracy>,
    pub file_path: String,
    pub source_file: String,
    pub source_directory: String,
    pub package_name: String,
    /// Error message if template resolution failed (optional)
    #[serde(skip_serializing_if = "Option::is_none")]
    #[serde(rename = "templateError")]
    pub template_error: Option<String>,
}

/// Stance accuracy values
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StanceAccuracy {
    pub stance: String,
    pub accuracy: f64,
}

/// Error during weapon scanning
#[derive(Debug, Serialize, Clone)]
pub struct ScanError {
    pub file: String,
    pub error: String,
    pub severity: String,
}

/// Result from weapon scanning
#[derive(Debug, Serialize)]
pub struct WeaponScanResult {
    pub weapons: Vec<Weapon>,
    pub errors: Vec<ScanError>,
    #[serde(rename = "duplicateKeys")]
    pub duplicate_keys: Vec<String>,
    #[serde(rename = "scanTime")]
    pub scan_time: u64,
}

/// Validation result for game path
#[derive(Debug, Serialize)]
pub struct ValidationResult {
    pub valid: bool,
    #[serde(rename = "weaponsPath")]
    pub weapons_path: String,
    pub package_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Raw weapon XML structure built by the single-pass streaming reader.
#[derive(Debug, Default)]
pub(super) struct RawWeapon {
    pub(super) key: Option<String>,
    pub(super) template_file: Option<String>,
    pub(super) tags: Vec<RawTag>,
    pub(super) specification: RawSpecification,
    pub(super) hud_icon: Option<RawHudIcon>,
    pub(super) inventory: Option<RawInventory>,
    pub(super) projectile: Option<RawProjectile>,
    pub(super) commonness: Option<RawCommonness>,
    pub(super) modifiers: Vec<RawModifier>,
    pub(super) next_in_chain: Vec<String>,
    pub(super) stances: Vec<RawStance>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct RawCommonness {
    pub(super) value: Option<f64>,
    pub(super) in_stock: Option<String>,
    pub(super) can_respawn_with: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct RawTag {
    pub(super) name: Option<String>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct RawHudIcon {
    pub(super) filename: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct RawSpecification {
    pub(super) retrigger_time: Option<f64>,
    pub(super) accuracy_factor: Option<f64>,
    pub(super) sustained_fire_grow_step: Option<f64>,
    pub(super) sustained_fire_diminish_rate: Option<f64>,
    pub(super) magazine_size: Option<f64>,
    pub(super) can_shoot_standing: Option<String>,
    pub(super) can_shoot_crouching: Option<String>,
    pub(super) suppressed: Option<String>,
    pub(super) name: Option<String>,
    pub(super) class: Option<String>,
    pub(super) projectile_speed: Option<f64>,
    pub(super) burst_shots: Option<f64>,
    pub(super) spread_range: Option<f64>,
    pub(super) sight_range_modifier: Option<f64>,
    pub(super) barrel_offset: Option<f64>,
    pub(super) projectiles_per_shot: Option<f64>,
    pub(super) reload_time: Option<f64>,
}

#[derive(Debug, Default)]
pub(super) struct RawInventory {
    pub(super) encumbrance: Option<f64>,
    pub(super) price: Option<f64>,
}

#[derive(Debug, Default)]
pub(super) struct RawProjectile {
    pub(super) file: Option<String>,
    pub(super) result: Option<RawProjectileResult>,
}

#[derive(Debug, Default)]
pub(super) struct RawProjectileResult {
    pub(super) class: Option<String>,
    pub(super) kill_probability: Option<f64>,
    pub(super) damage: Option<f64>,
    pub(super) radius: Option<f64>,
    pub(super) push: Option<f64>,
    pub(super) kill_decay_start_time: Option<f64>,
    pub(super) kill_decay_end_time: Option<f64>,
}

#[derive(Debug, Default, Clone)]
pub(super) struct RawModifier {
    pub(super) class: Option<String>,
    pub(super) value: Option<f64>,
}

/// Individual stance element with state_key and accuracy attributes
/// Format: <stance state_key="running" accuracy="0.3" />
#[derive(Debug, Clone)]
pub(super) struct RawStance {
    pub(super) state_key: String,
    pub(super) accuracy: f64,
}
