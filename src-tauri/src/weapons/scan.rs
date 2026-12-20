//! Weapon scan and game path validation Tauri commands.

use super::models::{ScanError, ValidationResult, Weapon, WeaponScanResult};
use super::parse::{discover_weapons, parse_weapon_file};
use crate::utils::resolve_packages_dirs;
use crate::ScanEvent;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use tauri::ipc::Channel;
use walkdir::WalkDir;

const BATCH_SIZE: usize = 50;

/// Validate game directory path
#[tauri::command]
pub async fn validate_game_path(path: String) -> Result<ValidationResult, String> {
    let input_path = Path::new(&path);

    // Check if input path exists
    if !input_path.exists() {
        return Ok(ValidationResult {
            valid: false,
            weapons_path: String::new(),
            package_count: 0,
            error_code: Some("PATH_NOT_EXISTS".to_string()),
            message: Some(format!("Path does not exist: {}", path)),
        });
    }

    // Determine packages directory:
    // - If input ends with "packages", use it directly
    // - Otherwise, join with "packages"
    let packages_dir = if input_path.ends_with("packages") {
        input_path.to_path_buf()
    } else {
        input_path.join("packages")
    };

    // Check if packages directory exists
    if !packages_dir.exists() {
        return Ok(ValidationResult {
            valid: false,
            weapons_path: String::new(),
            package_count: 0,
            error_code: Some("PACKAGES_NOT_FOUND".to_string()),
            message: Some(format!(
                "packages directory not found. Expected: {}",
                packages_dir.display()
            )),
        });
    }

    // Check if it's a directory
    if !packages_dir.is_dir() {
        return Ok(ValidationResult {
            valid: false,
            weapons_path: String::new(),
            package_count: 0,
            error_code: Some("PACKAGES_NOT_DIRECTORY".to_string()),
            message: Some(format!(
                "packages path is not a directory: {}",
                packages_dir.display()
            )),
        });
    }

    // Count packages
    let package_count = WalkDir::new(&packages_dir)
        .min_depth(1)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .count();

    Ok(ValidationResult {
        valid: true,
        weapons_path: packages_dir.to_string_lossy().to_string(),
        package_count,
        error_code: None,
        message: Some("Directory is valid".to_string()),
    })
}

/// Scan all weapon files from a game/workshop directory.
///
/// `directory` / `game_path` may be either:
/// - the `packages` directory
/// - the game/workshop root that contains `media/` (we'll scan `media/packages`)
#[tauri::command]
pub async fn scan_weapons(
    game_path: String,
    directory: Option<String>,
    on_event: Channel<ScanEvent<Weapon>>,
) -> Result<(), String> {
    let source_directory = directory.clone().unwrap_or_else(|| game_path.clone());
    let package_roots = resolve_packages_dirs(Path::new(&source_directory));

    #[cfg(debug_assertions)]
    {
        eprintln!(
            "[scan_weapons] source_directory={} roots={}",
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

    // Collect all .weapon files across possible packages roots (macOS app bundle + external media).
    let mut weapon_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &package_roots {
        if !root.exists() {
            continue;
        }
        for weapon_file in discover_weapons(root) {
            weapon_files.push((root.clone(), weapon_file));
        }
    }

    let send_event = |evt: ScanEvent<Weapon>| -> Result<(), String> {
        on_event
            .send(evt)
            .map_err(|e| format!("Failed to send scan event: {e}"))
    };

    #[cfg(debug_assertions)]
    {
        eprintln!("[scan_weapons] discovered_files={}", weapon_files.len());
    }

    if weapon_files.is_empty() {
        // Nothing to scan, but still notify the frontend so it can stop loading.
        send_event(ScanEvent::Finished)?;
        return Ok(());
    }

    let total = weapon_files.len();
    send_event(ScanEvent::Progress { current: 0, total })?;

    // Parallel processing with chunked channel sending
    let all_results: Vec<Result<Weapon, ScanError>> = weapon_files
        .into_par_iter()
        .enumerate()
        .map(|(index, (packages_root, weapon_file))| {
            let file_str = weapon_file.to_string_lossy().to_string();
            let id = format!("{}_{}", file_str, index);

            parse_weapon_file(&weapon_file, &packages_root, id, &source_directory).map_err(|e| {
                ScanError {
                    file: file_str,
                    error: e.to_string(),
                    severity: "error".to_string(),
                }
            })
        })
        .collect();

    #[cfg(debug_assertions)]
    {
        let ok_count = all_results.iter().filter(|r| r.is_ok()).count();
        let err_count = all_results.len() - ok_count;
        eprintln!(
            "[scan_weapons] parsed_ok={} parsed_err={}",
            ok_count, err_count
        );
    }

    // Send in batches
    for (i, chunk) in all_results.chunks(BATCH_SIZE).enumerate() {
        let weapons: Vec<Weapon> = chunk
            .iter()
            .filter_map(|r| r.as_ref().ok().cloned())
            .collect();
        let errors: Vec<ScanError> = chunk
            .iter()
            .filter_map(|r| r.as_ref().err().cloned())
            .collect();

        if !weapons.is_empty() {
            send_event(ScanEvent::Chunk(weapons))?;
        }

        for error in errors {
            send_event(ScanEvent::Error(error.error))?;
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
///
/// Some environments (notably macOS WebView) may fail to deliver IPC channel
/// messages reliably. This command returns all results in one payload; the
/// frontend can still process the returned array in a worker in smaller chunks.
#[tauri::command]
pub async fn scan_weapons_collect(
    game_path: String,
    directory: Option<String>,
) -> Result<WeaponScanResult, String> {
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

    let mut weapon_files: Vec<(PathBuf, PathBuf)> = Vec::new();
    for root in &package_roots {
        if !root.exists() {
            continue;
        }
        for weapon_file in discover_weapons(root) {
            weapon_files.push((root.clone(), weapon_file));
        }
    }

    if weapon_files.is_empty() {
        return Ok(WeaponScanResult {
            weapons: vec![],
            errors: vec![],
            duplicate_keys: vec![],
            scan_time: started.elapsed().as_millis() as u64,
        });
    }

    let all_results: Vec<Result<Weapon, ScanError>> = weapon_files
        .into_par_iter()
        .enumerate()
        .map(|(index, (packages_root, weapon_file))| {
            let file_str = weapon_file.to_string_lossy().to_string();
            let id = format!("{}_{}", file_str, index);

            parse_weapon_file(&weapon_file, &packages_root, id, &source_directory).map_err(|e| {
                ScanError {
                    file: file_str,
                    error: e.to_string(),
                    severity: "error".to_string(),
                }
            })
        })
        .collect();

    let weapons: Vec<Weapon> = all_results
        .iter()
        .filter_map(|r| r.as_ref().ok().cloned())
        .collect();
    let errors: Vec<ScanError> = all_results
        .iter()
        .filter_map(|r| r.as_ref().err().cloned())
        .collect();

    Ok(WeaponScanResult {
        weapons,
        errors,
        duplicate_keys: vec![],
        scan_time: started.elapsed().as_millis() as u64,
    })
}
