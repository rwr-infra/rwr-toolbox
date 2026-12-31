use std::path::Path;

mod archive;
mod backup;
mod bundle;
mod config;
pub mod constants;
mod extract;
mod models;
pub mod templates;
mod workshop;

use archive::compute_file_md5;
use backup::{backup, get_backup_path};
use bundle::{read_zip, write_zip};
use config::{generate_default_file, get_output_file_name};
use constants::*;
use extract::extract_zip;
use templates::*;
use workshop::install_workshop_item_at;

pub use models::*;

/// Tauri command: Bundle mod folder into zip
#[tauri::command]
pub fn bundle_mod(path: String) -> Result<String, String> {
    let output_file_name = get_output_file_name(&path).map_err(|e| e.to_string())?;

    let res = write_zip(&path, &output_file_name);
    match res {
        Ok(_) => Ok(output_file_name),
        Err(e) => Err(e.to_string()),
    }
}

/// Tauri command: Generate default mod config files
#[tauri::command]
pub fn generate_mod_config(path: String) -> Result<String, String> {
    let res_str = String::from(&path);

    let target_file = format!("{}/{}", path, CONFIG_FILE);
    if let Err(e) = generate_default_file(&target_file, TEMPLATE_CONFIG_JSON) {
        return Err(e.to_string());
    }

    let target_file = format!("{}/{}", path, README_FILE);
    if let Err(e) = generate_default_file(&target_file, TEMPLATE_README_MD) {
        return Err(e.to_string());
    }

    let target_file = format!("{}/{}", path, CHANGELOG_FILE);
    if let Err(e) = generate_default_file(&target_file, TEMPLATE_CHANGELOG_MD) {
        return Err(e.to_string());
    }

    Ok(res_str)
}

/// Tauri command: Read mod info from zip
#[tauri::command]
pub fn read_info(path: String) -> Result<String, String> {
    let res = read_zip(&path);
    match res {
        Ok(s) => Ok(s),
        Err(e) => Err(e.to_string()),
    }
}

/// Tauri command: Create backup
#[tauri::command]
pub fn make_backup(
    mod_path: String,
    file_list: Vec<String>,
    target_path: String,
) -> Result<String, String> {
    println!("mod_path: {}", mod_path);
    println!("target_path: {}", target_path);

    let res = backup(&mod_path, file_list, &target_path);

    match res {
        Ok(s) => Ok(s),
        Err(e) => Err(e.to_string()),
    }
}

/// Tauri command: Recover backup
#[tauri::command]
pub fn recover_backup(path: String) -> Result<(), String> {
    let backup_path = get_backup_path().unwrap();
    let backup_path = String::from(backup_path.to_str().unwrap());
    let res = extract_zip(&backup_path, &path, None);
    match res {
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Tauri command: Install mod
#[tauri::command]
pub fn install_mod(
    path: String,
    target_path: String,
    selected_files: Option<Vec<String>>,
) -> Result<(), String> {
    let res = extract_zip(&path, &target_path, selected_files);
    match res {
        Ok(_) => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Tauri command: Scan subscribed Steam Workshop items for the RWRMI installer.
#[tauri::command]
pub fn rwrmi_scan_workshop(
    game_dir: String,
    disabled_items: Option<Vec<String>>,
) -> Result<Vec<WorkshopModView>, String> {
    let libraries = crate::steam_library::game_library_roots(Path::new(&game_dir));
    if libraries.is_empty() {
        return Err("rwrmi.no_workshop".to_string());
    }

    let mut updated_times: std::collections::HashMap<String, u64> =
        std::collections::HashMap::new();
    for library in &libraries {
        for (item_id, updated_at) in crate::steam_library::workshop_item_updated_times(
            library,
            crate::steam_library::RWR_APP_ID,
        ) {
            updated_times.entry(item_id).or_insert(updated_at);
        }
    }

    let items =
        crate::steam_library::scan_workshop_items(&libraries, crate::steam_library::RWR_APP_ID);
    let disabled = disabled_items.unwrap_or_default();
    let mut views = Vec::with_capacity(items.len());

    for item in items {
        // Items the user removed from the toolbox stay untouched on disk but
        // are no longer listed (settings `disabledWorkshopItems`).
        if disabled.iter().any(|id| id == &item.item_id) {
            continue;
        }
        // RWRMI lists only items that ship one installable archive in this
        // toolbox's format; a bare `media/` tree is somebody's working copy and
        // stays out of the installer entirely.
        let Some(archive) = item
            .archive
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned())
        else {
            continue;
        };
        let title = Path::new(&archive)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| item.item_id.clone());

        views.push(WorkshopModView {
            item_id: item.item_id.clone(),
            path: item.path.to_string_lossy().into_owned(),
            title,
            package_count: 1,
            size_bytes: item.size_bytes,
            modified_ms: item.modified_ms,
            updated_at: updated_times.get(&item.item_id).copied(),
            kind: "rwrmi".to_string(),
            archive,
        });
    }

    Ok(views)
}

/// Tauri command: extract a Workshop item's package archive into the game dir.
#[tauri::command]
pub fn rwrmi_install_workshop_item(
    item_dir: String,
    target_path: String,
) -> Result<String, String> {
    install_workshop_item_at(Path::new(&item_dir), &target_path, None)
}

/// Tauri command: reveal one Workshop item folder in the file manager.
#[tauri::command]
pub fn rwrmi_open_workshop_item(app: tauri::AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    if !Path::new(&path).is_dir() {
        return Err("rwrmi.item_missing".to_string());
    }
    app.opener()
        .open_path(path, None::<String>)
        .map_err(|error| error.to_string())
}

/// Archive a mod zip file to the specified archive directory.
/// Returns the path of the archived file.
/// If a file with the same name and identical content already exists, skips copying.
/// If a file with the same name but different content exists, renames with a timestamp.
#[tauri::command]
pub fn archive_mod(path: String, archive_dir: String) -> Result<String, String> {
    let src = std::path::Path::new(&path);
    if !src.exists() || !src.is_file() {
        return Err("Source file does not exist".to_string());
    }

    let file_name = src
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or("Invalid source file name")?;

    let archive_path = std::path::Path::new(&archive_dir);
    if !archive_path.exists() {
        std::fs::create_dir_all(archive_path).map_err(|e| e.to_string())?;
    }

    let dest = archive_path.join(file_name);

    // If the exact file name already exists, compare MD5 to decide whether to skip or rename.
    if dest.exists() {
        let src_md5 = compute_file_md5(src)?;
        let dest_md5 = compute_file_md5(&dest)?;

        if src_md5 == dest_md5 {
            // Identical content: skip copying and return the existing path.
            return Ok(dest.to_string_lossy().to_string());
        }

        // Same name but different content: rename with timestamp to preserve both versions.
        let stem = std::path::Path::new(file_name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("mod");
        let ext = std::path::Path::new(file_name)
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("zip");
        let timestamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let renamed_dest = archive_path.join(format!("{}_{}.{}", stem, timestamp, ext));
        std::fs::copy(src, &renamed_dest).map_err(|e| e.to_string())?;
        return Ok(renamed_dest.to_string_lossy().to_string());
    }

    // No collision: copy directly.
    std::fs::copy(src, &dest).map_err(|e| e.to_string())?;
    Ok(dest.to_string_lossy().to_string())
}

/// List all mod zip files in the archive directory.
/// Returns a list of absolute file paths.
#[tauri::command]
pub fn list_mod_archives(archive_dir: String) -> Result<Vec<String>, String> {
    let path = std::path::Path::new(&archive_dir);
    if !path.exists() || !path.is_dir() {
        return Ok(vec![]);
    }

    let mut results = Vec::new();
    match std::fs::read_dir(path) {
        Ok(entries) => {
            for entry in entries.filter_map(|e| e.ok()) {
                let p = entry.path();
                if p.is_file() {
                    if let Some(ext) = p.extension() {
                        if ext.eq_ignore_ascii_case("zip") {
                            results.push(p.to_string_lossy().to_string());
                        }
                    }
                }
            }
        }
        Err(e) => return Err(e.to_string()),
    }

    // Sort by file name for stable ordering
    results.sort();
    Ok(results)
}

/// Delete a mod archive file by path.
#[tauri::command]
pub fn delete_mod_archive(path: String) -> Result<(), String> {
    let p = std::path::Path::new(&path);
    if p.exists() && p.is_file() {
        std::fs::remove_file(p).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Tauri command: open the configured RWRMI mod archive directory in the file manager.
#[tauri::command]
pub fn rwrmi_open_archive_dir(app: tauri::AppHandle, path: String) -> Result<(), String> {
    use tauri_plugin_opener::OpenerExt;
    let native = crate::utils::native_separators(Path::new(&path));
    if !native.is_dir() {
        return Err("rwrmi.archive_dir_missing".to_string());
    }
    app.opener()
        .open_path(native.to_string_lossy().to_string(), None::<String>)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests;
