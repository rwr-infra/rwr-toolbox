//! Local map preview image resolver for Running With Rifles maps.
//!
//! Resolves `map_id` (e.g. `media/packages/vanilla/maps/map3`,
//! `packages/vanilla/maps/map3`, or `vanilla/maps/map3`) strictly within the
//! configured game directory, optional extra scan directories, and
//! auto-detected Steam Workshop `270150` item directories.

use base64::Engine;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use tauri_plugin_opener::OpenerExt;

use crate::steam_library::{game_library_roots, RWR_APP_ID};
use crate::utils::{native_separators, resolve_packages_dirs};

/// Maximum map image size encoded into a data URL (16 MiB).
const MAX_MAP_IMAGE_BYTES: u64 = 16 * 1024 * 1024;

/// Preferred preview image filenames inside a map directory.
const MAP_IMAGE_CANDIDATES: &[&str] = &[
    "map.png",
    "mapview_frame.png",
    "map_preview.png",
    "preview.png",
];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MapPreviewView {
    pub data_url: String,
    pub map_dir: String,
    pub file_name: String,
    pub package_name: String,
    pub size_bytes: u64,
}

/// Normalize a `map_id` string into a safe package-relative path
/// (`<package>/maps/<map>` or `<package>/...`).
/// Rejects absolute paths, Windows drive/UNC prefixes, empty strings, and `..`.
fn normalize_map_rel(map_id: &str) -> Result<PathBuf, String> {
    let trimmed = map_id.trim();
    if trimmed.is_empty() {
        return Err("Map ID is empty".to_string());
    }
    // Accept both slash styles from server XML and save headers.
    let unified = trimmed.replace('\\', "/");
    let raw = Path::new(&unified);
    if raw.is_absolute() {
        return Err("Map ID must be relative".to_string());
    }

    let mut segments: Vec<String> = Vec::new();
    for component in raw.components() {
        match component {
            Component::Normal(seg) => {
                let s = seg
                    .to_str()
                    .ok_or_else(|| "Map ID contains non-UTF-8 characters".to_string())?;
                if !s.is_empty() {
                    segments.push(s.to_string());
                }
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err("Map ID contains unsafe path segment".to_string());
            }
        }
    }

    if segments.is_empty() {
        return Err("Map ID is empty".to_string());
    }

    // Strip leading `media/packages/` or `packages/` prefixes when present.
    let rel_slice = if segments.len() >= 2
        && segments[0].eq_ignore_ascii_case("media")
        && segments[1].eq_ignore_ascii_case("packages")
    {
        &segments[2..]
    } else if segments[0].eq_ignore_ascii_case("packages") {
        &segments[1..]
    } else {
        &segments[..]
    };

    if rel_slice.is_empty() {
        return Err("Map ID is missing package/map path".to_string());
    }

    let mut out = PathBuf::new();
    for seg in rel_slice {
        out.push(seg);
    }
    Ok(out)
}

fn package_name_from_rel(rel: &Path) -> String {
    rel.components()
        .next()
        .and_then(|c| c.as_os_str().to_str())
        .unwrap_or("unknown")
        .to_string()
}

fn push_unique_contained_dir(
    roots: &mut Vec<PathBuf>,
    seen: &mut std::collections::HashSet<PathBuf>,
    parent: &Path,
    candidate: PathBuf,
) {
    let Ok(parent_meta) = fs::symlink_metadata(parent) else {
        return;
    };
    if parent_meta.file_type().is_symlink() || !parent_meta.is_dir() {
        return;
    }
    let Ok(cand_meta) = fs::symlink_metadata(&candidate) else {
        return;
    };
    if cand_meta.file_type().is_symlink() || !cand_meta.is_dir() {
        return;
    }
    let Ok(canonical_parent) = fs::canonicalize(parent) else {
        return;
    };
    let Ok(canonical) = fs::canonicalize(&candidate) else {
        return;
    };
    if !canonical.starts_with(&canonical_parent) {
        return;
    }
    if seen.insert(canonical.clone()) {
        roots.push(canonical);
    }
}

/// Collect configured game + extra scan `packages/` roots without scanning Workshop.
fn collect_local_package_roots(
    game_dir: Option<&str>,
    extra_dirs: &[String],
) -> (Vec<PathBuf>, std::collections::HashSet<PathBuf>) {
    let mut roots = Vec::new();
    let mut seen = std::collections::HashSet::new();
    if let Some(dir) = game_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let base = Path::new(dir);
        for pkg_root in resolve_packages_dirs(base) {
            push_unique_contained_dir(&mut roots, &mut seen, base, pkg_root);
        }
    }
    for extra in extra_dirs {
        let trimmed = extra.trim();
        if trimmed.is_empty() {
            continue;
        }
        let base = Path::new(trimmed);
        for pkg_root in resolve_packages_dirs(base) {
            push_unique_contained_dir(&mut roots, &mut seen, base, pkg_root);
        }
    }
    (roots, seen)
}

/// Lightweight enumeration of unpacked Workshop item `packages/` roots across
/// every Steam library without inspecting zip archives or applying RWRMI
/// installer ranking (so map-only unpacked copies are never shadowed).
fn collect_workshop_package_roots(
    game_dir: Option<&str>,
    seen: &mut std::collections::HashSet<PathBuf>,
) -> Vec<PathBuf> {
    let Some(dir) = game_dir.map(str::trim).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let mut roots: Vec<PathBuf> = Vec::new();
    for library in game_library_roots(Path::new(dir)) {
        let content_dir = library
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(RWR_APP_ID);
        let Ok(entries) = fs::read_dir(&content_dir) else {
            continue;
        };
        let mut item_paths: Vec<PathBuf> = entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| {
                entry
                    .file_type()
                    .map(|ft| ft.is_dir() && !ft.is_symlink())
                    .unwrap_or(false)
            })
            .map(|entry| entry.path())
            .collect();
        item_paths.sort();
        for item_path in item_paths {
            for pkg_root in resolve_packages_dirs(&item_path) {
                push_unique_contained_dir(&mut roots, seen, &item_path, pkg_root);
            }
        }
    }
    roots
}

/// Search local game/extra roots first; only enumerate Workshop directories
/// when no matching preview image is found locally and `scan_workshop` is true.
fn resolve_map_image(
    game_dir: Option<&str>,
    extra_dirs: &[String],
    map_id: &str,
    scan_workshop: bool,
) -> Result<Option<(PathBuf, PathBuf, PathBuf, String)>, String> {
    let rel = normalize_map_rel(map_id)?;
    let (local_roots, mut seen) = collect_local_package_roots(game_dir, extra_dirs);
    if let Some((map_dir, image_path, file_name)) = find_map_image(&local_roots, &rel) {
        return Ok(Some((rel, map_dir, image_path, file_name)));
    }
    if scan_workshop {
        let workshop_roots = collect_workshop_package_roots(game_dir, &mut seen);
        if let Some((map_dir, image_path, file_name)) = find_map_image(&workshop_roots, &rel) {
            return Ok(Some((rel, map_dir, image_path, file_name)));
        }
    }
    Ok(None)
}

/// Check whether `expected_dir` is a valid map directory containing a preview
/// image beneath one of the permitted local or Workshop package roots.
fn validate_expected_map_dir(
    roots: &[PathBuf],
    rel: &Path,
    expected_dir: &Path,
) -> Option<PathBuf> {
    let canonical_expected = fs::canonicalize(expected_dir).ok()?;
    for root in roots {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        let Ok(canonical_dir) = fs::canonicalize(root.join(rel)) else {
            continue;
        };
        if canonical_dir == canonical_expected
            && canonical_dir.starts_with(&canonical_root)
            && canonical_dir.is_dir()
        {
            return Some(canonical_dir);
        }
    }
    None
}

/// Locate the canonical map preview image and directory within `roots`,
/// skipping candidates that exceed `MAX_MAP_IMAGE_BYTES` so smaller fallback
/// images or duplicate roots still succeed.
fn find_map_image(roots: &[PathBuf], rel: &Path) -> Option<(PathBuf, PathBuf, String)> {
    for root in roots {
        let Ok(canonical_root) = fs::canonicalize(root) else {
            continue;
        };
        let candidate_dir = root.join(rel);
        let Ok(canonical_dir) = fs::canonicalize(&candidate_dir) else {
            continue;
        };
        if !canonical_dir.starts_with(&canonical_root) || !canonical_dir.is_dir() {
            continue;
        }
        for name in MAP_IMAGE_CANDIDATES {
            let candidate_file = canonical_dir.join(name);
            if let Ok(canonical_file) = fs::canonicalize(&candidate_file) {
                if canonical_file.starts_with(&canonical_root) && canonical_file.is_file() {
                    let size = fs::metadata(&canonical_file)
                        .map(|m| m.len())
                        .unwrap_or(u64::MAX);
                    if size <= MAX_MAP_IMAGE_BYTES {
                        return Some((canonical_dir, canonical_file, (*name).to_string()));
                    }
                }
            }
        }
    }
    None
}

fn read_image_as_data_url(path: &Path) -> Result<(String, u64), String> {
    let file = File::open(path).map_err(|e| format!("Failed to open map image: {e}"))?;
    let size = file
        .metadata()
        .map_err(|e| format!("Failed to stat map image: {e}"))?
        .len();
    if size > MAX_MAP_IMAGE_BYTES {
        return Err(format!("Map image exceeds size limit ({size} bytes)"));
    }

    let mut bytes = Vec::with_capacity(size as usize);
    file.take(MAX_MAP_IMAGE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed to read map image: {e}"))?;
    if bytes.len() as u64 > MAX_MAP_IMAGE_BYTES {
        return Err("Map image exceeds size limit".to_string());
    }

    let mime = match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("webp") => "image/webp",
        _ => "image/png",
    };

    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    Ok((format!("data:{mime};base64,{encoded}"), bytes.len() as u64))
}

#[cfg(test)]
fn load_map_preview_from_roots(
    roots: &[PathBuf],
    map_id: &str,
) -> Result<Option<MapPreviewView>, String> {
    let rel = normalize_map_rel(map_id)?;
    let Some((map_dir, image_path, file_name)) = find_map_image(roots, &rel) else {
        return Ok(None);
    };
    let (data_url, size_bytes) = read_image_as_data_url(&image_path)?;
    Ok(Some(MapPreviewView {
        data_url,
        map_dir: native_separators(&map_dir).to_string_lossy().into_owned(),
        file_name,
        package_name: package_name_from_rel(&rel),
        size_bytes,
    }))
}

#[tauri::command]
pub async fn get_map_preview(
    game_dir: Option<String>,
    extra_dirs: Option<Vec<String>>,
    map_id: String,
    scan_workshop: Option<bool>,
) -> Result<Option<MapPreviewView>, String> {
    let allow_workshop = scan_workshop.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        let Some((rel, map_dir, image_path, file_name)) = resolve_map_image(
            game_dir.as_deref(),
            extra_dirs.as_deref().unwrap_or(&[]),
            &map_id,
            allow_workshop,
        )?
        else {
            return Ok(None);
        };
        let (data_url, size_bytes) = read_image_as_data_url(&image_path)?;
        Ok(Some(MapPreviewView {
            data_url,
            map_dir: native_separators(&map_dir).to_string_lossy().into_owned(),
            file_name,
            package_name: package_name_from_rel(&rel),
            size_bytes,
        }))
    })
    .await
    .map_err(|e| format!("Map preview worker failed: {e}"))?
}

#[tauri::command]
pub async fn reveal_map_folder(
    app: tauri::AppHandle,
    game_dir: Option<String>,
    extra_dirs: Option<Vec<String>>,
    map_id: String,
    scan_workshop: Option<bool>,
    expected_map_dir: Option<String>,
) -> Result<(), String> {
    let allow_workshop = scan_workshop.unwrap_or(true);
    let dir = tauri::async_runtime::spawn_blocking(move || {
        if let Some(expected) = expected_map_dir.as_deref().filter(|s| !s.is_empty()) {
            let rel = normalize_map_rel(&map_id)?;
            let (local_roots, mut seen) = collect_local_package_roots(
                game_dir.as_deref(),
                extra_dirs.as_deref().unwrap_or(&[]),
            );
            let expected_path = Path::new(expected);
            if let Some(valid) = validate_expected_map_dir(&local_roots, &rel, expected_path) {
                return Ok(valid);
            }
            if allow_workshop {
                let workshop_roots = collect_workshop_package_roots(game_dir.as_deref(), &mut seen);
                if let Some(valid) = validate_expected_map_dir(&workshop_roots, &rel, expected_path)
                {
                    return Ok(valid);
                }
            }
            return Err(format!("Map directory is no longer available: {map_id}"));
        }
        let found = resolve_map_image(
            game_dir.as_deref(),
            extra_dirs.as_deref().unwrap_or(&[]),
            &map_id,
            allow_workshop,
        )?;
        found
            .map(|(_, map_dir, _, _)| map_dir)
            .ok_or_else(|| format!("Map directory not found locally: {map_id}"))
    })
    .await
    .map_err(|e| format!("Map folder worker failed: {e}"))??;
    let native = native_separators(&dir);
    app.opener()
        .open_path(native.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn normalizes_valid_map_ids_and_rejects_traversal() {
        assert_eq!(
            normalize_map_rel("media/packages/vanilla/maps/map3").unwrap(),
            PathBuf::from("vanilla/maps/map3")
        );
        assert_eq!(
            normalize_map_rel("packages\\vanilla\\maps\\map3").unwrap(),
            PathBuf::from("vanilla/maps/map3")
        );
        assert_eq!(
            normalize_map_rel("vanilla/maps/map3").unwrap(),
            PathBuf::from("vanilla/maps/map3")
        );
        assert!(normalize_map_rel("").is_err());
        assert!(normalize_map_rel("../../../etc/passwd").is_err());
        assert!(normalize_map_rel("media/packages/../secret").is_err());
        assert!(normalize_map_rel("/etc/passwd").is_err());
    }

    #[test]
    fn finds_map_png_falls_back_to_mapview_frame_and_enforces_containment() {
        let tmp = TempDir::new().unwrap();
        let packages = tmp.path().join("packages");
        let map3 = packages.join("vanilla/maps/map3");
        let map_fb = packages.join("mod_a/maps/custom");
        fs::create_dir_all(&map3).unwrap();
        fs::create_dir_all(&map_fb).unwrap();

        let png_bytes = b"\x89PNG\r\n\x1a\nfake";
        fs::write(map3.join("map.png"), png_bytes).unwrap();
        fs::write(map_fb.join("mapview_frame.png"), png_bytes).unwrap();

        let view =
            load_map_preview_from_roots(&[packages.clone()], "media/packages/vanilla/maps/map3")
                .unwrap()
                .unwrap();
        assert_eq!(view.file_name, "map.png");
        assert_eq!(view.package_name, "vanilla");
        assert!(view.data_url.starts_with("data:image/png;base64,"));

        let fb = load_map_preview_from_roots(&[packages.clone()], "mod_a/maps/custom")
            .unwrap()
            .unwrap();
        assert_eq!(fb.file_name, "mapview_frame.png");
        assert_eq!(fb.package_name, "mod_a");

        assert!(
            load_map_preview_from_roots(&[packages.clone()], "vanilla/maps/missing")
                .unwrap()
                .is_none()
        );

        assert!(load_map_preview_from_roots(&[packages], "../../outside").is_err());
    }

    #[test]
    fn resolve_map_image_skips_empty_first_root_and_opens_matching_dir() {
        let tmp = TempDir::new().unwrap();
        let game = tmp.path().join("game");
        let extra = tmp.path().join("extra");
        let empty_map = game.join("media/packages/vanilla/maps/dup");
        let img_map = extra.join("media/packages/vanilla/maps/dup");
        fs::create_dir_all(&empty_map).unwrap();
        fs::create_dir_all(&img_map).unwrap();
        fs::write(img_map.join("map.png"), b"\x89PNG\r\n\x1a\nfake").unwrap();

        let resolved = resolve_map_image(
            Some(game.to_str().unwrap()),
            &[extra.to_string_lossy().into_owned()],
            "vanilla/maps/dup",
            false,
        )
        .unwrap()
        .unwrap();
        assert_eq!(resolved.1, fs::canonicalize(&img_map).unwrap());
    }
}
