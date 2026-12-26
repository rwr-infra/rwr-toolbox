//! Item scan data models and raw XML structures.

use serde::{Deserialize, Serialize};

/// Unified item structure (all item types)
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    pub name: String,
    #[serde(rename = "itemType")]
    pub item_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub encumbrance: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub can_respawn_with: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_stock: Option<bool>,
    #[serde(rename = "filePath")]
    pub file_path: String,
    #[serde(rename = "sourceFile")]
    pub source_file: String,
    #[serde(rename = "sourceDirectory")]
    pub source_directory: String,
    #[serde(rename = "packageName")]
    pub package_name: String,
    // CarryItem-specific
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slot: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transform_on_consume: Option<String>,
    #[serde(rename = "timeToLive")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_to_live: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draggable: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modifiers: Option<Vec<ItemModifier>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hud_icon: Option<String>,
    #[serde(rename = "modelFilename")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model_filename: Option<String>,
    // VisualItem-specific
    #[serde(rename = "meshFilenames")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_filenames: Option<Vec<String>>,
    #[serde(rename = "effectRef")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effect_ref: Option<String>,
    // Extended attributes (capacity, commonness)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capacity: Option<ItemCapacity>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commonness: Option<ItemCommonness>,
}

/// Item modifier
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ItemModifier {
    #[serde(rename = "class")]
    pub modifier_class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(rename = "inputCharacterState")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input_character_state: Option<String>,
    #[serde(rename = "outputCharacterState")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output_character_state: Option<String>,
    #[serde(rename = "consumesItem")]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub consumes_item: Option<bool>,
}

/// Item capacity/spawn requirements
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCapacity {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(rename = "sourceValue", skip_serializing_if = "Option::is_none")]
    pub source_value: Option<f64>,
}

/// Item spawn frequency settings
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ItemCommonness {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<f64>,
    #[serde(rename = "inStock")]
    pub in_stock: Option<bool>,
    #[serde(rename = "canRespawnWith")]
    pub can_respawn_with: Option<bool>,
}

/// Error during item scanning
#[derive(Debug, Serialize, Clone)]
pub struct ScanError {
    pub file: String,
    pub error: String,
    pub severity: String,
}

/// Item scan result
#[derive(Debug, Serialize)]
pub struct ItemScanResult {
    pub items: Vec<Item>,
    pub errors: Vec<ScanError>,
    #[serde(rename = "duplicateKeys")]
    pub duplicate_keys: Vec<String>,
    #[serde(rename = "scanTime")]
    pub scan_time: u64,
}

/// Raw carry_item XML structure (for parsing)
#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawCarryItem {
    #[serde(rename = "@key", default)]
    pub(crate) key: Option<String>,
    #[serde(rename = "@file", default)]
    pub(crate) template_file: Option<String>,
    #[serde(rename = "@name", default)]
    pub(crate) name: Option<String>,
    #[serde(rename = "@slot", default)]
    pub(crate) slot: Option<String>,
    #[serde(rename = "@transform_on_consume", default)]
    pub(crate) transform_on_consume: Option<String>,
    #[serde(rename = "@time_to_live_out_in_the_open", default)]
    pub(crate) time_to_live: Option<f64>,
    #[serde(rename = "@draggable", default)]
    pub(crate) draggable: Option<String>,
    #[serde(rename = "@player_death_drop_owner_lock_time", default)]
    #[allow(dead_code)]
    pub(crate) player_death_drop_owner_lock_time: Option<f64>,
    #[serde(rename = "hud_icon", default)]
    pub(crate) hud_icon: Option<RawHudIcon>,
    #[serde(rename = "capacity", default)]
    pub(crate) capacities: Vec<RawCapacity>,
    #[serde(rename = "inventory", default)]
    pub(crate) inventory: Option<RawInventory>,
    #[serde(rename = "commonness", default)]
    pub(crate) commonness: Option<RawCommonness>,
    #[serde(rename = "modifier", default)]
    pub(crate) modifiers: Vec<RawItemModifier>,
    #[serde(rename = "model", default)]
    pub(crate) model: Option<RawModel>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawHudIcon {
    #[serde(rename = "@filename", default)]
    pub(crate) filename: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawCapacity {
    #[serde(rename = "@value", default)]
    pub(crate) value: Option<f64>,
    #[serde(rename = "@source", default)]
    pub(crate) source: Option<String>,
    #[serde(rename = "@sourceValue", default)]
    pub(crate) source_value: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawInventory {
    #[serde(rename = "@encumbrance", default)]
    pub(crate) encumbrance: Option<f64>,
    #[serde(rename = "@price", default)]
    pub(crate) price: Option<f64>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawCommonness {
    #[serde(rename = "@value", default)]
    pub(crate) value: Option<f64>,
    #[serde(rename = "@in_stock", default)]
    pub(crate) in_stock: Option<String>,
    #[serde(rename = "@can_respawn_with", default)]
    pub(crate) can_respawn_with: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawItemModifier {
    #[serde(rename = "@class", default)]
    pub(crate) class: Option<String>,
    #[serde(rename = "@value", default)]
    pub(crate) value: Option<f64>,
    #[serde(rename = "@input_character_state", default)]
    pub(crate) input_character_state: Option<String>,
    #[serde(rename = "@output_character_state", default)]
    pub(crate) output_character_state: Option<String>,
    #[serde(rename = "@consumes_item", default)]
    pub(crate) consumes_item: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawModel {
    #[serde(rename = "@mesh_filename", default)]
    pub(crate) mesh_filename: Option<String>,
}

/// Raw visual_item XML structure (for parsing)
#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawVisualItem {
    #[serde(rename = "@key", default)]
    #[allow(dead_code)]
    pub(crate) key: Option<String>,
    #[serde(rename = "@file", default)]
    pub(crate) template_file: Option<String>,
    #[serde(rename = "model", default)]
    pub(crate) models: Vec<RawVisualModel>,
    #[serde(rename = "effect", default)]
    pub(crate) effect: Option<RawEffect>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawVisualModel {
    #[serde(rename = "@mesh_filename", default)]
    pub(crate) mesh_filename: Option<String>,
}

#[derive(Debug, Deserialize, Default)]
pub(crate) struct RawEffect {
    #[serde(rename = "@ref", default)]
    pub(crate) effect_ref: Option<String>,
}

/// Root container for carry_item XML files
#[derive(Debug, Deserialize)]
pub(crate) struct RawCarryItemsRoot {
    #[serde(rename = "carry_item")]
    pub(crate) items: Vec<RawCarryItem>,
}
