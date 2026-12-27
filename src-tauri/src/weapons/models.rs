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

/// Raw weapon XML structure (for parsing)
/// All attributes use @ prefix to map XML attributes correctly
#[derive(Debug, Deserialize, Default)]
pub(super) struct RawWeapon {
    #[serde(rename = "@key", default)]
    pub(super) key: Option<String>,
    #[serde(rename = "@file", default)]
    pub(super) template_file: Option<String>,
    #[serde(rename = "tag", default)]
    pub(super) tags: Vec<RawTag>,
    #[serde(rename = "specification", default)]
    pub(super) specification: RawSpecification,
    #[serde(rename = "hud_icon", default)]
    pub(super) hud_icon: Option<RawHudIcon>,
    #[serde(rename = "inventory", default)]
    pub(super) inventory: Option<RawInventory>,
    #[serde(rename = "projectile", default)]
    pub(super) projectile: Option<RawProjectile>,
    #[serde(rename = "commonness", default)]
    pub(super) commonness: Option<RawCommonness>,
    #[serde(rename = "modifier", default)]
    #[allow(dead_code)]
    pub(super) modifiers: Vec<RawModifier>,
    #[serde(skip)]
    pub(super) next_in_chain: Vec<String>,
    #[serde(rename = "stance", default)]
    pub(super) stances: Vec<RawStance>,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(super) struct RawCommonness {
    #[serde(rename = "@value", default)]
    #[allow(dead_code)]
    pub(super) value: Option<f64>,
    #[serde(rename = "@in_stock", default)]
    pub(super) in_stock: Option<String>,
    #[serde(rename = "@can_respawn_with", default)]
    pub(super) can_respawn_with: Option<String>,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(super) struct RawTag {
    #[serde(rename = "@name", default)]
    pub(super) name: Option<String>,
}

#[derive(Debug, Deserialize, Default, Clone)]
pub(super) struct RawHudIcon {
    #[serde(rename = "@filename", default)]
    pub(super) filename: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RawSpecification {
    #[serde(rename = "@retrigger_time", default)]
    pub(super) retrigger_time: Option<f64>,
    #[serde(rename = "@accuracy_factor", default)]
    pub(super) accuracy_factor: Option<f64>,
    #[serde(rename = "@sustained_fire_grow_step", default)]
    pub(super) sustained_fire_grow_step: Option<f64>,
    #[serde(rename = "@sustained_fire_diminish_rate", default)]
    pub(super) sustained_fire_diminish_rate: Option<f64>,
    #[serde(rename = "@magazine_size", default)]
    pub(super) magazine_size: Option<f64>,
    #[serde(rename = "@can_shoot_standing", default)]
    pub(super) can_shoot_standing: Option<String>,
    #[serde(rename = "@suppressed", default)]
    pub(super) suppressed: Option<String>,
    #[serde(rename = "@name", default)]
    pub(super) name: Option<String>,
    #[serde(rename = "@class", default)]
    pub(super) class: Option<String>,
    #[serde(rename = "@projectile_speed", default)]
    pub(super) projectile_speed: Option<f64>,
    #[serde(rename = "@burst_shots", default)]
    pub(super) burst_shots: Option<f64>,
    #[serde(rename = "@spread_range", default)]
    pub(super) spread_range: Option<f64>,
    #[serde(rename = "@sight_range_modifier", default)]
    pub(super) sight_range_modifier: Option<f64>,
    #[serde(rename = "@barrel_offset", default)]
    pub(super) barrel_offset: Option<f64>,
    #[serde(rename = "@projectiles_per_shot", default)]
    pub(super) projectiles_per_shot: Option<f64>,
    #[serde(rename = "@reload_time", default)]
    pub(super) reload_time: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RawInventory {
    #[serde(rename = "@encumbrance", default)]
    pub(super) encumbrance: Option<f64>,
    #[serde(rename = "@price", default)]
    pub(super) price: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RawProjectile {
    #[serde(rename = "@file", default)]
    #[allow(dead_code)]
    pub(super) file: Option<String>,
    #[serde(rename = "result", default)]
    pub(super) result: Option<RawProjectileResult>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RawProjectileResult {
    #[serde(rename = "@class", default)]
    #[allow(dead_code)]
    pub(super) class: Option<String>,
    #[serde(rename = "@kill_probability", default)]
    pub(super) kill_probability: Option<f64>,
    #[serde(rename = "@kill_decay_start_time", default)]
    #[allow(dead_code)]
    pub(super) kill_decay_start_time: Option<f64>,
    #[serde(rename = "@kill_decay_end_time", default)]
    #[allow(dead_code)]
    pub(super) kill_decay_end_time: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
pub(super) struct RawModifier {
    #[serde(rename = "@class", default)]
    #[allow(dead_code)]
    pub(super) class: Option<String>,
    #[serde(rename = "@value", default)]
    #[allow(dead_code)]
    pub(super) value: Option<f64>,
}

/// Individual stance element with state_key and accuracy attributes
/// Format: <stance state_key="running" accuracy="0.3" />
#[derive(Debug, Deserialize, Clone)]
pub(super) struct RawStance {
    #[serde(rename = "@state_key")]
    pub(super) state_key: String,
    #[serde(rename = "@accuracy")]
    pub(super) accuracy: f64,
}
