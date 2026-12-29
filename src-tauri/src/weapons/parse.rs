//! Weapon XML parsing and template inheritance resolution.

use super::models::{
    RawProjectile, RawProjectileResult, RawSpecification, RawStance, RawWeapon, StanceAccuracy,
    Weapon,
};
use crate::utils::{
    is_weapon_path, package_name_from_root, read_file_bounded_utf8, MAX_XML_SCAN_BYTES,
};
use quick_xml::de::from_str;
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use walkdir::WalkDir;

const MAX_TEMPLATE_DEPTH: usize = 10;
/// Maximum bytes read from a referenced external `.projectile` file (1 MiB).
const MAX_PROJECTILE_BYTES: u64 = 1024 * 1024;

/// Discover all .weapon files in packages directory
pub(super) fn discover_weapons(input_path: &Path) -> Vec<PathBuf> {
    WalkDir::new(input_path)
        .follow_links(false)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| {
            e.file_type().is_file() && !e.file_type().is_symlink() && is_weapon_path(e.path())
        })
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
    let content = read_file_bounded_utf8(weapon_path, input_path, MAX_XML_SCAN_BYTES)
        .map_err(anyhow::Error::msg)?;

    // Get package name from the first segment relative to `packages_root`
    let package_name = package_name_from_root(weapon_path, input_path);

    // Parse raw weapon and extract non-contiguous <next_in_chain key="..."/> entries
    let mut raw_weapon: RawWeapon = from_str(&content)?;
    raw_weapon.next_in_chain = parse_next_in_chain_keys(&content);

    // Resolve this weapon's own external <projectile file="..."/> BEFORE merging parent
    // templates so a child's external projectile beats a parent's inline kill_probability.
    let weapon_parent = weapon_path.parent();
    if let Some(parent_dir) = weapon_parent {
        resolve_weapon_projectile(&mut raw_weapon, parent_dir, input_path);
    }

    // Resolve template inheritance if needed
    // If template resolution fails, continue with partial data and set template_error
    let mut template_error: Option<String> = None;
    if let Some(template_file) = &raw_weapon.template_file {
        let weapon_parent = weapon_parent
            .ok_or_else(|| anyhow::anyhow!("Cannot get parent directory of weapon file"))?;
        match resolve_template(
            weapon_parent,
            input_path,
            template_file,
            &mut HashSet::new(),
        ) {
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

    // Determine suppressed status and commonness flags (accepting numeric and textual booleans)
    let suppressed = parse_bool_flag(raw_weapon.specification.suppressed.as_deref(), false);
    let can_respawn_with = parse_bool_flag(
        raw_weapon
            .commonness
            .as_ref()
            .and_then(|c| c.can_respawn_with.as_deref()),
        true,
    );
    let in_stock = parse_bool_flag(
        raw_weapon
            .commonness
            .as_ref()
            .and_then(|c| c.in_stock.as_deref()),
        true,
    );

    let mut seen_chains = HashSet::new();
    let chain_variants: Vec<String> = raw_weapon
        .next_in_chain
        .into_iter()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty() && seen_chains.insert(k.clone()))
        .collect();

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
        burst_shots: raw_weapon.specification.burst_shots,
        spread_range: raw_weapon.specification.spread_range,
        sight_range_modifier: raw_weapon.specification.sight_range_modifier,
        projectile_speed,
        barrel_offset: raw_weapon.specification.barrel_offset,
        projectiles_per_shot: raw_weapon.specification.projectiles_per_shot,
        reload_time: raw_weapon.specification.reload_time,
        encumbrance,
        price,
        suppressed,
        can_respawn_with,
        in_stock,
        chain_variants,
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
    packages_root: &Path,
    template_file: &str,
    visited: &mut HashSet<PathBuf>,
) -> Result<RawWeapon, anyhow::Error> {
    let template_path =
        resolve_contained_file(base_dir, packages_root, template_file).ok_or_else(|| {
            anyhow::anyhow!(
                "Template file not found or escapes packages root: {}",
                template_file
            )
        })?;

    // Cycle detection on canonical path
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

    let content = read_file_bounded_utf8(&template_path, packages_root, MAX_XML_SCAN_BYTES)
        .map_err(anyhow::Error::msg)?;
    let mut raw_weapon: RawWeapon = from_str(&content)?;
    raw_weapon.next_in_chain = parse_next_in_chain_keys(&content);

    // Resolve this template's own external projectile against its declaring directory
    // before merging any ancestor template.
    let template_parent = template_path
        .parent()
        .ok_or_else(|| anyhow::anyhow!("Cannot get parent directory of template"))?;
    resolve_weapon_projectile(&mut raw_weapon, template_parent, packages_root);

    // Resolve parent template if exists
    if let Some(parent_file) = &raw_weapon.template_file {
        let parent = resolve_template(template_parent, packages_root, parent_file, visited)?;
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

    // Merge projectile field-by-field so partial overrides inherit kill_probability etc.
    match (parent.projectile, child.projectile.as_mut()) {
        (Some(parent_proj), Some(child_proj)) => merge_projectile(parent_proj, child_proj),
        (Some(parent_proj), None) => child.projectile = Some(parent_proj),
        (None, _) => {}
    }

    // Merge commonness field-by-field
    match (parent.commonness, child.commonness.as_mut()) {
        (Some(parent_c), Some(child_c)) => {
            if child_c.value.is_none() {
                child_c.value = parent_c.value;
            }
            if child_c.in_stock.is_none() {
                child_c.in_stock = parent_c.in_stock;
            }
            if child_c.can_respawn_with.is_none() {
                child_c.can_respawn_with = parent_c.can_respawn_with;
            }
        }
        (Some(parent_c), None) => child.commonness = Some(parent_c),
        (None, _) => {}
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

    // Merge next_in_chain entries (child entries take precedence, inherit parent's)
    child.next_in_chain.extend(parent.next_in_chain);

    child
}

fn merge_projectile(parent: RawProjectile, child: &mut RawProjectile) {
    if child.file.is_none() {
        child.file = parent.file;
    }
    match (parent.result, child.result.as_mut()) {
        (Some(parent_r), Some(child_r)) => merge_projectile_result(parent_r, child_r),
        (Some(parent_r), None) => child.result = Some(parent_r),
        (None, _) => {}
    }
}

fn merge_projectile_result(parent: RawProjectileResult, child: &mut RawProjectileResult) {
    if child.class.is_none() {
        child.class = parent.class;
    }
    if child.kill_probability.is_none() {
        child.kill_probability = parent.kill_probability;
    }
    if child.kill_decay_start_time.is_none() {
        child.kill_decay_start_time = parent.kill_decay_start_time;
    }
    if child.kill_decay_end_time.is_none() {
        child.kill_decay_end_time = parent.kill_decay_end_time;
    }
}

fn parse_bool_flag(opt: Option<&str>, default: bool) -> bool {
    let Some(raw) = opt else {
        return default;
    };
    let trimmed = raw.trim();
    if let Ok(num) = trimmed.parse::<i32>() {
        return num != 0;
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "true" | "yes" => true,
        "false" | "no" => false,
        _ => default,
    }
}

/// Extract `<next_in_chain key="..."/>` keys regardless of sibling element ordering.
fn parse_next_in_chain_keys(xml: &str) -> Vec<String> {
    let mut reader = Reader::from_str(xml);
    let mut buf = Vec::new();
    let mut keys = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) if e.name().as_ref() == "next_in_chain" => {
                for attr in e.attributes().flatten() {
                    if attr.key.as_ref() == "key" {
                        if let Ok(val) = attr.normalized_value(quick_xml::XmlVersion::Implicit1_0) {
                            let trimmed = val.trim();
                            if !trimmed.is_empty() {
                                keys.push(trimmed.to_string());
                            }
                        }
                    }
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }
    keys
}

/// Validate that a referenced relative file stays cleanly under the authorized root.
fn resolve_contained_file(
    base_dir: &Path,
    packages_root: &Path,
    rel_file: &str,
) -> Option<PathBuf> {
    let rel = Path::new(rel_file.trim());
    if rel_file.trim().is_empty() || rel.is_absolute() {
        return None;
    }
    // Reject drive/UNC prefixes and absolute components before any FS access.
    // Relative `..` components are permitted only when the canonicalized target
    // remains strictly inside `packages_root` (e.g. `../base.weapon`).
    for component in rel.components() {
        match component {
            Component::Normal(_) | Component::CurDir | Component::ParentDir => {}
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }

    let canonical_root = fs::canonicalize(packages_root).ok()?;
    let candidates = [
        base_dir.join(rel),
        packages_root.join(rel),
        packages_root.join("vanilla/weapons").join(rel),
    ];
    for candidate in candidates {
        if let Ok(canonical) = fs::canonicalize(&candidate) {
            if canonical.starts_with(&canonical_root) && canonical.is_file() {
                return Some(canonical);
            }
        }
    }
    None
}

fn read_bounded_xml(path: &Path, max_bytes: u64) -> Option<String> {
    let file = File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > max_bytes {
        return None;
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(max_bytes + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > max_bytes {
        return None;
    }
    String::from_utf8(bytes).ok()
}

fn sanitize_projectile_numbers(proj: &mut RawProjectile) {
    if let Some(result) = proj.result.as_mut() {
        if result.kill_probability.is_some_and(|v| !v.is_finite()) {
            result.kill_probability = None;
        }
    }
}

fn resolve_weapon_projectile(raw_weapon: &mut RawWeapon, base_dir: &Path, packages_root: &Path) {
    let Some(proj) = raw_weapon.projectile.as_mut() else {
        return;
    };
    sanitize_projectile_numbers(proj);
    let needs_external = proj
        .result
        .as_ref()
        .and_then(|r| r.kill_probability)
        .is_none();
    if !needs_external {
        return;
    }
    let Some(proj_file) = proj.file.clone() else {
        return;
    };
    let mut visited = HashSet::new();
    if let Some(external) =
        load_external_projectile(base_dir, packages_root, &proj_file, &mut visited)
    {
        merge_projectile(external, proj);
    }
}

fn load_external_projectile(
    base_dir: &Path,
    packages_root: &Path,
    proj_file: &str,
    visited: &mut HashSet<PathBuf>,
) -> Option<RawProjectile> {
    if visited.len() >= MAX_TEMPLATE_DEPTH {
        return None;
    }
    let canonical_path = resolve_contained_file(base_dir, packages_root, proj_file)?;
    if !visited.insert(canonical_path.clone()) {
        return None;
    }

    let result = (|| {
        let content = read_bounded_xml(&canonical_path, MAX_PROJECTILE_BYTES)?;
        let mut proj = from_str::<RawProjectile>(&content).ok()?;
        sanitize_projectile_numbers(&mut proj);
        let needs_parent = proj
            .result
            .as_ref()
            .and_then(|r| r.kill_probability)
            .is_none();
        if needs_parent {
            if let (Some(parent_dir), Some(parent_file)) =
                (canonical_path.parent(), proj.file.clone())
            {
                if let Some(parent) =
                    load_external_projectile(parent_dir, packages_root, &parent_file, visited)
                {
                    merge_projectile(parent, &mut proj);
                }
            }
        }
        Some(proj)
    })();

    visited.remove(&canonical_path);
    result
}

fn sanitize_finite(value: &mut Option<f64>) {
    if value.is_some_and(|v| !v.is_finite()) {
        *value = None;
    }
}

/// Filter non-finite values on specification overrides before merging with a parent template.
fn sanitize_specification_numbers(spec: &mut RawSpecification) {
    sanitize_finite(&mut spec.retrigger_time);
    sanitize_finite(&mut spec.accuracy_factor);
    sanitize_finite(&mut spec.sustained_fire_grow_step);
    sanitize_finite(&mut spec.sustained_fire_diminish_rate);
    sanitize_finite(&mut spec.projectile_speed);
    sanitize_finite(&mut spec.burst_shots);
    sanitize_finite(&mut spec.spread_range);
    sanitize_finite(&mut spec.sight_range_modifier);
    sanitize_finite(&mut spec.barrel_offset);
    sanitize_finite(&mut spec.projectiles_per_shot);
    sanitize_finite(&mut spec.reload_time);
}

/// Helper to merge specification fields
fn merge_specification(parent: &RawSpecification, child: &mut RawSpecification) {
    sanitize_specification_numbers(child);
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
    if child.burst_shots.is_none() && parent.burst_shots.is_some() {
        child.burst_shots = parent.burst_shots;
    }
    if child.spread_range.is_none() && parent.spread_range.is_some() {
        child.spread_range = parent.spread_range;
    }
    if child.sight_range_modifier.is_none() && parent.sight_range_modifier.is_some() {
        child.sight_range_modifier = parent.sight_range_modifier;
    }
    if child.barrel_offset.is_none() && parent.barrel_offset.is_some() {
        child.barrel_offset = parent.barrel_offset;
    }
    if child.projectiles_per_shot.is_none() && parent.projectiles_per_shot.is_some() {
        child.projectiles_per_shot = parent.projectiles_per_shot;
    }
    if child.reload_time.is_none() && parent.reload_time.is_some() {
        child.reload_time = parent.reload_time;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_next_in_chain_commonness_external_projectile_and_spec_fields() {
        let tmp = TempDir::new().unwrap();
        let pkg_dir = tmp.path().join("vanilla/weapons");
        std::fs::create_dir_all(&pkg_dir).unwrap();

        std::fs::write(
            pkg_dir.join("base.weapon"),
            r#"<weapon key="base.weapon">
                <specification retrigger_time="0.12" magazine_size="-1" burst_shots="3" spread_range="0.08" sight_range_modifier="1.2" barrel_offset="0.4" projectiles_per_shot="2" reload_time="1.8" />
                <projectile>
                    <result class="hit" kill_probability="0.65" />
                </projectile>
                <commonness value="1.0" in_stock="0" can_respawn_with="1" />
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            pkg_dir.join("child.weapon"),
            r#"<weapon key="child.weapon" file="base.weapon">
                <specification name="AK47 w/ GP25" />
                <next_in_chain key="child_gl.weapon" share_ammo="0" />
                <projectile>
                    <result class="hit" />
                </projectile>
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            pkg_dir.join("ext.projectile"),
            r#"<projectile><result class="hit" kill_probability="1.2" /></projectile>"#,
        )
        .unwrap();

        std::fs::write(
            pkg_dir.join("ext_ref.weapon"),
            r#"<weapon key="ext_ref.weapon">
                <specification name="Magnum" magazine_size="6" />
                <projectile file="ext.projectile" />
            </weapon>"#,
        )
        .unwrap();

        let child = parse_weapon_file(&pkg_dir.join("child.weapon"), tmp.path(), "1".into(), "src")
            .unwrap();
        assert_eq!(child.magazine_size, -1.0);
        assert_eq!(child.kill_probability, 0.65);
        assert_eq!(child.chain_variants, vec!["child_gl.weapon"]);
        assert!(!child.in_stock);
        assert!(child.can_respawn_with);
        assert_eq!(child.burst_shots, Some(3.0));
        assert_eq!(child.projectiles_per_shot, Some(2.0));
        assert_eq!(child.reload_time, Some(1.8));
        assert_eq!(child.spread_range, Some(0.08));
        assert_eq!(child.sight_range_modifier, Some(1.2));
        assert_eq!(child.barrel_offset, Some(0.4));

        let ext = parse_weapon_file(
            &pkg_dir.join("ext_ref.weapon"),
            tmp.path(),
            "2".into(),
            "src",
        )
        .unwrap();
        assert_eq!(ext.kill_probability, 1.2);
    }

    #[test]
    fn handles_non_contiguous_chains_text_bools_recursive_projectiles_and_containment() {
        let tmp = TempDir::new().unwrap();

        let outside = tmp.path().join("outside.projectile");
        std::fs::write(
            &outside,
            r#"<projectile><result class="hit" kill_probability="9.9" /></projectile>"#,
        )
        .unwrap();

        let root_dir = tmp.path().join("packages");
        let weapons_dir = root_dir.join("vanilla/weapons");
        std::fs::create_dir_all(&weapons_dir).unwrap();

        std::fs::write(
            weapons_dir.join("parent.weapon"),
            r#"<weapon key="parent.weapon">
                <projectile><result class="hit" kill_probability="0.4" /></projectile>
                <commonness in_stock="false" can_respawn_with=" false " />
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            weapons_dir.join("grenade_base.projectile"),
            r#"<projectile><result class="blast" kill_probability="1.5" /></projectile>"#,
        )
        .unwrap();
        std::fs::write(
            weapons_dir.join("c4.projectile"),
            r#"<projectile file="grenade_base.projectile" />"#,
        )
        .unwrap();

        std::fs::write(
            weapons_dir.join("child_override.weapon"),
            r#"<weapon key="child_override.weapon" file="parent.weapon">
                <next_in_chain key="state_a.weapon" />
                <specification name="Override" />
                <next_in_chain key="state_b.weapon" />
                <next_in_chain key="state_a.weapon" />
                <projectile file="c4.projectile" />
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            weapons_dir.join("evil.weapon"),
            r#"<weapon key="evil.weapon">
                <specification name="Evil" />
                <projectile file="../../../outside.projectile" />
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            weapons_dir.join("pkg_rel.weapon"),
            r#"<weapon key="pkg_rel.weapon">
                <specification name="PkgRel" />
                <projectile file="vanilla/weapons/grenade_base.projectile" />
            </weapon>"#,
        )
        .unwrap();

        let outside_tpl = tmp.path().join("outside.weapon");
        std::fs::write(
            &outside_tpl,
            r#"<weapon key="outside.weapon">
                <specification burst_shots="9" />
                <projectile><result class="hit" kill_probability="8.8" /></projectile>
            </weapon>"#,
        )
        .unwrap();
        std::fs::write(
            weapons_dir.join("evil_tpl.weapon"),
            r#"<weapon key="evil_tpl.weapon" file="../../../outside.weapon">
                <specification name="EvilTpl" />
            </weapon>"#,
        )
        .unwrap();

        std::fs::write(
            weapons_dir.join("cyc_a.projectile"),
            r#"<projectile file="cyc_b.projectile" />"#,
        )
        .unwrap();
        std::fs::write(
            weapons_dir.join("cyc_b.projectile"),
            r#"<projectile file="cyc_a.projectile" />"#,
        )
        .unwrap();
        std::fs::write(
            weapons_dir.join("cyclic.weapon"),
            r#"<weapon key="cyclic.weapon"><projectile file="cyc_a.projectile" /></weapon>"#,
        )
        .unwrap();

        let child = parse_weapon_file(
            &weapons_dir.join("child_override.weapon"),
            &root_dir,
            "1".into(),
            "src",
        )
        .unwrap();
        assert_eq!(child.kill_probability, 1.5);
        assert_eq!(
            child.chain_variants,
            vec!["state_a.weapon", "state_b.weapon"]
        );
        assert!(!child.in_stock);
        assert!(!child.can_respawn_with);

        let evil = parse_weapon_file(
            &weapons_dir.join("evil.weapon"),
            &root_dir,
            "2".into(),
            "src",
        )
        .unwrap();
        assert_eq!(evil.kill_probability, 0.0);

        let cyclic = parse_weapon_file(
            &weapons_dir.join("cyclic.weapon"),
            &root_dir,
            "3".into(),
            "src",
        )
        .unwrap();
        assert_eq!(cyclic.kill_probability, 0.0);

        let pkg_rel = parse_weapon_file(
            &weapons_dir.join("pkg_rel.weapon"),
            &root_dir,
            "4".into(),
            "src",
        )
        .unwrap();
        assert_eq!(pkg_rel.kill_probability, 1.5);

        // Valid sibling parent reference inside packages root must still resolve.
        let variants_dir = weapons_dir.join("variants");
        std::fs::create_dir_all(&variants_dir).unwrap();
        std::fs::write(
            variants_dir.join("sibling.weapon"),
            r#"<weapon key="sibling.weapon" file="../parent.weapon" />"#,
        )
        .unwrap();
        let sibling = parse_weapon_file(
            &variants_dir.join("sibling.weapon"),
            &root_dir,
            "5".into(),
            "src",
        )
        .unwrap();
        assert_eq!(sibling.kill_probability, 0.4);

        // Non-finite projectile override must fall back to finite parent value.
        std::fs::write(
            weapons_dir.join("nan_child.projectile"),
            r#"<projectile file="grenade_base.projectile"><result class="blast" kill_probability="NaN" /></projectile>"#,
        )
        .unwrap();
        std::fs::write(
            weapons_dir.join("nan_override.weapon"),
            r#"<weapon key="nan_override.weapon"><projectile file="nan_child.projectile" /></weapon>"#,
        )
        .unwrap();
        let nan_weapon = parse_weapon_file(
            &weapons_dir.join("nan_override.weapon"),
            &root_dir,
            "6".into(),
            "src",
        )
        .unwrap();
        assert_eq!(nan_weapon.kill_probability, 1.5);

        let evil_tpl = parse_weapon_file(
            &weapons_dir.join("evil_tpl.weapon"),
            &root_dir,
            "5".into(),
            "src",
        )
        .unwrap();
        assert_eq!(evil_tpl.burst_shots, None);
        assert_eq!(evil_tpl.kill_probability, 0.0);
        assert!(evil_tpl.template_error.is_some());
    }
}
