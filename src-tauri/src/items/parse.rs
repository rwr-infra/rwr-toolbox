//! XML parsing for carry_item and visual_item files.

use super::models::*;
use super::templates::{
    merge_carry_item_attributes, merge_visual_item_attributes, resolve_carry_item_template,
    resolve_visual_item_template, CarryTemplateSelector,
};
use quick_xml::de::from_str;
use std::collections::HashSet;
use std::path::Path;

/// Parse a carry_item XML file (may contain multiple carry_item elements)
pub(super) fn parse_carry_item(
    path: &Path,
    input_path: &Path,
    base_id: String,
    source_directory: &str,
) -> Result<Vec<Item>, String> {
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file: {}", e))?;

    // Parse as <carry_items> root with multiple <carry_item> children
    let raw_root: RawCarryItemsRoot =
        from_str(&content).map_err(|e| format!("XML parse error: {}", e))?;

    let file_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let package_name = path
        .ancestors()
        .skip_while(|p| *p != input_path)
        .nth(1)
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    // Calculate relative file path from packages directory
    // e.g., "vanilla/items/vest2.carry_item"
    let file_path = path
        .strip_prefix(input_path)
        .unwrap_or(path)
        .to_string_lossy()
        .trim_start_matches('/')
        .to_string();

    let mut items = Vec::new();
    let item_parent = path
        .parent()
        .ok_or_else(|| "Cannot get parent directory of carry_item file".to_string())?;

    for (index, raw_item) in raw_root.items.into_iter().enumerate() {
        let mut raw = raw_item;

        if let Some(template_file) = raw.template_file.clone() {
            let selector = CarryTemplateSelector {
                key: raw.key.clone(),
                index,
            };
            if let Ok(parent) = resolve_carry_item_template(
                item_parent,
                &template_file,
                &selector,
                &mut HashSet::new(),
            ) {
                raw = merge_carry_item_attributes(parent, raw);
            }
        }

        let modifiers = raw
            .modifiers
            .iter()
            .map(|m| ItemModifier {
                modifier_class: m.class.clone().unwrap_or_default(),
                value: m.value,
                input_character_state: m.input_character_state.clone(),
                output_character_state: m.output_character_state.clone(),
                consumes_item: m.consumes_item.as_ref().and_then(|s| s.parse().ok()),
            })
            .collect();

        let item_key = if raw.key.is_some() {
            raw.key.clone()
        } else {
            Some(format!("{}_{}", file_name, index))
        };

        let item = Item {
            id: format!("{}_{}", base_id, index),
            key: item_key,
            name: raw.name.clone().unwrap_or_default(),
            item_type: "carry_item".to_string(),
            encumbrance: raw.inventory.as_ref().and_then(|i| i.encumbrance),
            price: raw.inventory.as_ref().and_then(|i| i.price),
            can_respawn_with: raw.commonness.as_ref().and_then(|c| {
                c.can_respawn_with.as_ref().and_then(|s| match s.trim() {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                })
            }),
            in_stock: raw.commonness.as_ref().and_then(|c| {
                c.in_stock.as_ref().and_then(|s| match s.trim() {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                })
            }),
            file_path: file_path.clone(),
            source_file: path.display().to_string(),
            source_directory: source_directory.to_string(),
            package_name: package_name.clone(),
            slot: raw.slot.clone(),
            transform_on_consume: raw.transform_on_consume.clone(),
            time_to_live: raw.time_to_live,
            draggable: raw
                .draggable
                .as_ref()
                .and_then(|s| s.parse::<u8>().ok())
                .map(|v| v == 1),
            modifiers: Some(modifiers),
            hud_icon: raw.hud_icon.as_ref().and_then(|h| h.filename.clone()),
            model_filename: raw.model.as_ref().and_then(|m| m.mesh_filename.clone()),
            mesh_filenames: None,
            effect_ref: None,
            capacity: raw.capacities.first().map(|rc| ItemCapacity {
                value: rc.value,
                source: rc.source.clone(),
                source_value: rc.source_value,
            }),
            commonness: raw.commonness.as_ref().map(|rc| ItemCommonness {
                value: rc.value,
                in_stock: rc.in_stock.as_ref().and_then(|s| match s.trim() {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                }),
                can_respawn_with: rc.can_respawn_with.as_ref().and_then(|s| match s.trim() {
                    "1" => Some(true),
                    "0" => Some(false),
                    _ => None,
                }),
            }),
        };
        items.push(item);
    }

    Ok(items)
}

/// Parse a visual_item XML file
pub(super) fn parse_visual_item(
    path: &Path,
    input_path: &Path,
    id: String,
    source_directory: &str,
) -> Result<Item, String> {
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file: {}", e))?;

    let mut raw: RawVisualItem =
        from_str(&content).map_err(|e| format!("XML parse error: {}", e))?;

    if let Some(template_file) = raw.template_file.clone() {
        let item_parent = path
            .parent()
            .ok_or_else(|| "Cannot get parent directory of visual_item file".to_string())?;
        if let Ok(parent) =
            resolve_visual_item_template(item_parent, &template_file, &mut HashSet::new())
        {
            raw = merge_visual_item_attributes(parent, raw);
        }
    }

    let file_name = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();

    let package_name = path
        .ancestors()
        .skip_while(|p| *p != input_path)
        .nth(1)
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    let mesh_filenames: Vec<String> = raw
        .models
        .iter()
        .filter_map(|m| m.mesh_filename.clone())
        .collect();

    // Calculate relative file path from packages directory
    // e.g., "vanilla/items/mesh_name.visual_item"
    let file_path = path
        .strip_prefix(input_path)
        .unwrap_or(path)
        .to_string_lossy()
        .trim_start_matches('/')
        .to_string();

    Ok(Item {
        id,
        key: Some(file_name.clone()),
        name: file_name.clone(),
        item_type: "visual_item".to_string(),
        encumbrance: None,
        price: None,
        can_respawn_with: None,
        in_stock: None,
        file_path,
        source_file: path.display().to_string(),
        source_directory: source_directory.to_string(),
        package_name,
        slot: None,
        transform_on_consume: None,
        time_to_live: None,
        draggable: None,
        modifiers: None,
        hud_icon: None,
        model_filename: None,
        mesh_filenames: Some(mesh_filenames),
        effect_ref: raw.effect.and_then(|e| e.effect_ref),
        capacity: None,
        commonness: None,
    })
}
