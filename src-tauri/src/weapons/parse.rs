//! Weapon XML parsing and template inheritance resolution.

use super::models::{RawSpecification, RawStance, RawWeapon, StanceAccuracy, Weapon};
use quick_xml::de::from_str;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

const MAX_TEMPLATE_DEPTH: usize = 10;

/// Discover all .weapon files in packages directory
pub(super) fn discover_weapons(input_path: &Path) -> Vec<PathBuf> {
    WalkDir::new(input_path)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().is_some_and(|ext| ext == "weapon"))
        .map(|e| e.path().to_path_buf())
        .collect()
}

/// Parse a single weapon XML file with template resolution
pub(super) fn parse_weapon_file(
    weapon_path: &Path,
    input_path: &Path,
    id: String,
    source_directory: &str,
) -> Result<Weapon, anyhow::Error> {
    let content = std::fs::read_to_string(weapon_path)?;

    // Get package name from path
    let package_name = weapon_path
        .components()
        .rev()
        .nth(2) // Skip filename and "weapons" directory
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("unknown");

    // Parse raw weapon
    let mut raw_weapon: RawWeapon = from_str(&content)?;

    // Resolve template inheritance if needed
    // If template resolution fails, continue with partial data and set template_error
    let mut template_error: Option<String> = None;
    if let Some(template_file) = &raw_weapon.template_file {
        let weapon_parent = weapon_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Cannot get parent directory of weapon file"))?;
        match resolve_template(weapon_parent, template_file, &mut HashSet::new()) {
            Ok(resolved) => {
                raw_weapon = merge_attributes(resolved, raw_weapon);
            }
            Err(e) => {
                // Template resolution failed - continue with partial data
                template_error = Some(format!("Template resolution failed: {}", e));
            }
        }
    }

    // T007, T008, T009: Extract tag and class as separate fields
    // tag: From <tag name="..."/> element (e.g., "assault", "smg")
    let tag = raw_weapon
        .tags
        .iter()
        .find_map(|t| t.name.as_ref().map(|s| s.to_string()))
        .unwrap_or_default();

    // class: From <specification class="..."/> attribute as i32 (e.g., 0, 1, 2)
    let class = raw_weapon
        .specification
        .class
        .as_ref()
        .and_then(|s| s.parse::<i32>().ok())
        .unwrap_or(0);

    // hud_icon: From <hud_icon filename="..."/> element
    let hud_icon = raw_weapon
        .hud_icon
        .and_then(|hi| hi.filename)
        .filter(|s| !s.is_empty());

    // T011: Fix name derivation priority
    // Priority: specification.@name → root fallback (empty string is valid)
    let name = raw_weapon.specification.name.clone().unwrap_or_default();

    // Extract numeric values from specification
    let retrigger_time = raw_weapon.specification.retrigger_time.unwrap_or(0.0);
    let magazine_size = raw_weapon.specification.magazine_size.unwrap_or(0.0);
    let projectile_speed = raw_weapon.specification.projectile_speed;

    // Extract from inventory
    let encumbrance = raw_weapon.inventory.as_ref().and_then(|i| i.encumbrance);
    let price = raw_weapon.inventory.as_ref().and_then(|i| i.price);

    // T012: Extract kill_probability from projectile/result.@kill_probability
    let kill_probability = raw_weapon
        .projectile
        .as_ref()
        .and_then(|p| p.result.as_ref())
        .and_then(|r| r.kill_probability)
        .unwrap_or(0.0);

    // Determine suppressed status (from specification.@suppressed as "0"/"1")
    let suppressed = raw_weapon
        .specification
        .suppressed
        .as_ref()
        .and_then(|s| s.parse::<i32>().ok())
        .map(|v| v == 1)
        .unwrap_or(false);

    // Convert stances from Vec<RawStance> to Vec<StanceAccuracy>
    let stance_accuracies: Vec<StanceAccuracy> = raw_weapon
        .stances
        .into_iter()
        .map(|s| StanceAccuracy {
            stance: s.state_key,
            accuracy: s.accuracy,
        })
        .collect();

    // Calculate relative file path from packages directory
    // e.g., "vanilla/weapons/ak47.weapon"
    let file_path = weapon_path
        .strip_prefix(input_path)
        .unwrap_or(weapon_path)
        .to_string_lossy()
        .trim_start_matches('/')
        .to_string();

    // Convert to final Weapon structure
    let weapon = Weapon {
        id,
        key: raw_weapon.key.filter(|k| !k.is_empty()).or_else(|| {
            weapon_path
                .file_stem()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        }),
        name,
        tag,
        class,
        hud_icon,
        magazine_size,
        kill_probability,
        retrigger_time,
        burst_shots: None,          // Not in current XML structure
        spread_range: None,         // Not in current XML structure
        sight_range_modifier: None, // Not in current XML structure
        projectile_speed,
        barrel_offset: None, // Not in current XML structure
        encumbrance,
        price,
        suppressed,
        can_respawn_with: true, // Default true
        in_stock: true,         // Default true
        chain_variants: raw_weapon.chain_variants,
        stance_accuracies,
        file_path,
        source_file: weapon_path.to_string_lossy().to_string(),
        source_directory: source_directory.to_string(),
        package_name: package_name.to_string(),
        template_error, // Set to Some(message) if template resolution failed, None otherwise
    };

    Ok(weapon)
}

/// Recursively resolve template inheritance with cycle detection
/// base_dir: Parent directory of the file being parsed (for resolving relative template paths)
/// Supports fallback to vanilla package for cross-package template references
fn resolve_template(
    base_dir: &Path,
    template_file: &str,
    visited: &mut HashSet<PathBuf>,
) -> Result<RawWeapon, anyhow::Error> {
    // Try to resolve template relative to the base directory first
    let template_path = base_dir.join(template_file);

    // If template doesn't exist in the same directory, try vanilla package as fallback
    let template_path = if !template_path.exists() {
        // Extract the packages root from base_dir
        // e.g., /path/to/packages/man_vs_zombies/weapons -> /path/to/packages
        if let Some(packages_dir) = base_dir.ancestors().nth(2) {
            let vanilla_template = packages_dir.join("vanilla/weapons").join(template_file);
            if vanilla_template.exists() {
                vanilla_template
            } else {
                template_path // Return original path for better error message
            }
        } else {
            template_path
        }
    } else {
        template_path
    };

    // Cycle detection
    if !visited.insert(template_path.clone()) {
        return Err(anyhow::anyhow!(
            "Circular reference detected: {}",
            template_file
        ));
    }

    if visited.len() > MAX_TEMPLATE_DEPTH {
        return Err(anyhow::anyhow!(
            "Template depth exceeded limit (>{})",
            MAX_TEMPLATE_DEPTH
        ));
    }

    let content = std::fs::read_to_string(&template_path)?;
    let mut raw_weapon: RawWeapon = from_str(&content)?;

    // Resolve parent template if exists
    if let Some(parent_file) = &raw_weapon.template_file {
        let template_parent = template_path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Cannot get parent directory of template"))?;
        let parent = resolve_template(template_parent, parent_file, visited)?;
        raw_weapon = merge_attributes(parent, raw_weapon);
    }

    visited.remove(&template_path);
    Ok(raw_weapon)
}

/// Merge parent template attributes into child (child overrides parent)
/// T009: Adjust template merge logic to merge stances by state_key
fn merge_attributes(parent: RawWeapon, mut child: RawWeapon) -> RawWeapon {
    // Merge specification fields (parent values used if child's are None)
    merge_specification(&parent.specification, &mut child.specification);

    // Merge inventory if child doesn't have one
    if child.inventory.is_none() && parent.inventory.is_some() {
        child.inventory = parent.inventory;
    }

    // Merge projectile if child doesn't have one
    if child.projectile.is_none() && parent.projectile.is_some() {
        child.projectile = parent.projectile;
    }

    // Merge hud_icon if child doesn't have one
    if child.hud_icon.is_none() && parent.hud_icon.is_some() {
        child.hud_icon = parent.hud_icon;
    }

    // Merge tags (child inherits parent's tags that don't conflict)
    let parent_tags: Vec<_> = parent
        .tags
        .into_iter()
        .filter(|pt| !child.tags.iter().any(|ct| ct.name == pt.name))
        .collect();
    child.tags.extend(parent_tags);

    // T009: Merge stances by state_key (child overrides parent for same state)
    use std::collections::HashMap;
    let mut stance_map: HashMap<String, RawStance> = HashMap::new();

    // Add parent stances first
    for stance in parent.stances {
        stance_map.insert(stance.state_key.clone(), stance);
    }

    // Override with child stances
    for stance in child.stances {
        stance_map.insert(stance.state_key.clone(), stance);
    }

    // Convert back to Vec, sorted by state_key for consistency
    child.stances = {
        let mut entries: Vec<_> = stance_map.into_iter().collect();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        entries.into_iter().map(|(_, v)| v).collect()
    };

    // Merge chain_variants (extend, not replace)
    child.chain_variants.extend(parent.chain_variants);

    child
}

/// Helper to merge specification fields
fn merge_specification(parent: &RawSpecification, child: &mut RawSpecification) {
    if child.retrigger_time.is_none() && parent.retrigger_time.is_some() {
        child.retrigger_time = parent.retrigger_time;
    }
    if child.accuracy_factor.is_none() && parent.accuracy_factor.is_some() {
        child.accuracy_factor = parent.accuracy_factor;
    }
    if child.sustained_fire_grow_step.is_none() && parent.sustained_fire_grow_step.is_some() {
        child.sustained_fire_grow_step = parent.sustained_fire_grow_step;
    }
    if child.sustained_fire_diminish_rate.is_none() && parent.sustained_fire_diminish_rate.is_some()
    {
        child.sustained_fire_diminish_rate = parent.sustained_fire_diminish_rate;
    }
    if child.magazine_size.is_none() && parent.magazine_size.is_some() {
        child.magazine_size = parent.magazine_size;
    }
    if child.can_shoot_standing.is_none() && parent.can_shoot_standing.is_some() {
        child.can_shoot_standing = parent.can_shoot_standing.clone();
    }
    if child.suppressed.is_none() && parent.suppressed.is_some() {
        child.suppressed = parent.suppressed.clone();
    }
    if child.name.is_none() && parent.name.is_some() {
        child.name = parent.name.clone();
    }
    if child.class.is_none() && parent.class.is_some() {
        child.class = parent.class.clone();
    }
    if child.projectile_speed.is_none() && parent.projectile_speed.is_some() {
        child.projectile_speed = parent.projectile_speed;
    }
}
