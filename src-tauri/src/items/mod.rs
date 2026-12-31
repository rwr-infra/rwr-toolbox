//! Items directory scanner module
//!
//! Scans RWR game directory for item XML files (.carry_item, .visual_item, etc.),
//! parses them, and returns structured item data to the frontend.

mod icons;
mod models;
mod parse;
mod templates;

#[allow(unused_imports)]
pub use models::{Item, ItemCapacity, ItemCommonness, ItemModifier, ItemScanResult, ScanError};

use crate::utils::{is_carry_item_path, is_visual_item_path, resolve_packages_dirs};
use crate::ScanEvent;
use parse::{parse_carry_item, parse_visual_item};
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use tauri::ipc::Channel;
use walkdir::WalkDir;

const BATCH_SIZE: usize = 50;

/// Scan items from a game/workshop directory.
///
/// `directory` / `game_path` may be either:
/// - the `packages` directory
/// - the game/workshop root that contains `media/` (we'll scan `media/packages`)
#[tauri::command]
pub async fn scan_items(
    game_path: String,
    directory: Option<String>,
    on_event: Channel<ScanEvent<Item>>,
) -> Result<(), String> {
    let source_directory = directory.clone().unwrap_or_else(|| game_path.clone());
    let package_roots = resolve_packages_dirs(Path::new(&source_directory));

    #[cfg(debug_assertions)]
    {
        eprintln!(
            "[scan_items] source_directory={} roots={}",
            source_directory,
            package_roots
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" | ")
        );
    }

    if package_roots.iter().all(|p| !p.exists()) {
        let paths = package_roots
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Directory not found (tried: {paths})"));
    }

    // Collect all relevant files across possible packages roots (macOS app bundle + external media).
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &package_roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() || entry.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if is_carry_item_path(path) || is_visual_item_path(path) {
                files.push((root.clone(), path.to_path_buf()));
            }
        }
    }

    let send_event = |evt: ScanEvent<Item>| -> Result<(), String> {
        on_event
            .send(evt)
            .map_err(|e| format!("Failed to send scan event: {e}"))
    };

    #[cfg(debug_assertions)]
    {
        eprintln!("[scan_items] discovered_files={}", files.len());
    }

    if files.is_empty() {
        // Nothing to scan, but still notify the frontend so it can stop loading.
        send_event(ScanEvent::Finished)?;
        return Ok(());
    }

    let total = files.len();
    send_event(ScanEvent::Progress { current: 0, total })?;

    // Parallel processing using rayon.
    // Note: carry_item files may contain multiple <carry_item> elements, so we return Vec<Item>.
    let all_results: Vec<Result<Vec<Item>, String>> = files
        .into_par_iter()
        .enumerate()
        .map(|(index, (packages_root, path))| {
            let file_str = path.to_string_lossy().to_string();
            let is_carry_item = path.extension().is_some_and(|ext| ext == "carry_item");
            let base_id = format!("{}_{}", file_str, index);

            if is_carry_item {
                parse_carry_item(&path, &packages_root, base_id, &source_directory)
            } else {
                parse_visual_item(&path, &packages_root, base_id, &source_directory)
                    .map(|i| vec![i])
            }
        })
        .collect();

    #[cfg(debug_assertions)]
    {
        let ok_count = all_results.iter().filter(|r| r.is_ok()).count();
        let err_count = all_results.len() - ok_count;
        let item_count: usize = all_results
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .map(|v| v.len())
            .sum();
        eprintln!(
            "[scan_items] parsed_ok={} parsed_err={} parsed_items={}",
            ok_count, err_count, item_count
        );
    }

    // Send in batches
    for (i, chunk) in all_results.chunks(BATCH_SIZE).enumerate() {
        let items: Vec<Item> = chunk
            .iter()
            .filter_map(|r| r.as_ref().ok())
            .flat_map(|v| v.iter().cloned())
            .collect();
        let errors: Vec<String> = chunk
            .iter()
            .filter_map(|r| r.as_ref().err().cloned())
            .collect();

        if !items.is_empty() {
            send_event(ScanEvent::Chunk(items))?;
        }

        for error in errors {
            send_event(ScanEvent::Error(error))?;
        }

        send_event(ScanEvent::Progress {
            current: ((i + 1) * BATCH_SIZE).min(total),
            total,
        })?;
    }

    send_event(ScanEvent::Finished)?;

    Ok(())
}

/// Fallback scan API (no IPC `Channel`).
#[tauri::command]
pub async fn scan_items_collect(
    game_path: String,
    directory: Option<String>,
) -> Result<ItemScanResult, String> {
    let started = std::time::Instant::now();

    let source_directory = directory.clone().unwrap_or_else(|| game_path.clone());
    let package_roots = resolve_packages_dirs(Path::new(&source_directory));

    if package_roots.iter().all(|p| !p.exists()) {
        let paths = package_roots
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ");
        return Err(format!("Directory not found (tried: {paths})"));
    }

    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &package_roots {
        if !root.exists() {
            continue;
        }
        for entry in WalkDir::new(root)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() || entry.file_type().is_symlink() {
                continue;
            }
            let path = entry.path();
            if is_carry_item_path(path) || is_visual_item_path(path) {
                files.push((root.clone(), path.to_path_buf()));
            }
        }
    }

    if files.is_empty() {
        return Ok(ItemScanResult {
            items: vec![],
            errors: vec![],
            duplicate_keys: vec![],
            scan_time: started.elapsed().as_millis() as u64,
        });
    }

    let all_results: Vec<Result<Vec<Item>, ScanError>> = files
        .into_par_iter()
        .enumerate()
        .map(|(index, (packages_root, path))| {
            let file_str = path.to_string_lossy().to_string();
            let is_carry_item = path.extension().is_some_and(|ext| ext == "carry_item");
            let base_id = format!("{}_{}", file_str, index);

            let parsed = if is_carry_item {
                parse_carry_item(&path, &packages_root, base_id, &source_directory)
            } else {
                parse_visual_item(&path, &packages_root, base_id, &source_directory)
                    .map(|i| vec![i])
            };

            parsed.map_err(|e| ScanError {
                file: file_str,
                error: e,
                severity: "error".to_string(),
            })
        })
        .collect();

    let items: Vec<Item> = all_results
        .iter()
        .filter_map(|r| r.as_ref().ok())
        .flat_map(|v| v.iter().cloned())
        .collect();
    let errors: Vec<ScanError> = all_results
        .iter()
        .filter_map(|r| r.as_ref().err().cloned())
        .collect();

    Ok(ItemScanResult {
        items,
        errors,
        duplicate_keys: vec![],
        scan_time: started.elapsed().as_millis() as u64,
    })
}

/// Get the absolute path to a texture file for item icon rendering
/// Navigates from item file location to textures/ folder (sibling directory)
#[tauri::command]
pub async fn get_item_texture_path(
    item_file_path: String,
    icon_filename: String,
) -> Result<String, String> {
    icons::item_texture_path(&item_file_path, &icon_filename)
}

/// Get item icon as base64 data URL
/// This bypasses asset:// protocol encoding issues
#[tauri::command]
pub async fn get_item_icon_base64(
    item_file_path: String,
    icon_filename: String,
) -> Result<String, String> {
    icons::item_icon_base64(&item_file_path, &icon_filename)
}
