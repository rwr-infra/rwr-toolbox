//! Weapon XML parsing and template inheritance resolution.

use super::models::{
    RawCommonness, RawHudIcon, RawInventory, RawModifier, RawProjectile, RawProjectileResult,
    RawSpecification, RawStance, RawTag, RawWeapon, StanceAccuracy, Weapon,
};
use crate::utils::{
    is_weapon_path, package_name_from_root, read_file_bounded_utf8, MAX_XML_SCAN_BYTES,
};
use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use std::borrow::Cow;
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

    // Single-pass tolerant streaming parse (handles non-contiguous repeated tags,
    // BOM, malformed triple-dash comments, unescaped `&`, and duplicate attributes).
    let mut raw_weapon = parse_raw_weapon(&content)?;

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
    let can_shoot_standing = raw_weapon
        .specification
        .can_shoot_standing
        .as_deref()
        .and_then(parse_optional_bool_flag);
    let can_shoot_crouching = raw_weapon
        .specification
        .can_shoot_crouching
        .as_deref()
        .and_then(parse_optional_bool_flag);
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
    let commonness_value = raw_weapon
        .commonness
        .as_ref()
        .and_then(|c| c.value)
        .filter(|v| v.is_finite());

    let proj_result = raw_weapon
        .projectile
        .as_ref()
        .and_then(|p| p.result.as_ref());
    let result_class = proj_result
        .and_then(|r| r.class.clone())
        .filter(|s| !s.is_empty());
    let damage = proj_result.and_then(|r| r.damage).filter(|v| v.is_finite());
    let blast_radius = proj_result.and_then(|r| r.radius).filter(|v| v.is_finite());
    let blast_push = proj_result.and_then(|r| r.push).filter(|v| v.is_finite());

    let speed_modifier = raw_weapon
        .modifiers
        .iter()
        .rev()
        .find(|m| {
            m.class
                .as_deref()
                .is_some_and(|c| c.eq_ignore_ascii_case("speed"))
        })
        .and_then(|m| m.value)
        .filter(|v| v.is_finite());

    let mut seen_chains = HashSet::new();
    let chain_variants: Vec<String> = raw_weapon
        .next_in_chain
        .into_iter()
        .map(|k| k.trim().to_string())
        .filter(|k| !k.is_empty() && seen_chains.insert(k.clone()))
        .collect();

    // Deduplicate stances by state_key (last wins) even when no template is merged.
    let stance_accuracies = dedupe_stances(raw_weapon.stances);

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
        accuracy_factor: raw_weapon
            .specification
            .accuracy_factor
            .filter(|v| v.is_finite()),
        sustained_fire_grow_step: raw_weapon
            .specification
            .sustained_fire_grow_step
            .filter(|v| v.is_finite()),
        sustained_fire_diminish_rate: raw_weapon
            .specification
            .sustained_fire_diminish_rate
            .filter(|v| v.is_finite()),
        can_shoot_standing,
        can_shoot_crouching,
        commonness_value,
        result_class,
        damage,
        blast_radius,
        blast_push,
        speed_modifier,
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
    let mut raw_weapon = parse_raw_weapon(&content)?;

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

    // Merge modifiers by class (child overrides parent; iterate parent in reverse
    // so the parent's last-wins entry is inherited when the child omits that class).
    let mut child_modifier_classes: HashSet<String> = child
        .modifiers
        .iter()
        .filter_map(|m| m.class.as_ref().map(|c| c.to_ascii_lowercase()))
        .collect();
    for m in parent.modifiers.into_iter().rev() {
        let key = m.class.as_ref().map(|c| c.to_ascii_lowercase());
        if let Some(k) = key {
            if child_modifier_classes.insert(k) {
                child.modifiers.push(m);
            }
        }
    }

    // Merge next_in_chain entries (child entries take precedence, inherit parent's)
    child.next_in_chain.extend(parent.next_in_chain);

    child
}

fn dedupe_stances(stances: Vec<RawStance>) -> Vec<StanceAccuracy> {
    let mut stance_map: HashMap<String, f64> = HashMap::new();
    for s in stances {
        if s.accuracy.is_finite() {
            stance_map.insert(s.state_key, s.accuracy);
        }
    }
    let mut entries: Vec<_> = stance_map.into_iter().collect();
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    entries
        .into_iter()
        .map(|(stance, accuracy)| StanceAccuracy { stance, accuracy })
        .collect()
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
    if child.damage.is_none() {
        child.damage = parent.damage;
    }
    if child.radius.is_none() {
        child.radius = parent.radius;
    }
    if child.push.is_none() {
        child.push = parent.push;
    }
    if child.kill_decay_start_time.is_none() {
        child.kill_decay_start_time = parent.kill_decay_start_time;
    }
    if child.kill_decay_end_time.is_none() {
        child.kill_decay_end_time = parent.kill_decay_end_time;
    }
}

fn parse_optional_bool_flag(raw: &str) -> Option<bool> {
    let trimmed = raw.trim();
    if let Ok(num) = trimmed.parse::<i32>() {
        return Some(num != 0);
    }
    match trimmed.to_ascii_lowercase().as_str() {
        "true" | "yes" => Some(true),
        "false" | "no" => Some(false),
        _ => None,
    }
}

fn parse_bool_flag(opt: Option<&str>, default: bool) -> bool {
    opt.and_then(parse_optional_bool_flag).unwrap_or(default)
}

/// Tolerantly sanitize common RWR / Workshop XML quirks without allocating for clean files:
/// - Strip leading UTF-8 BOM (`\u{feff}`)
/// - Normalize `<!---` / `--->` comment delimiters and collapse `--` inside comment bodies
/// - Escape bare `&` inside quoted attribute values (e.g. `Smith & Wesson Model 500`)
fn sanitize_rwr_xml(xml: &str) -> Cow<'_, str> {
    let stripped = xml.strip_prefix('\u{feff}').unwrap_or(xml);
    let needs_comment_fix = stripped.contains("<!--");
    let needs_amp_fix = stripped.contains('&');
    if !needs_comment_fix && !needs_amp_fix && stripped.len() == xml.len() {
        return Cow::Borrowed(xml);
    }
    if !needs_comment_fix && !needs_amp_fix {
        return Cow::Borrowed(stripped);
    }

    let mut out = String::with_capacity(stripped.len() + 16);
    let bytes = stripped.as_bytes();
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    let mut in_tag = false;
    let mut changed = stripped.len() != xml.len();

    while i < bytes.len() {
        // Handle XML comments outside quoted attributes.
        // Locate `-->` BEFORE trimming extra dashes so empty comments (`<!---->`)
        // never consume their own closing delimiter.
        if in_quote.is_none() && bytes[i..].starts_with(b"<!--") {
            let content_start = i + 4;
            if let Some(rel_end) = stripped[content_start..].find("-->") {
                let content_end = content_start + rel_end;
                let mut body_start = content_start;
                let mut body_end = content_end;
                while body_start < body_end && bytes[body_start] == b'-' {
                    body_start += 1;
                    changed = true;
                }
                while body_end > body_start && bytes[body_end - 1] == b'-' {
                    body_end -= 1;
                    changed = true;
                }
                out.push_str("<!--");
                let body = &stripped[body_start..body_end];
                if body.contains("--") {
                    out.push_str(&body.replace("--", "- -"));
                    changed = true;
                } else {
                    out.push_str(body);
                }
                out.push_str("-->");
                i = content_end + 3;
                continue;
            }
            // Unclosed comment: sanitize body and close cleanly.
            let mut body_start = content_start;
            while body_start < bytes.len() && bytes[body_start] == b'-' {
                body_start += 1;
            }
            out.push_str("<!--");
            out.push_str(&stripped[body_start..].replace("--", "- -"));
            out.push_str("-->");
            changed = true;
            break;
        }

        let ch = stripped[i..].chars().next().unwrap();
        let ch_len = ch.len_utf8();

        if let Some(q) = in_quote {
            if bytes[i] == q {
                in_quote = None;
                out.push(ch);
            } else if ch == '&' && !is_xml_entity_start(&stripped[i..]) {
                out.push_str("&amp;");
                changed = true;
            } else {
                out.push(ch);
            }
        } else {
            if ch == '<' {
                in_tag = true;
            } else if ch == '>' {
                in_tag = false;
            } else if in_tag && (bytes[i] == b'"' || bytes[i] == b'\'') {
                in_quote = Some(bytes[i]);
            }
            out.push(ch);
        }
        i += ch_len;
    }

    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(stripped)
    }
}

fn is_xml_entity_start(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('&') else {
        return false;
    };
    let rest_bytes = rest.as_bytes();
    // Bounded O(1) scan prevents quadratic behavior on long bare-`&` attributes.
    let Some(semi) = rest_bytes.iter().take(13).position(|&b| b == b';') else {
        return false;
    };
    if semi == 0 || semi > 12 {
        return false;
    }
    let name = &rest_bytes[..semi];
    if let Some(hex) = name
        .strip_prefix(b"#x")
        .or_else(|| name.strip_prefix(b"#X"))
    {
        !hex.is_empty() && hex.iter().all(|b| b.is_ascii_hexdigit())
    } else if let Some(dec) = name.strip_prefix(b"#") {
        !dec.is_empty() && dec.iter().all(|b| b.is_ascii_digit())
    } else {
        matches!(name, b"amp" | b"lt" | b"gt" | b"quot" | b"apos")
    }
}

fn attr_string(e: &BytesStart<'_>, target: &str) -> Option<String> {
    let mut result = None;
    for attr in e.attributes().with_checks(false).flatten() {
        if attr.key.as_ref() == target {
            if let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) {
                result = Some(val.into_owned());
            }
        }
    }
    result
}

fn parse_finite_f64(raw: Option<String>) -> Option<f64> {
    raw.and_then(|s| s.trim().parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn apply_specification_attrs(e: &BytesStart<'_>, spec: &mut RawSpecification) {
    for attr in e.attributes().with_checks(false).flatten() {
        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        let s = val.trim();
        match attr.key.as_ref() {
            "retrigger_time" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.retrigger_time = Some(v);
                    }
                }
            }
            "accuracy_factor" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.accuracy_factor = Some(v);
                    }
                }
            }
            "sustained_fire_grow_step" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.sustained_fire_grow_step = Some(v);
                    }
                }
            }
            "sustained_fire_diminish_rate" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.sustained_fire_diminish_rate = Some(v);
                    }
                }
            }
            "magazine_size" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.magazine_size = Some(v);
                    }
                }
            }
            "can_shoot_standing" => spec.can_shoot_standing = Some(s.to_string()),
            "can_shoot_crouching" => spec.can_shoot_crouching = Some(s.to_string()),
            "suppressed" => spec.suppressed = Some(s.to_string()),
            "name" => spec.name = Some(val.into_owned()),
            "class" => spec.class = Some(s.to_string()),
            "projectile_speed" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.projectile_speed = Some(v);
                    }
                }
            }
            "burst_shots" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.burst_shots = Some(v);
                    }
                }
            }
            "spread_range" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.spread_range = Some(v);
                    }
                }
            }
            "sight_range_modifier" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.sight_range_modifier = Some(v);
                    }
                }
            }
            "barrel_offset" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.barrel_offset = Some(v);
                    }
                }
            }
            "projectiles_per_shot" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.projectiles_per_shot = Some(v);
                    }
                }
            }
            "reload_time" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        spec.reload_time = Some(v);
                    }
                }
            }
            _ => {}
        }
    }
}

fn apply_projectile_result_attrs(e: &BytesStart<'_>, result: &mut RawProjectileResult) {
    for attr in e.attributes().with_checks(false).flatten() {
        let Ok(val) = attr.normalized_value(XmlVersion::Implicit1_0) else {
            continue;
        };
        let s = val.trim();
        match attr.key.as_ref() {
            "class" => result.class = Some(s.to_string()),
            "kill_probability" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.kill_probability = Some(v);
                    }
                }
            }
            "damage" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.damage = Some(v);
                    }
                }
            }
            "radius" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.radius = Some(v);
                    }
                }
            }
            "push" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.push = Some(v);
                    }
                }
            }
            "kill_decay_start_time" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.kill_decay_start_time = Some(v);
                    }
                }
            }
            "kill_decay_end_time" => {
                if let Ok(v) = s.parse::<f64>() {
                    if v.is_finite() {
                        result.kill_decay_end_time = Some(v);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Single-pass streaming parser for `.weapon` XML files.
/// Handles arbitrary interleaved sibling tags without `serde`/`DuplicateField` failures
/// while keeping weapon fields strictly scoped to direct `<weapon>` children and
/// projectile results strictly scoped to direct `<projectile>` children.
pub(super) fn parse_raw_weapon(xml: &str) -> Result<RawWeapon, anyhow::Error> {
    let cleaned = sanitize_rwr_xml(xml);
    let mut reader = Reader::from_str(&cleaned);
    let mut buf = Vec::new();
    let mut raw = RawWeapon::default();
    let mut depth: usize = 0;
    let mut saw_weapons_wrapper = false;
    let mut weapon_depth: Option<usize> = None;
    let mut saw_weapon_root = false;
    let mut projectile_depth: Option<usize> = None;

    let handle_element = |e: &BytesStart<'_>,
                          elem_depth: usize,
                          is_start: bool,
                          raw: &mut RawWeapon,
                          saw_weapons_wrapper: &mut bool,
                          weapon_depth: &mut Option<usize>,
                          saw_weapon_root: &mut bool,
                          projectile_depth: &mut Option<usize>| {
        // Accept standalone `<weapon>` at depth 0, or `<weapons><weapon>` wrapper at depth 1.
        if !*saw_weapon_root {
            if elem_depth == 0 && e.name().as_ref() == "weapons" && is_start {
                *saw_weapons_wrapper = true;
                return;
            }
            let is_valid_weapon_root = (elem_depth == 0 && !*saw_weapons_wrapper)
                || (elem_depth == 1 && *saw_weapons_wrapper);
            if is_valid_weapon_root && e.name().as_ref() == "weapon" {
                *saw_weapon_root = true;
                *weapon_depth = is_start.then_some(elem_depth);
                raw.key = attr_string(e, "key");
                raw.template_file = attr_string(e, "file");
            }
            return;
        }
        let Some(wd) = *weapon_depth else {
            return;
        };

        if elem_depth == wd + 1 && projectile_depth.is_none() {
            match e.name().as_ref() {
                "projectile" => {
                    let proj = raw.projectile.get_or_insert_with(RawProjectile::default);
                    if let Some(f) = attr_string(e, "file") {
                        proj.file = Some(f);
                    }
                    if is_start {
                        *projectile_depth = Some(elem_depth);
                    }
                }
                "tag" => {
                    raw.tags.push(RawTag {
                        name: attr_string(e, "name"),
                    });
                }
                "specification" => {
                    apply_specification_attrs(e, &mut raw.specification);
                }
                "hud_icon" => {
                    raw.hud_icon = Some(RawHudIcon {
                        filename: attr_string(e, "filename"),
                    });
                }
                "inventory" => {
                    let inv = raw.inventory.get_or_insert_with(RawInventory::default);
                    if let Some(v) = parse_finite_f64(attr_string(e, "encumbrance")) {
                        inv.encumbrance = Some(v);
                    }
                    if let Some(v) = parse_finite_f64(attr_string(e, "price")) {
                        inv.price = Some(v);
                    }
                }
                "commonness" => {
                    let c = raw.commonness.get_or_insert_with(RawCommonness::default);
                    if let Some(v) = parse_finite_f64(attr_string(e, "value")) {
                        c.value = Some(v);
                    }
                    if let Some(s) = attr_string(e, "in_stock") {
                        c.in_stock = Some(s);
                    }
                    if let Some(s) = attr_string(e, "can_respawn_with") {
                        c.can_respawn_with = Some(s);
                    }
                }
                "modifier" => {
                    let class = attr_string(e, "class");
                    let value = parse_finite_f64(attr_string(e, "value"));
                    raw.modifiers.push(RawModifier { class, value });
                }
                "next_in_chain" => {
                    if let Some(k) = attr_string(e, "key") {
                        let trimmed = k.trim();
                        if !trimmed.is_empty() {
                            raw.next_in_chain.push(trimmed.to_string());
                        }
                    }
                }
                "stance" => {
                    if let (Some(state_key), Some(accuracy)) = (
                        attr_string(e, "state_key"),
                        parse_finite_f64(attr_string(e, "accuracy")),
                    ) {
                        if !state_key.is_empty() {
                            raw.stances.push(RawStance {
                                state_key,
                                accuracy,
                            });
                        }
                    }
                }
                _ => {}
            }
        } else if projectile_depth.is_some_and(|pd| elem_depth == pd + 1)
            && e.name().as_ref() == "result"
        {
            let proj = raw.projectile.get_or_insert_with(RawProjectile::default);
            let res = proj.result.get_or_insert_with(RawProjectileResult::default);
            apply_projectile_result_attrs(e, res);
        }
    };

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let elem_depth = depth;
                handle_element(
                    e,
                    elem_depth,
                    true,
                    &mut raw,
                    &mut saw_weapons_wrapper,
                    &mut weapon_depth,
                    &mut saw_weapon_root,
                    &mut projectile_depth,
                );
                depth += 1;
            }
            Ok(Event::Empty(ref e)) => {
                handle_element(
                    e,
                    depth,
                    false,
                    &mut raw,
                    &mut saw_weapons_wrapper,
                    &mut weapon_depth,
                    &mut saw_weapon_root,
                    &mut projectile_depth,
                );
            }
            Ok(Event::End(ref e)) => {
                if depth == 0 {
                    return Err(anyhow::anyhow!("Unexpected closing tag: {:?}", e.name()));
                }
                depth -= 1;
                if projectile_depth == Some(depth) {
                    projectile_depth = None;
                } else if weapon_depth == Some(depth) {
                    weapon_depth = None;
                }
            }
            Ok(Event::Eof) => break,
            Err(e) => return Err(anyhow::anyhow!("XML parse error: {e}")),
            _ => {}
        }
        buf.clear();
    }

    if !saw_weapon_root {
        return Err(anyhow::anyhow!("Missing <weapon> root element"));
    }
    if depth != 0 {
        return Err(anyhow::anyhow!("Unclosed XML element before EOF"));
    }
    Ok(raw)
}

/// Single-pass streaming parser for external `.projectile` XML files.
/// Only reads direct `<result>` children of the `<projectile>` root element.
fn parse_raw_projectile(xml: &str) -> Option<RawProjectile> {
    let cleaned = sanitize_rwr_xml(xml);
    let mut reader = Reader::from_str(&cleaned);
    let mut buf = Vec::new();
    let mut proj = RawProjectile::default();
    let mut depth: usize = 0;
    let mut saw_root = false;
    let mut root_open = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(ref e)) => {
                let elem_depth = depth;
                if elem_depth == 0 && !saw_root {
                    if e.name().as_ref() != "projectile" {
                        return None;
                    }
                    saw_root = true;
                    root_open = true;
                    proj.file = attr_string(e, "file");
                } else if elem_depth == 1 && root_open && e.name().as_ref() == "result" {
                    let res = proj.result.get_or_insert_with(RawProjectileResult::default);
                    apply_projectile_result_attrs(e, res);
                }
                depth += 1;
            }
            Ok(Event::Empty(ref e)) => {
                if depth == 0 && !saw_root {
                    if e.name().as_ref() != "projectile" {
                        return None;
                    }
                    saw_root = true;
                    proj.file = attr_string(e, "file");
                } else if depth == 1 && root_open && e.name().as_ref() == "result" {
                    let res = proj.result.get_or_insert_with(RawProjectileResult::default);
                    apply_projectile_result_attrs(e, res);
                }
            }
            Ok(Event::End(ref e)) => {
                if depth == 0 {
                    return None;
                }
                depth -= 1;
                if depth == 0 && root_open && e.name().as_ref() == "projectile" {
                    root_open = false;
                }
            }
            Ok(Event::Eof) => break,
            Err(_) => return None,
            _ => {}
        }
        buf.clear();
    }
    (saw_root && depth == 0).then_some(proj)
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
        sanitize_finite(&mut result.kill_probability);
        sanitize_finite(&mut result.damage);
        sanitize_finite(&mut result.radius);
        sanitize_finite(&mut result.push);
    }
}

fn projectile_needs_external(proj: &RawProjectile) -> bool {
    let Some(r) = proj.result.as_ref() else {
        return true;
    };
    match r.class.as_deref() {
        Some("hit") => r.kill_probability.is_none(),
        Some("blast") => r.damage.is_none() || r.radius.is_none() || r.push.is_none(),
        Some(_) => {
            r.kill_probability.is_none()
                && (r.damage.is_none() || r.radius.is_none() || r.push.is_none())
        }
        None => true,
    }
}

fn resolve_weapon_projectile(raw_weapon: &mut RawWeapon, base_dir: &Path, packages_root: &Path) {
    let Some(proj) = raw_weapon.projectile.as_mut() else {
        return;
    };
    sanitize_projectile_numbers(proj);
    if !projectile_needs_external(proj) {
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
        let mut proj = parse_raw_projectile(&content)?;
        sanitize_projectile_numbers(&mut proj);
        if projectile_needs_external(&proj) {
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
    if child.can_shoot_crouching.is_none() && parent.can_shoot_crouching.is_some() {
        child.can_shoot_crouching = parent.can_shoot_crouching.clone();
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

    #[test]
    fn parses_non_contiguous_stances_malformed_xml_and_blast_fields() {
        let tmp = TempDir::new().unwrap();
        let root_dir = tmp.path().join("packages");
        let weapons_dir = root_dir.join("vanilla/weapons");
        std::fs::create_dir_all(&weapons_dir).unwrap();

        std::fs::write(
            weapons_dir.join("qlu_11.projectile"),
            r#"<?xml version="1.0" encoding="utf-8"?>
<projectile class="grenade" name="QLU11 GL">
    <result class="blast" radius="3.9" damage="0.75" push="0.4" decal="1" />
</projectile>"#,
        )
        .unwrap();

        // Mirrors vanilla qlu_11.weapon: non-contiguous <stance>, triple-dash comment,
        // blast radius override inheriting damage/push from external .projectile.
        std::fs::write(
            weapons_dir.join("qlu_11.weapon"),
            "\u{feff}<?xml version=\"1.0\" encoding=\"utf-8\"?>
<weapon key=\"qlu_11.weapon\">
    <tag name=\"assault\" />
    <specification name=\"QLU11 GL\" magazine_size=\"6\" retrigger_time=\"2.0\" accuracy_factor=\"1.0\" sustained_fire_grow_step=\"12.0\" sustained_fire_diminish_rate=\"0.5\" can_shoot_standing=\"0\" can_shoot_crouching=\"0\" suppressed=\"0\" class=\"4\" />
    <!--- triple-dash comment with inner -- dashes --->
    <commonness value=\"0.0\" can_respawn_with=\"0\" in_stock=\"0\" />
    <stance state_key=\"running\" accuracy=\"0.2\" />
    <projectile file=\"qlu_11.projectile\">
        <result class=\"blast\" radius=\"5.2\" />
    </projectile>
    <stance state_key=\"running\" accuracy=\"0.4\" />
    <stance state_key=\"prone\" accuracy=\"1.0\" />
    <modifier class=\"speed\" value=\"-0.45\" />
    <modifier class=\"other\" value=\"1.0\" />
</weapon>",
        )
        .unwrap();

        // Non-contiguous <commonness> (smaw.weapon), <modifier> (tti.weapon),
        // unescaped `&` (model_500.weapon), and duplicate attribute (kcco_rpk75.weapon).
        std::fs::write(
            weapons_dir.join("quirks.weapon"),
            r#"<weapon key="quirks.weapon">
    <commonness value="0.25" />
    <modifier class="speed" value="-0.1" />
    <specification name="Smith & Wesson Model 500" retrigger_time="0.5" retrigger_time="0.8" magazine_size="5" />
    <commonness in_stock="0" can_respawn_with="1" />
    <modifier class="speed" value="-0.2" />
</weapon>"#,
        )
        .unwrap();

        let qlu = parse_weapon_file(
            &weapons_dir.join("qlu_11.weapon"),
            &root_dir,
            "1".into(),
            "src",
        )
        .unwrap();
        assert_eq!(qlu.name, "QLU11 GL");
        assert_eq!(qlu.result_class.as_deref(), Some("blast"));
        assert_eq!(qlu.damage, Some(0.75));
        assert_eq!(qlu.blast_radius, Some(5.2));
        assert_eq!(qlu.blast_push, Some(0.4));
        assert_eq!(qlu.accuracy_factor, Some(1.0));
        assert_eq!(qlu.sustained_fire_grow_step, Some(12.0));
        assert_eq!(qlu.sustained_fire_diminish_rate, Some(0.5));
        assert_eq!(qlu.can_shoot_standing, Some(false));
        assert_eq!(qlu.can_shoot_crouching, Some(false));
        assert_eq!(qlu.commonness_value, Some(0.0));
        assert_eq!(qlu.speed_modifier, Some(-0.45));
        assert!(!qlu.in_stock);
        assert!(!qlu.can_respawn_with);
        // Last stance override wins per state_key
        assert_eq!(qlu.stance_accuracies.len(), 2);
        assert_eq!(qlu.stance_accuracies[0].stance, "prone");
        assert_eq!(qlu.stance_accuracies[1].stance, "running");
        assert_eq!(qlu.stance_accuracies[1].accuracy, 0.4);

        let quirks = parse_weapon_file(
            &weapons_dir.join("quirks.weapon"),
            &root_dir,
            "2".into(),
            "src",
        )
        .unwrap();
        assert_eq!(quirks.name, "Smith & Wesson Model 500");
        assert_eq!(quirks.retrigger_time, 0.8);
        assert_eq!(quirks.commonness_value, Some(0.25));
        assert!(!quirks.in_stock);
        assert!(quirks.can_respawn_with);
        assert_eq!(quirks.speed_modifier, Some(-0.2));
    }

    #[test]
    fn sanitize_rwr_xml_borrows_clean_input_and_preserves_entities() {
        let clean = r#"<weapon key="ak47.weapon"><specification name="AK47" /></weapon>"#;
        assert!(matches!(sanitize_rwr_xml(clean), Cow::Borrowed(_)));

        let with_entity = r#"<specification name="A &amp; B & C &#x26; D" />"#;
        assert_eq!(
            sanitize_rwr_xml(with_entity).as_ref(),
            r#"<specification name="A &amp; B &amp; C &#x26; D" />"#
        );
    }

    #[test]
    fn handles_empty_comment_scoping_malformed_structure_modifier_inherit_and_hit_skip() {
        // 1. Empty comment must not swallow subsequent elements
        let empty_comment =
            r#"<weapon key="ec.weapon"><!----><specification name="AK47" /></weapon>"#;
        let ec = parse_raw_weapon(empty_comment).unwrap();
        assert_eq!(ec.specification.name.as_deref(), Some("AK47"));

        // 2. Bounded entity scan handles many bare ampersands cleanly in linear time
        let many_amps = format!(
            r#"<weapon key="amp.weapon"><specification name="{}" /></weapon>"#,
            "&".repeat(5000)
        );
        let amp_w = parse_raw_weapon(&many_amps).unwrap();
        assert_eq!(
            amp_w.specification.name.as_deref().map(str::len),
            Some(5000)
        );

        // 3. Direct-child scoping: nested specification/result must not leak upward
        let nested_w = r#"<weapon key="n.weapon">
            <specification name="Outer" />
            <extension><specification name="Inner" /></extension>
            <projectile>
                <result class="hit" kill_probability="0.5" />
                <effect><result class="blast" damage="9.0" /></effect>
            </projectile>
        </weapon>"#;
        let nw = parse_raw_weapon(nested_w).unwrap();
        assert_eq!(nw.specification.name.as_deref(), Some("Outer"));
        assert_eq!(
            nw.projectile
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .class
                .as_deref(),
            Some("hit")
        );
        assert_eq!(
            nw.projectile
                .as_ref()
                .unwrap()
                .result
                .as_ref()
                .unwrap()
                .damage,
            None
        );

        // 4. External projectile scoping
        let nested_p = r#"<projectile>
            <result class="hit" kill_probability="0.5" />
            <effect><result class="blast" damage="2.0" /></effect>
        </projectile>"#;
        let np = parse_raw_projectile(nested_p).unwrap();
        assert_eq!(np.result.as_ref().unwrap().class.as_deref(), Some("hit"));
        assert_eq!(np.result.as_ref().unwrap().damage, None);

        // 5. Accept top-level <weapons><weapon> wrapper (shields / multi-weapon files)
        let wrapped = r#"<weapons><weapon key="riot_shield.weapon"><specification name="Riot Shield" /></weapon></weapons>"#;
        let wr = parse_raw_weapon(wrapped).unwrap();
        assert_eq!(wr.key.as_deref(), Some("riot_shield.weapon"));
        assert_eq!(wr.specification.name.as_deref(), Some("Riot Shield"));

        // 6. Reject mismatched / unclosed XML elements
        assert!(parse_raw_weapon(
            r#"<weapon><projectile></other><specification name="X" /></weapon>"#
        )
        .is_err());
        assert!(parse_raw_weapon(r#"<weapon><specification name="Unclosed" />"#).is_err());
        assert!(parse_raw_projectile(r#"<projectile><result class="hit" />"#).is_none());

        // 6. Last-wins modifier inheritance across templates
        let tmp = TempDir::new().unwrap();
        let root_dir = tmp.path().join("packages");
        let wdir = root_dir.join("vanilla/weapons");
        std::fs::create_dir_all(&wdir).unwrap();
        std::fs::write(
            wdir.join("parent_mod.weapon"),
            r#"<weapon key="parent_mod.weapon">
                <modifier class="speed" value="-0.1" />
                <modifier class="speed" value="-0.2" />
            </weapon>"#,
        )
        .unwrap();
        std::fs::write(
            wdir.join("child_mod.weapon"),
            r#"<weapon key="child_mod.weapon" file="parent_mod.weapon">
                <specification name="Child" />
            </weapon>"#,
        )
        .unwrap();
        let cm = parse_weapon_file(&wdir.join("child_mod.weapon"), &root_dir, "1".into(), "src")
            .unwrap();
        assert_eq!(cm.speed_modifier, Some(-0.2));

        // 7. Complete class="hit" result skips unnecessary external projectile lookup
        let hit_proj = RawProjectile {
            file: Some("missing.projectile".into()),
            result: Some(RawProjectileResult {
                class: Some("hit".into()),
                kill_probability: Some(0.65),
                ..Default::default()
            }),
        };
        assert!(!projectile_needs_external(&hit_proj));
        let blast_proj = RawProjectile {
            file: Some("ext.projectile".into()),
            result: Some(RawProjectileResult {
                class: Some("blast".into()),
                radius: Some(5.2),
                ..Default::default()
            }),
        };
        assert!(projectile_needs_external(&blast_proj));
    }

    #[test]
    #[ignore = "scans local Steam RWR + Workshop installation when present"]
    fn verify_real_local_weapon_corpus() {
        let mut roots = vec![PathBuf::from(
            "F:/SteamLibrary/steamapps/common/RunningWithRifles/media/packages",
        )];
        let ws = Path::new("F:/SteamLibrary/steamapps/workshop/content/270150");
        if ws.is_dir() {
            for entry in std::fs::read_dir(ws).unwrap().flatten() {
                let p = entry.path().join("media/packages");
                if p.is_dir() {
                    roots.push(p);
                }
            }
        }
        let mut total = 0usize;
        let mut ok = 0usize;
        let mut failed = Vec::new();
        let mut targets = HashMap::new();
        for root in &roots {
            for file in discover_weapons(root) {
                total += 1;
                let name = file.file_name().unwrap().to_string_lossy().to_string();
                match parse_weapon_file(&file, root, total.to_string(), "src") {
                    Ok(w) => {
                        ok += 1;
                        if matches!(
                            name.as_str(),
                            "qlu_11.weapon"
                                | "smaw.weapon"
                                | "tti.weapon"
                                | "ares_shrike.weapon"
                                | "suomi.weapon"
                                | "model_500.weapon"
                                | "mossberg.weapon"
                        ) && root.to_string_lossy().contains("common")
                        {
                            targets.insert(name, w);
                        }
                    }
                    Err(e) => failed.push((file, e.to_string())),
                }
            }
        }
        println!("CORPUS: {ok}/{total} parsed OK, {} failed", failed.len());
        for (f, e) in failed.iter().take(15) {
            println!("  FAIL: {} => {}", f.display(), e);
        }
        for k in [
            "qlu_11.weapon",
            "smaw.weapon",
            "tti.weapon",
            "ares_shrike.weapon",
            "suomi.weapon",
            "model_500.weapon",
        ] {
            let w = targets
                .get(k)
                .unwrap_or_else(|| panic!("Missing vanilla {k}"));
            println!(
                "  VANILLA OK: {k} name={:?} dmg={:?} rad={:?} push={:?} spd={:?} stances={}",
                w.name,
                w.damage,
                w.blast_radius,
                w.blast_push,
                w.speed_modifier,
                w.stance_accuracies.len()
            );
        }
        let qlu = &targets["qlu_11.weapon"];
        assert_eq!(qlu.name, "QLU11 GL");
        assert_eq!(qlu.damage, Some(0.75));
        assert_eq!(qlu.blast_radius, Some(5.2));
        assert_eq!(qlu.blast_push, Some(0.4));
        assert_eq!(qlu.speed_modifier, Some(-0.45));
    }
}
