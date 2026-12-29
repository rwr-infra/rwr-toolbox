//! Steam Workshop media package discovery and resource statistics.
//!
//! Reuses `steam_library` to find all RWR (`270150`) library roots for the
//! game's Steam client, skips items hidden via `disabledWorkshopItems` BEFORE
//! walking them, validates every directory/file without following symlinks and
//! with canonical containment inside the item root, selects duplicate copies
//! preferring unpacked `media/packages/*`, and counts weapons, item definitions,
//! maps, files, and disk size in one pass.

use quick_xml::events::Event;
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

use crate::steam_library::{game_library_roots, workshop_content_dir, RWR_APP_ID};
use crate::utils::{
    is_carry_item_path, is_contained_dir_no_symlink, is_visual_item_path, is_weapon_path,
    MAX_XML_SCAN_BYTES,
};

/// One unpacked game package found under `<workshop_item>/media/packages/<name>`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopMediaPackage {
    /// Directory name under `media/packages/` (matches `Weapon`/`Item.packageName`).
    pub name: String,
    /// Whether `package_config.xml` exists as a regular file at the package root.
    pub has_config: bool,
    pub weapon_count: usize,
    pub item_count: usize,
    pub map_count: usize,
    pub file_count: usize,
    pub size_bytes: u64,
}

/// One Steam Workshop item containing at least one recognized media package.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopMediaSource {
    pub item_id: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub weapon_count: usize,
    pub item_count: usize,
    pub map_count: usize,
    pub file_count: usize,
    pub packages: Vec<WorkshopMediaPackage>,
}

fn is_regular_file_contained(path: &Path, canon_root: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return false;
    }
    fs::canonicalize(path).is_ok_and(|canon| canon.starts_with(canon_root))
}

fn is_map_dir(dir: &Path, canon_root: &Path) -> bool {
    const MARKERS: &[&str] = &[
        "map.png",
        "mapview_frame.png",
        "map_preview.png",
        "preview.png",
        "objects.svg",
    ];
    MARKERS
        .iter()
        .any(|name| is_regular_file_contained(&dir.join(name), canon_root))
}

fn count_maps(pkg_dir: &Path, canon_item_root: &Path) -> usize {
    let maps_dir = pkg_dir.join("maps");
    if !is_contained_dir_no_symlink(&maps_dir, canon_item_root) {
        return 0;
    }
    let Ok(entries) = fs::read_dir(maps_dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|entry| {
            let path = entry.path();
            is_contained_dir_no_symlink(&path, canon_item_root)
                && is_map_dir(&path, canon_item_root)
        })
        .count()
}

/// Count `<carry_item>` definitions inside a `.carry_item` file to stay aligned
/// with `items::parse::parse_carry_item` flattening multiple definitions per file.
fn count_carry_item_definitions(path: &Path, canon_item_root: &Path) -> usize {
    if !is_regular_file_contained(path, canon_item_root) {
        return 0;
    }
    let Ok(canon_path) = fs::canonicalize(path) else {
        return 0;
    };
    let Ok(file) = File::open(&canon_path) else {
        return 0;
    };
    let mut buf = Vec::new();
    if file
        .take(MAX_XML_SCAN_BYTES.saturating_add(1))
        .read_to_end(&mut buf)
        .is_err()
        || buf.len() as u64 > MAX_XML_SCAN_BYTES
    {
        return 0;
    }

    let mut reader = Reader::from_reader(buf.as_slice());
    reader.config_mut().trim_text(true);
    let mut count = 0usize;
    loop {
        match reader.read_event() {
            Ok(Event::Start(ref e)) | Ok(Event::Empty(ref e))
                if e.name().as_ref() == "carry_item" =>
            {
                count += 1;
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
    }
    count
}

fn dir_modified_ms(path: &Path) -> u64 {
    fs::symlink_metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|dur| dur.as_millis() as u64)
        .unwrap_or(0)
}

fn scan_package_dir(
    name: String,
    pkg_dir: &Path,
    canon_item_root: &Path,
) -> Option<(WorkshopMediaPackage, u64)> {
    let has_config =
        is_regular_file_contained(&pkg_dir.join("package_config.xml"), canon_item_root);
    let map_count = count_maps(pkg_dir, canon_item_root);

    let mut weapon_count = 0usize;
    let mut item_count = 0usize;
    let mut file_count = 0usize;
    let mut size_bytes = 0u64;
    let mut latest_ms = 0u64;

    for entry in WalkDir::new(pkg_dir)
        .follow_links(false)
        .into_iter()
        .filter_map(Result::ok)
    {
        let ft = entry.file_type();
        if !ft.is_file() || ft.is_symlink() {
            continue;
        }
        let path = entry.path();
        file_count += 1;
        if let Ok(meta) = entry.metadata() {
            size_bytes = size_bytes.saturating_add(meta.len());
            if let Ok(mod_time) = meta.modified() {
                if let Ok(dur) = mod_time.duration_since(UNIX_EPOCH) {
                    latest_ms = latest_ms.max(dur.as_millis() as u64);
                }
            }
        }
        if is_weapon_path(path) {
            weapon_count += 1;
        } else if is_carry_item_path(path) {
            item_count += count_carry_item_definitions(path, canon_item_root);
        } else if is_visual_item_path(path) {
            item_count += 1;
        }
    }

    // Skip non-package folders (e.g. `optional/` holding only fonts/crosshairs).
    if !has_config && weapon_count == 0 && item_count == 0 && map_count == 0 {
        return None;
    }

    Some((
        WorkshopMediaPackage {
            name,
            has_config,
            weapon_count,
            item_count,
            map_count,
            file_count,
            size_bytes,
        },
        latest_ms,
    ))
}

fn scan_item_dir(item_id: String, item_dir: &Path) -> Option<WorkshopMediaSource> {
    let item_meta = fs::symlink_metadata(item_dir).ok()?;
    if !item_meta.file_type().is_dir() || item_meta.file_type().is_symlink() {
        return None;
    }
    let canon_item_root = fs::canonicalize(item_dir).ok()?;

    let media_dir = item_dir.join("media");
    if !is_contained_dir_no_symlink(&media_dir, &canon_item_root) {
        return None;
    }
    let packages_dir = media_dir.join("packages");
    if !is_contained_dir_no_symlink(&packages_dir, &canon_item_root) {
        return None;
    }

    let entries = fs::read_dir(&packages_dir).ok()?;
    let mut packages = Vec::new();
    let mut modified_ms = dir_modified_ms(item_dir);

    for entry in entries.flatten() {
        let pkg_path = entry.path();
        if !is_contained_dir_no_symlink(&pkg_path, &canon_item_root) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if let Some((pkg, pkg_latest_ms)) = scan_package_dir(name, &pkg_path, &canon_item_root) {
            modified_ms = modified_ms.max(pkg_latest_ms);
            packages.push(pkg);
        }
    }

    if packages.is_empty() {
        return None;
    }

    packages.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));

    let weapon_count = packages.iter().map(|p| p.weapon_count).sum();
    let item_count = packages.iter().map(|p| p.item_count).sum();
    let map_count = packages.iter().map(|p| p.map_count).sum();
    let file_count = packages.iter().map(|p| p.file_count).sum();
    let size_bytes = packages.iter().map(|p| p.size_bytes).sum();

    Some(WorkshopMediaSource {
        item_id,
        path: item_dir.to_string_lossy().into_owned(),
        size_bytes,
        modified_ms,
        weapon_count,
        item_count,
        map_count,
        file_count,
        packages,
    })
}

fn source_rank(source: &WorkshopMediaSource) -> (usize, usize, usize, u64) {
    (
        source.packages.len(),
        source.weapon_count + source.item_count,
        source.file_count,
        source.size_bytes,
    )
}

fn collect_workshop_media_sources(
    game_dir: &Path,
    disabled_items: &[String],
) -> Vec<WorkshopMediaSource> {
    let libraries = game_library_roots(game_dir);
    collect_from_libraries(&libraries, disabled_items)
}

fn collect_from_libraries(
    libraries: &[PathBuf],
    disabled_items: &[String],
) -> Vec<WorkshopMediaSource> {
    if libraries.is_empty() {
        return Vec::new();
    }

    let disabled: HashSet<&str> = disabled_items.iter().map(String::as_str).collect();
    let mut by_id: HashMap<String, WorkshopMediaSource> = HashMap::new();

    for library in libraries {
        let content_dir = workshop_content_dir(library, RWR_APP_ID);
        let Ok(entries) = fs::read_dir(&content_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let item_id = entry.file_name().to_string_lossy().into_owned();
            // Filter disabled subscriptions BEFORE inspecting archives or walking trees.
            if disabled.contains(item_id.as_str()) {
                continue;
            }
            let Some(candidate) = scan_item_dir(item_id.clone(), &entry.path()) else {
                continue;
            };
            let should_replace = by_id
                .get(&item_id)
                .is_none_or(|existing| source_rank(&candidate) > source_rank(existing));
            if should_replace {
                by_id.insert(item_id, candidate);
            }
        }
    }

    let mut sources: Vec<WorkshopMediaSource> = by_id.into_values().collect();
    sources.sort_by(|a, b| a.item_id.cmp(&b.item_id));
    sources
}

/// Discover all enabled Steam Workshop items that ship unpacked `media/packages/*`
/// resources and compute per-package counts for the Data page.
#[tauri::command]
pub async fn discover_workshop_media(
    game_dir: String,
    disabled_items: Option<Vec<String>>,
) -> Result<Vec<WorkshopMediaSource>, String> {
    let disabled = disabled_items.unwrap_or_default();
    tauri::async_runtime::spawn_blocking(move || {
        collect_workshop_media_sources(Path::new(&game_dir), &disabled)
    })
    .await
    .map_err(|e| format!("Workshop media scan task failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn make_steam_lib(tmp: &TempDir, name: &str) -> (PathBuf, PathBuf) {
        let steam = tmp.path().join(name);
        let workshop = steam
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(RWR_APP_ID);
        fs::create_dir_all(&workshop).unwrap();
        (steam, workshop)
    }

    #[test]
    fn non_steam_game_dir_returns_empty() {
        let tmp = TempDir::new().unwrap();
        let standalone = tmp.path().join("RunningWithRifles");
        fs::create_dir_all(&standalone).unwrap();
        assert!(collect_workshop_media_sources(&standalone, &[]).is_empty());
    }

    #[test]
    fn discovers_media_packages_matches_extensions_and_counts_item_definitions() {
        let tmp = TempDir::new().unwrap();
        let (lib, workshop) = make_steam_lib(&tmp, "SteamLibrary");

        // Item 1001: real media package + uppercase ext (ignored) + multi-def carry_item + noise
        let pkg = workshop
            .join("1001")
            .join("media")
            .join("packages")
            .join("Alpha");
        fs::create_dir_all(pkg.join("weapons")).unwrap();
        fs::create_dir_all(pkg.join("items")).unwrap();
        fs::create_dir_all(pkg.join("maps").join("map1")).unwrap();
        fs::write(pkg.join("package_config.xml"), "<package />").unwrap();
        fs::write(pkg.join("weapons").join("a.weapon"), "<weapon />").unwrap();
        fs::write(pkg.join("weapons").join("b.WEAPON"), "<weapon />").unwrap();
        fs::write(
            pkg.join("items").join("c.carry_item"),
            "<carry_items><carry_item key=\"x\" /><carry_item key=\"y\" /></carry_items>",
        )
        .unwrap();
        fs::write(pkg.join("items").join("d.visual_item"), "<visual_item />").unwrap();
        fs::write(pkg.join("maps").join("map1").join("map.png"), [0u8; 32]).unwrap();
        fs::write(
            workshop
                .join("1001")
                .join("media")
                .join("packages")
                .join("readme.txt"),
            "hi",
        )
        .unwrap();
        let optional = workshop
            .join("1001")
            .join("media")
            .join("packages")
            .join("optional");
        fs::create_dir_all(&optional).unwrap();
        fs::write(optional.join("crosshair.png"), [0u8; 16]).unwrap();

        // Item 1002: disabled item
        let disabled_pkg = workshop
            .join("1002")
            .join("media")
            .join("packages")
            .join("Beta");
        fs::create_dir_all(disabled_pkg.join("weapons")).unwrap();
        fs::write(disabled_pkg.join("weapons").join("x.weapon"), "<weapon />").unwrap();

        // Item 1003: REXT plugin only
        let rext_item = workshop.join("1003");
        fs::create_dir_all(&rext_item).unwrap();
        fs::write(rext_item.join("Core-1.0.0.rextpkg"), [0u8; 8]).unwrap();

        let result = collect_from_libraries(&[lib], &["1002".to_string()]);
        assert_eq!(result.len(), 1);
        let src = &result[0];
        assert_eq!(src.item_id, "1001");
        assert_eq!(src.weapon_count, 1); // b.WEAPON skipped (case-sensitive scanner parity)
        assert_eq!(src.item_count, 3); // 2 carry_item defs + 1 visual_item
        assert_eq!(src.map_count, 1);
        assert_eq!(src.file_count, 6);
        assert_eq!(src.packages.len(), 1);
        assert_eq!(src.packages[0].name, "Alpha");
        assert!(src.packages[0].has_config);
        assert!(src.size_bytes > 0);
    }

    #[test]
    fn duplicate_subscription_prefers_unpacked_media_over_archive_only_copy() {
        let tmp = TempDir::new().unwrap();
        let (lib_archive, ws_archive) = make_steam_lib(&tmp, "LibArchive");
        let (lib_media, ws_media) = make_steam_lib(&tmp, "LibMedia");

        let archive_item = ws_archive.join("3001");
        fs::create_dir_all(&archive_item).unwrap();
        fs::write(archive_item.join("mod.zip"), [0u8; 64]).unwrap();

        let media_pkg = ws_media
            .join("3001")
            .join("media")
            .join("packages")
            .join("Gamma");
        fs::create_dir_all(media_pkg.join("weapons")).unwrap();
        fs::write(media_pkg.join("weapons").join("g.weapon"), "<weapon />").unwrap();

        let result = collect_from_libraries(&[lib_archive, lib_media], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].item_id, "3001");
        assert_eq!(result[0].packages[0].name, "Gamma");
        assert_eq!(result[0].weapon_count, 1);
    }

    #[test]
    fn includes_package_without_config_when_it_has_resources() {
        let tmp = TempDir::new().unwrap();
        let (lib, workshop) = make_steam_lib(&tmp, "SteamLibrary");

        let pkg = workshop
            .join("2001")
            .join("media")
            .join("packages")
            .join("NoCfg");
        fs::create_dir_all(pkg.join("weapons")).unwrap();
        fs::write(pkg.join("weapons").join("w.weapon"), "<weapon />").unwrap();

        let result = collect_from_libraries(&[lib], &[]);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].packages[0].name, "NoCfg");
        assert!(!result[0].packages[0].has_config);
        assert_eq!(result[0].weapon_count, 1);
    }
}
