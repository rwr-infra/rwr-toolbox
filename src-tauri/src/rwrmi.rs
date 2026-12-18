use anyhow::{anyhow, Result as AnyhowResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;

pub mod constants;
pub mod templates;
use constants::*;
use templates::*;

/// Mod installer config (read from config.json)
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct ModInstallerConfig {
    pub title: String,
    pub description: String,
    pub authors: Vec<String>,
    pub version: String,
    pub game_version: String,
}

/// File entry with path and size for selective installation
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct FileEntry {
    pub path: String,
    pub size: u64,
}

/// Output config (sent to webview)
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct OutputConfig {
    pub title: String,
    pub description: String,
    pub authors: Vec<String>,
    pub version: String,
    pub game_version: String,
    pub file_log_info: Vec<String>,
    pub file_path_list: Vec<String>,
    pub file_entries: Vec<FileEntry>,
    pub readme_content: String,
    pub changelog_content: String,
}

/// A subscribed Steam Workshop item presented on the RWRMI install page.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopModView {
    pub item_id: String,
    pub path: String,
    pub title: String,
    pub package_count: usize,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub updated_at: Option<u64>,
    pub kind: String,
    pub has_media: bool,
    /// Root-level RWRMI archive when the item ships one (`config.json` +
    /// `media/` zip produced by `bundle_mod`).
    pub archive: Option<String>,
}

/// Get output file name from config
fn get_output_file_name(folder_path: &str) -> AnyhowResult<String> {
    let base_folder = folder_path;
    let target_file_path = format!("{}/{}", base_folder, CONFIG_FILE);

    let file_content = fs::read_to_string(target_file_path)?;

    let config = serde_json::from_str::<ModInstallerConfig>(&file_content)
        .map_err(|e| anyhow!("Get mod config file error: {}", e))?;

    let output_file_name = format!(
        "[RWRMI][{}]{} v{}.zip",
        config.game_version, config.title, config.version
    );

    Ok(output_file_name)
}

/// Get backup path
fn get_backup_path() -> AnyhowResult<PathBuf> {
    let data_dir = dirs::data_dir().ok_or(anyhow!("Can't find data_dir"))?;
    let path = Path::new(&data_dir).join(format!("{}/{}", CACHE_FOLDER, BACKUP_FILE));
    Ok(path)
}

/// Write mod to zip file
fn write_zip(folder_path: &str, output_file_name: &str) -> AnyhowResult<()> {
    let base_folder = folder_path;
    let output_path = format!("{}/{}", base_folder, output_file_name);
    let path = std::path::Path::new(&output_path);
    let file = std::fs::File::create(path)?;

    let mut zip = zip::ZipWriter::new(file);

    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o775);

    let config_file_path = format!("{}/{}", base_folder, CONFIG_FILE);
    println!("adding file {:?}", config_file_path);
    zip.start_file(CONFIG_FILE, options)?;
    let config_content = fs::read(config_file_path)?;
    zip.write_all(&config_content)?;

    let readme_file_path = format!("{}/{}", base_folder, README_FILE);
    println!("adding file {:?}", readme_file_path);
    zip.start_file(README_FILE, options)?;
    let readme_content = fs::read(readme_file_path)?;
    zip.write_all(&readme_content)?;

    let changelog_file_path = format!("{}/{}", base_folder, CHANGELOG_FILE);
    println!("adding file {:?}", changelog_file_path);
    zip.start_file(CHANGELOG_FILE, options)?;
    let changelog_content = fs::read(changelog_file_path)?;
    zip.write_all(&changelog_content)?;

    // mod content
    let mod_file_path = format!("{}/{}", base_folder, MOD_FOLDER);
    let walkdir = WalkDir::new(mod_file_path);
    let it = walkdir.into_iter();

    let it = it.filter_map(|e| e.ok());

    let mut buffer = Vec::new();

    for entry in it {
        let path = entry.path();
        let path_str = path.to_str().unwrap();
        let clipped_path = path_str.replace(base_folder, "");
        let name = Path::new(&clipped_path);

        println!("it name {:?}", name);

        if path.is_file() {
            println!("adding file {:?}", path);
            zip.start_file_from_path(name, options)?;
            let mut f = File::open(path)?;

            f.read_to_end(&mut buffer)?;
            zip.write_all(&buffer)?;
            buffer.clear();
        } else if !name.as_os_str().is_empty() {
            println!("adding dir {:?}", path);
            zip.add_directory_from_path(name, options)?;
        }
    }

    zip.finish()?;

    Ok(())
}

/// Read zip file and extract mod info
fn read_zip(path: &str) -> AnyhowResult<String> {
    let file = File::open(path)?;
    let reader = BufReader::new(file);

    let mut archive = zip::ZipArchive::new(reader)?;
    let mut installer_config_str = String::new();
    let mut file_log_info: Vec<String> = Vec::new();
    let mut file_path_list: Vec<String> = Vec::new();
    let mut file_entries: Vec<FileEntry> = Vec::new();

    let mut readme_content = String::new();
    let mut changelog_content = String::new();

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let outpath = match file.enclosed_name() {
            Some(path) => path,
            None => {
                println!("Entry {} has a suspicious path", i);
                continue;
            }
        };

        if (*file.name()).ends_with('/') {
            // Skip directories
            continue;
        }

        let outpath_name = outpath.display().to_string();

        println!(
            "Entry {} is a file with name \"{}\" ({} bytes)",
            i,
            outpath_name,
            file.size()
        );

        match &outpath_name as &str {
            CONFIG_FILE => {
                let mut config_content = String::new();
                file.read_to_string(&mut config_content)?;
                println!("Config file content: {}", config_content);
                installer_config_str = config_content;
            }
            README_FILE => {
                println!("match README");
                file.read_to_string(&mut readme_content)?;
            }
            CHANGELOG_FILE => {
                println!("match CHANGELOG");
                file.read_to_string(&mut changelog_content)?;
            }
            _ => {
                let info_str = format!("{}({} bytes)", outpath_name, file.size());
                file_path_list.push(outpath_name.clone());
                file_log_info.push(info_str);
                file_entries.push(FileEntry {
                    path: outpath_name,
                    size: file.size(),
                });
            }
        }
    }

    let installer_config = serde_json::from_str::<ModInstallerConfig>(&installer_config_str)?;

    let output_struct = OutputConfig {
        title: installer_config.title,
        description: installer_config.description,
        authors: installer_config.authors,
        version: installer_config.version,
        game_version: installer_config.game_version,
        file_log_info,
        file_path_list,
        file_entries,
        readme_content,
        changelog_content,
    };

    let output_string = serde_json::to_string(&output_struct)?;

    Ok(output_string)
}

/// Extract zip file to target path.
/// If `selected_files` is provided, only extracts files whose path is in the list.
fn extract_zip(
    path: &str,
    target_path: &str,
    selected_files: Option<Vec<String>>,
) -> AnyhowResult<()> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    let selected_set: Option<std::collections::HashSet<String>> =
        selected_files.map(|v| v.into_iter().collect());

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let file_name = file.name().to_owned();

        // Skip directory entries in zip - we'll create them as needed for files.
        if file_name.ends_with('/') {
            continue;
        }

        // Check if file is selected (when filtering is enabled).
        if let Some(ref set) = selected_set {
            if !set.contains(&file_name) {
                continue;
            }
        }

        // Skip metadata files.
        let file_path = Path::new(&file_name);
        if let Some(name) = file_path.file_name().and_then(|n| n.to_str()) {
            if name == README_FILE || name == CONFIG_FILE || name == CHANGELOG_FILE {
                continue;
            }
        }

        let outpath = Path::new(target_path).join(&file_name);

        if let Some(p) = outpath.parent() {
            if !p.exists() {
                fs::create_dir_all(p)?;
            }
        }

        let mut outfile = fs::File::create(&outpath)?;
        io::copy(&mut file, &mut outfile)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if let Some(mode) = file.unix_mode() {
                fs::set_permissions(&outpath, fs::Permissions::from_mode(mode))?;
            }
        }
    }

    Ok(())
}

/// Create backup of original files
fn backup(_mod_path: &str, file_path_list: Vec<String>, target_path: &str) -> AnyhowResult<String> {
    // Step1: extract effect file
    let app_cache_dir = dirs::cache_dir().unwrap();
    let _prefix_path = Path::new(app_cache_dir.as_path());
    let prefix_path = _prefix_path.join(CACHE_FOLDER);

    let precheck_path = prefix_path.join(MOD_FOLDER);

    // Remove old backup
    if precheck_path.exists() {
        fs::remove_dir_all(precheck_path)?;
    }

    for file in file_path_list {
        let p = Path::new(target_path);
        println!("in zip file path: {:?}", file);
        let source_path = p.join(format!("./{}", file.clone()));

        if let Some(_file_name) = source_path.file_name() {
            println!("full_path: {:?}", source_path);
            println!("path exists: {:?}", source_path.exists());

            if source_path.exists() {
                // Copy file to temp Folder
                let target_path = prefix_path.join(Path::new(&file));

                let parent_folder_path = target_path
                    .parent()
                    .ok_or(anyhow!("Can't find parent folder"))?;
                fs::create_dir_all(parent_folder_path)?;
                fs::copy(source_path, target_path)?;
            }
        }
    }

    // Step2: write "backup.zip"
    let path = get_backup_path()?;
    let output_path = String::from(path.to_str().unwrap());
    println!("output_path: {}", output_path);

    fs::create_dir_all(path.parent().unwrap())?;
    let file = fs::File::create(path)?;

    let mut zip = zip::ZipWriter::new(file);

    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o775);

    let walkdir = WalkDir::new(prefix_path.clone());
    let it = walkdir.into_iter();

    let it = it.filter_map(|e| e.ok());

    let mut buffer = Vec::new();

    // Loop info, write zip
    for entry in it {
        let path = entry.path();
        let path_str = path.to_str().unwrap();
        let c_prefix_path = prefix_path.clone();
        let clipped_path = path_str.replace(c_prefix_path.to_str().unwrap(), "");
        let name = Path::new(&clipped_path);

        if path.is_file() {
            zip.start_file_from_path(name, options)?;
            let mut f = File::open(path)?;

            f.read_to_end(&mut buffer)?;
            zip.write_all(&buffer)?;
            buffer.clear();
        } else if !name.as_os_str().is_empty() {
            zip.add_directory_from_path(name, options)?;
        }
    }

    zip.finish()?;

    Ok(output_path.to_string())
}

/// Generate default config files
fn generate_default_file(path: &str, content: &str) -> AnyhowResult<String> {
    let target_path = Path::new(path);

    if target_path.exists() {
        return Ok(String::from("已存在文件, 无需创建"));
    }

    fs::write(target_path, content)?;

    Ok(String::from("已创建文件"))
}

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
        let media_dir = item.path.join("media");
        let has_media = media_dir.is_dir();
        let archive = item
            .archive
            .as_ref()
            .map(|path| path.to_string_lossy().into_owned());

        // A pure REXT item without `media/` is served by the REXT page.
        if item.kind_hint == crate::steam_library::WorkshopItemKind::Rext && !has_media {
            continue;
        }
        // Nothing installable and nothing to show: drop the row entirely.
        if !has_media && archive.is_none() {
            continue;
        }

        // Only directories carrying `package_config.xml` are packages; stray
        // notes and loose files next to them are not offered (see
        // `steam_library::rwr_package_names`).
        let packages = crate::steam_library::rwr_package_names(&media_dir);
        let mut package_count = packages.len();
        let title = packages
            .into_iter()
            .next()
            .unwrap_or_else(|| item.item_id.clone());
        // A zip-only item is a single package; keep the badge honest.
        if package_count == 0 && archive.is_some() {
            package_count = 1;
        }

        let kind = match item.kind_hint {
            crate::steam_library::WorkshopItemKind::Rext => "rext",
            crate::steam_library::WorkshopItemKind::Rwrmi => "rwrmi",
            crate::steam_library::WorkshopItemKind::Other => "other",
        };

        views.push(WorkshopModView {
            item_id: item.item_id.clone(),
            path: item.path.to_string_lossy().into_owned(),
            title,
            package_count,
            size_bytes: item.size_bytes,
            modified_ms: item.modified_ms,
            updated_at: updated_times.get(&item.item_id).copied(),
            kind: kind.to_string(),
            has_media,
            archive,
        });
    }

    Ok(views)
}

/// Every regular file of every installable package, as a path relative to the
/// game directory (`media/packages/x/foo.rwmod`).
///
/// Only directories under `media/packages` that carry `package_config.xml` are
/// real RWR packages (`steam_library::rwr_package_names`); everything else an
/// item may carry — screenshots, spreadsheets, a stray `FOV` folder — stays
/// where it is. Symlinks are skipped and any entry whose relative path is not
/// a plain sequence of names is rejected, so a crafted item cannot escape the
/// target directory.
fn collect_media_files(item_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let media = item_dir.join("media");
    if !media.is_dir() {
        return Err("rwrmi.no_media".to_string());
    }
    let packages = crate::steam_library::rwr_package_names(&media);
    if packages.is_empty() {
        return Err("rwrmi.no_package".to_string());
    }

    let mut files: Vec<PathBuf> = Vec::new();
    for package in packages {
        let package_dir = media.join("packages").join(&package);
        for entry in WalkDir::new(&package_dir).follow_links(false) {
            let entry = entry.map_err(|error| error.to_string())?;
            if !entry.file_type().is_file() {
                continue;
            }
            let relative = entry
                .path()
                .strip_prefix(item_dir)
                .map_err(|error| error.to_string())?;
            let mut safe = PathBuf::new();
            for component in relative.components() {
                match component {
                    std::path::Component::Normal(name) => safe.push(name),
                    _ => return Err("rwrmi.unsafe_path".to_string()),
                }
            }
            files.push(safe);
        }
    }
    files.sort();
    Ok(files)
}

/// Tauri command: copy a Workshop item's `media/` into the game directory.
///
/// Files that already exist are backed up first through the same cache zip the
/// zip installer uses, so a Workshop install is as reversible as a packaged
/// one.
#[tauri::command]
pub fn rwrmi_install_workshop_item(
    item_path: String,
    target_path: String,
) -> Result<String, String> {
    let item_dir = Path::new(&item_path);
    if !item_dir.is_dir() {
        return Err("rwrmi.no_media".to_string());
    }
    if !target_path.trim().is_empty() && !Path::new(&target_path).is_dir() {
        return Err("rwrmi.target_missing".to_string());
    }

    // A zip-only item installs through the same extractor the manual
    // "install from file" flow uses, so `config.json` and the `media/` tree
    // land exactly as a hand-picked package would.
    if let Some(archive) = crate::steam_library::root_rwr_archive_pub(item_dir) {
        let archive = archive.to_string_lossy().into_owned();
        extract_zip(&archive, &target_path, None).map_err(|error| error.to_string())?;
        return Ok(Path::new(&target_path)
            .join("media")
            .to_string_lossy()
            .into_owned());
    }

    let files = collect_media_files(item_dir)?;

    let existing: Vec<String> = files
        .iter()
        .filter(|relative| Path::new(&target_path).join(relative).is_file())
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .collect();
    if !existing.is_empty() {
        backup(&item_path, existing, &target_path).map_err(|error| error.to_string())?;
    }

    for relative in &files {
        let destination = Path::new(&target_path).join(relative);
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        fs::copy(item_dir.join(relative), &destination).map_err(|error| error.to_string())?;
    }

    Ok(Path::new(&target_path)
        .join("media")
        .to_string_lossy()
        .into_owned())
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

/// Compute MD5 hash of a file (streaming, low memory usage).
fn compute_file_md5(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;

    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = md5::Context::new();
    let mut buffer = [0u8; 64 * 1024];

    loop {
        let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hasher.consume(&buffer[..count]);
    }

    Ok(format!("{:x}", hasher.compute()))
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rwr-rwrmi-workshop-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn workshop_scan_lists_rwrmi_items() {
        let root = temp_root("scan");
        let lib = root.join("lib");
        let game = lib.join("steamapps").join("common").join("Game");
        fs::create_dir_all(&game).unwrap();
        let item = lib
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join(crate::steam_library::RWR_APP_ID)
            .join("1001");
        let package = item.join("media").join("packages").join("Alpha");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package_config.xml"), b"<package/>").unwrap();

        let views = rwrmi_scan_workshop(game.to_string_lossy().into_owned(), None).unwrap();
        let row = views
            .iter()
            .find(|view| view.item_id == "1001")
            .expect("workshop item 1001 should be listed");
        assert_eq!(row.kind, "rwrmi");
        assert_eq!(row.package_count, 1);
        assert_eq!(row.title, "Alpha");
        assert!(row.has_media);
        assert_eq!(row.path, item.to_string_lossy());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_copies_media_only() {
        let root = temp_root("install");
        let item = root.join("item").join("1001");
        let package = item.join("media").join("packages").join("Alpha");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package_config.xml"), b"<package/>").unwrap();
        fs::write(package.join("a.rwmod"), b"mod").unwrap();
        fs::write(item.join("screenshot.jpg"), b"png").unwrap();
        // A sibling folder that is not a package must not be copied.
        fs::create_dir_all(item.join("media").join("notes")).unwrap();
        fs::write(item.join("media").join("notes").join("n.txt"), b"n").unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let media = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();

        assert_eq!(media, target.join("media").to_string_lossy());
        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("a.rwmod")
            .is_file());
        // Only real packages are copied: no item-root files and no loose
        // folders that sit next to `media/packages`.
        assert!(!target.join("screenshot.jpg").exists());
        assert!(!target.join("media").join("notes").exists());
        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("package_config.xml")
            .is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_media_without_package() {
        let root = temp_root("no-package");
        let item = root.join("item");
        fs::create_dir_all(item.join("media").join("notes")).unwrap();
        fs::write(item.join("media").join("notes").join("n.txt"), b"n").unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.no_package".to_string()));
        assert!(!target.join("media").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_item_without_media() {
        let root = temp_root("no-media");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.no_media".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_missing_target() {
        let root = temp_root("no-target");
        let item = root.join("item");
        fs::create_dir_all(item.join("media")).unwrap();
        fs::write(item.join("media").join("x.dat"), b"x").unwrap();

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            root.join("missing").to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.target_missing".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_scan_rejects_layout_without_steam() {
        let root = temp_root("no-steam");
        let game = root.join("PlainGame");
        fs::create_dir_all(&game).unwrap();

        let result = rwrmi_scan_workshop(game.to_string_lossy().into_owned(), None);
        assert_eq!(result, Err("rwrmi.no_workshop".to_string()));

        let _ = fs::remove_dir_all(&root);
    }
}
