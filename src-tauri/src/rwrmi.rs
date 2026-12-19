use anyhow::{anyhow, Result as AnyhowResult};
use serde::{Deserialize, Serialize};
use std::fs;
use std::fs::File;
use std::io::{self, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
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
    /// The item's installable archive (`config.json` + `media/` zip produced
    /// by `bundle_mod`). Always present in the list.
    pub archive: String,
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
        let name = file.name().to_owned();
        let outpath = match safe_entry_path(&name, file.enclosed_name()) {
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

        let outpath_name = selection_key(&outpath);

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

/// Return the normalized target path of one archive entry, rejecting
/// traversal (`..`), absolute paths and Windows prefixes.
///
/// `enclosed_name()` normalizes `a/../b` to `b`, so an archive can still name
/// the same file through two different raw strings. Rejecting `..` keeps the
/// backup filter (`extractable_paths`) and the extractor (`extract_zip`) in
/// agreement about what will be written.
fn safe_entry_path(name: &str, enclosed: Option<PathBuf>) -> Option<PathBuf> {
    let raw = Path::new(name);
    if raw.components().any(|part| {
        matches!(
            part,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    enclosed
}

/// Stable slash-joined key for comparing archive entry paths with selection
/// strings across platforms. This is for comparisons only, never for
/// filesystem paths: on Unix a literal backslash in a filename must not turn
/// into a leading slash.
fn selection_key(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

fn is_safe_relative_path(path: &Path) -> bool {
    !path.is_absolute()
        && !path.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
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
        let raw_name = file.name().to_owned();

        // Skip directory entries in zip - we'll create them as needed for files.
        if raw_name.ends_with('/') {
            continue;
        }

        // Reject entries that escape the target directory: absolute paths,
        // Windows prefixes and `..` traversal (zip slip). `enclosed_name()`
        // normalizes `a/../b` to `b`, so reject `..` on the raw name before
        // accepting the normalized path.
        let Some(enclosed) = safe_entry_path(&raw_name, file.enclosed_name()) else {
            continue;
        };
        let file_name = selection_key(&enclosed);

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

        let outpath = Path::new(target_path).join(&enclosed);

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

/// Create a backup of the target files a new install would overwrite, using
/// the user's cache/data dirs.
fn backup(_mod_path: &str, file_path_list: Vec<String>, target_path: &str) -> AnyhowResult<String> {
    let cache_dir = dirs::cache_dir().ok_or(anyhow!("Can't find cache_dir"))?;
    let prefix_path = cache_dir.join(CACHE_FOLDER);
    let backup_file = get_backup_path()?;
    backup_to(&prefix_path, &backup_file, file_path_list, target_path)
}

/// Copy the existing files in `file_path_list` from `target_path` into
/// `prefix_path` and zip them at `backup_file`, so `recover_backup` can undo
/// the overwrite. The roots are passed in so tests can run in a temp dir.
fn backup_to(
    prefix_path: &Path,
    backup_file: &Path,
    file_path_list: Vec<String>,
    target_path: &str,
) -> AnyhowResult<String> {
    // Step1: extract effect file

    let precheck_path = prefix_path.join(MOD_FOLDER);

    // Remove old backup
    if precheck_path.exists() {
        fs::remove_dir_all(precheck_path)?;
    }

    for file in file_path_list {
        let p = Path::new(target_path);
        let relative = Path::new(&file);
        if !is_safe_relative_path(relative) {
            continue;
        }
        println!("in zip file path: {:?}", file);
        let source_path = p.join(relative);
        println!("full_path: {:?}", source_path);
        println!("path exists: {:?}", source_path.exists());

        if source_path.is_file() {
            // Copy file to the backup prefix; both source and destination use
            // the same validated relative path identity.
            let destination = prefix_path.join(relative);
            let parent_folder_path = destination
                .parent()
                .ok_or(anyhow!("Can't find parent folder"))?;
            fs::create_dir_all(parent_folder_path)?;
            fs::copy(source_path, destination)?;
        }
    }

    // Step2: write "backup.zip"
    let path = backup_file;
    let output_path = String::from(path.to_str().unwrap());
    println!("output_path: {}", output_path);

    fs::create_dir_all(path.parent().unwrap())?;
    let file = fs::File::create(path)?;

    let mut zip = zip::ZipWriter::new(file);

    let options = SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .unix_permissions(0o775);

    let walkdir = WalkDir::new(prefix_path);
    let it = walkdir.into_iter();

    let it = it.filter_map(|e| e.ok());

    let mut buffer = Vec::new();

    // Loop info, write zip
    for entry in it {
        let path = entry.path();
        let path_str = path.to_str().unwrap();
        let clipped_path = path_str.replace(prefix_path.to_str().unwrap(), "");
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

/// The file paths `extract_zip` would write for an archive: non-directory
/// entries except the bundle metadata files (README / CONFIG / CHANGELOG).
fn extractable_paths(path: &str) -> AnyhowResult<Vec<String>> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();
        if raw_name.ends_with('/') {
            continue;
        }
        // Reuse the extractor's path rule: normalized, and `..` entries are
        // rejected so the backup set matches exactly what extract_zip writes.
        let Some(enclosed) = safe_entry_path(&raw_name, entry.enclosed_name()) else {
            continue;
        };
        let file_name = enclosed
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if file_name == README_FILE || file_name == CONFIG_FILE || file_name == CHANGELOG_FILE {
            continue;
        }
        out.push(selection_key(&enclosed));
    }
    Ok(out)
}

/// Tauri command: extract a Workshop item's package archive into the game dir.
#[tauri::command]
pub fn rwrmi_install_workshop_item(
    item_dir: String,
    target_path: String,
) -> Result<String, String> {
    install_workshop_item_at(Path::new(&item_dir), &target_path, None)
}

static NEXT_ARCHIVE_SNAPSHOT: AtomicU64 = AtomicU64::new(0);

/// A private copy of an archive used for both backup enumeration and
/// extraction, so a concurrent change to the Workshop file cannot make the
/// backup set differ from what is extracted.
struct ArchiveSnapshot {
    path: PathBuf,
}

impl Drop for ArchiveSnapshot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn snapshot_archive(archive: &Path) -> AnyhowResult<ArchiveSnapshot> {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "rwr-toolbox-rwrmi-{}-{}.zip",
        std::process::id(),
        NEXT_ARCHIVE_SNAPSHOT.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(error) = fs::copy(archive, &path) {
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(ArchiveSnapshot { path })
}

/// Back up the files an item's archive would overwrite, then extract it.
///
/// `backup_roots` lets tests point the backup at a temp directory; the command
/// passes `None` to use the user's cache/data dirs.
fn install_workshop_item_at(
    item_path: &Path,
    target_path: &str,
    backup_roots: Option<(&Path, &Path)>,
) -> Result<String, String> {
    if !item_path.is_dir() {
        return Err("rwrmi.item_missing".to_string());
    }
    if !Path::new(target_path).is_dir() {
        return Err("rwrmi.target_missing".to_string());
    }

    // The item must ship one installable archive; an unpacked `media/` tree is
    // not an installer source any more (see `scan_workshop_items`).
    let Some(archive) = crate::steam_library::root_rwr_archive_pub(item_path) else {
        return Err("rwrmi.no_archive".to_string());
    };
    let snapshot = snapshot_archive(&archive).map_err(|error| error.to_string())?;
    let archive = snapshot.path.to_string_lossy().into_owned();

    // Back up the files this install would overwrite first, so a bad install
    // stays rollbackable (`recover_backup` restores the backup zip). The old
    // `media/` copy path did the same before the archive-only switch.
    let existing: Vec<String> = extractable_paths(&archive)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|relative| {
            let path = Path::new(relative);
            is_safe_relative_path(path) && Path::new(target_path).join(path).is_file()
        })
        .collect();
    if !existing.is_empty() {
        let result = match backup_roots {
            Some((prefix_path, backup_file)) => {
                backup_to(prefix_path, backup_file, existing, target_path)
            }
            None => backup(&archive, existing, target_path),
        };
        result.map_err(|error| error.to_string())?;
    }

    extract_zip(&archive, target_path, None).map_err(|error| error.to_string())?;
    Ok(Path::new(target_path)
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

    /// Writes an RWRMI package archive the way `bundle_mod` produces one:
    /// `config.json` at the archive root plus a `media/` tree.
    fn write_archive(path: &Path) {
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("config.json", options).unwrap();
        std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
        writer
            .start_file("media/packages/Alpha/package_config.xml", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"<package/>").unwrap();
        writer
            .start_file("media/packages/Alpha/a.rwmod", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"mod").unwrap();
        writer.finish().unwrap();
    }

    fn workshop_item(lib: &Path, id: &str) -> PathBuf {
        lib.join("steamapps")
            .join("workshop")
            .join("content")
            .join(crate::steam_library::RWR_APP_ID)
            .join(id)
    }

    #[test]
    fn workshop_scan_lists_only_items_with_an_archive() {
        let root = temp_root("scan");
        let lib = root.join("lib");
        let game = lib.join("steamapps").join("common").join("Game");
        fs::create_dir_all(&game).unwrap();

        // 1001 ships the archive; 1002 only carries an unpacked `media/` tree.
        let zipped = workshop_item(&lib, "1001");
        fs::create_dir_all(&zipped).unwrap();
        write_archive(&zipped.join("Alpha-1.0.0.zip"));
        let unpacked = workshop_item(&lib, "1002");
        let package = unpacked.join("media").join("packages").join("Beta");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package_config.xml"), b"<package/>").unwrap();

        let views = rwrmi_scan_workshop(game.to_string_lossy().into_owned(), None).unwrap();

        assert_eq!(views.len(), 1, "only the archived item is installable");
        let row = &views[0];
        assert_eq!(row.item_id, "1001");
        assert_eq!(row.kind, "rwrmi");
        assert_eq!(row.package_count, 1);
        assert_eq!(row.title, "Alpha-1.0.0");
        assert_eq!(row.path, zipped.to_string_lossy());
        assert_eq!(Path::new(&row.archive), zipped.join("Alpha-1.0.0.zip"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_extracts_the_archive() {
        let root = temp_root("install");
        let item = root.join("item").join("1001");
        fs::create_dir_all(&item).unwrap();
        write_archive(&item.join("Alpha-1.0.0.zip"));
        // Files beside the archive must not be copied.
        fs::write(item.join("screenshot.jpg"), b"png").unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let media = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();

        assert_eq!(media, target.join("media").to_string_lossy());
        // `config.json` is bundle metadata and never lands in the game dir.
        assert!(!target.join("config.json").exists());
        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("a.rwmod")
            .is_file());
        assert!(!target.join("screenshot.jpg").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_skips_archives_entries_that_escape_the_target() {
        let root = temp_root("zip-slip");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        let archive = item.join("Alpha-1.0.0.zip");
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("config.json", options).unwrap();
        std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
        writer.start_file("../escaped.txt", options).unwrap();
        std::io::Write::write_all(&mut writer, b"pwned").unwrap();
        writer
            .start_file("media/packages/Alpha/a.rwmod", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"mod").unwrap();
        writer.finish().unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let media = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        )
        .unwrap();

        assert_eq!(media, target.join("media").to_string_lossy());
        // A `..` entry must not be extracted outside the target directory.
        assert!(!root.join("escaped.txt").exists());
        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("a.rwmod")
            .is_file());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_skips_dotdot_entry_that_resolves_to_an_install_path() {
        let root = temp_root("dotdot-overwrite");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        let archive = item.join("Alpha-1.0.0.zip");
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("config.json", options).unwrap();
        std::io::Write::write_all(&mut writer, b"{\"name\":\"Alpha\"}").unwrap();
        // `media/new/../packages/Alpha/a.rwmod` normalizes to an installed
        // path; accepting it would overwrite without backing up `a.rwmod`.
        writer
            .start_file("media/new/../packages/Alpha/a.rwmod", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"replacement").unwrap();
        writer.finish().unwrap();
        let target = root.join("game");
        let package = target.join("media").join("packages").join("Alpha");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("a.rwmod"), b"old").unwrap();
        let prefix = root.join("cache");
        let backup_file = root.join("backup.zip");

        install_workshop_item_at(
            &item,
            &target.to_string_lossy(),
            Some((prefix.as_path(), backup_file.as_path())),
        )
        .unwrap();

        assert_eq!(
            fs::read(package.join("a.rwmod")).unwrap(),
            b"old",
            "a `..` entry must not overwrite an installed file"
        );
        assert!(
            !backup_file.exists(),
            "nothing was extracted, so no backup is needed"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn extract_zip_selection_uses_the_read_zip_path_key() {
        let root = temp_root("selection");
        let archive = root.join("Alpha-1.0.0.zip");
        let file = fs::File::create(&archive).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer
            .start_file("media/packages/Alpha/a.rwmod", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"a").unwrap();
        writer
            .start_file("media/packages/Alpha/b.rwmod", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"b").unwrap();
        writer.finish().unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        extract_zip(
            &archive.to_string_lossy(),
            &target.to_string_lossy(),
            Some(vec!["media/packages/Alpha/a.rwmod".to_string()]),
        )
        .unwrap();

        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("a.rwmod")
            .is_file());
        assert!(!target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("b.rwmod")
            .exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn selection_key_preserves_a_literal_backslash_filename() {
        // On Unix `\tmp\victim` is one relative filename, not `/tmp/victim`.
        let path = Path::new("\\tmp\\victim");
        let key = selection_key(path);
        assert_eq!(key, "\\tmp\\victim");
        assert!(is_safe_relative_path(Path::new(&key)));
    }

    #[test]
    fn backup_to_rejects_absolute_paths() {
        let root = temp_root("backup-abs");
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();
        let external = root.join("victim.txt");
        fs::write(&external, b"outside").unwrap();
        let prefix = root.join("cache");
        let backup_file = root.join("backup.zip");

        backup_to(
            &prefix,
            &backup_file,
            vec![external.to_string_lossy().into_owned()],
            &target.to_string_lossy(),
        )
        .unwrap();

        assert_eq!(fs::read(&external).unwrap(), b"outside");
        let file = fs::File::open(&backup_file).unwrap();
        let archive = zip::ZipArchive::new(file).unwrap();
        assert_eq!(archive.len(), 0, "no entry may escape the backup prefix");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_item_without_archive() {
        let root = temp_root("no-archive");
        let item = root.join("item");
        let package = item.join("media").join("packages").join("Alpha");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package_config.xml"), b"<package/>").unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.no_archive".to_string()));
        assert!(!target.join("media").exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_a_zip_without_config() {
        let root = temp_root("bad-zip");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        // A plain zip (fonts, item bundle) is not an RWRMI package.
        let file = fs::File::create(item.join("fonts.zip")).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file(
                "media/fonts/x.ttf",
                zip::write::SimpleFileOptions::default(),
            )
            .unwrap();
        std::io::Write::write_all(&mut writer, b"ttf").unwrap();
        writer.finish().unwrap();
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            target.to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.no_archive".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_rejects_missing_target() {
        let root = temp_root("no-target");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        write_archive(&item.join("Alpha-1.0.0.zip"));

        let result = rwrmi_install_workshop_item(
            item.to_string_lossy().into_owned(),
            root.join("missing").to_string_lossy().into_owned(),
        );
        assert_eq!(result, Err("rwrmi.target_missing".to_string()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_backs_up_overwritten_files() {
        let root = temp_root("backup");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        write_archive(&item.join("Alpha-1.0.0.zip"));
        let target = root.join("game");
        let package = target.join("media").join("packages").join("Alpha");
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("a.rwmod"), b"old").unwrap();
        let prefix = root.join("cache");
        let backup_file = root.join("backup.zip");

        install_workshop_item_at(
            &item,
            &target.to_string_lossy(),
            Some((prefix.as_path(), backup_file.as_path())),
        )
        .unwrap();

        // The install replaced the file...
        assert_eq!(
            fs::read(package.join("a.rwmod")).unwrap(),
            b"mod",
            "archive content wins"
        );
        // ...and the previous bytes are recoverable from the backup zip.
        let file = fs::File::open(&backup_file).unwrap();
        let mut archive = zip::ZipArchive::new(file).unwrap();
        let mut recovered = Vec::new();
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).unwrap();
            let name = entry.name().replace('\\', "/");
            let name = name.trim_start_matches('/');
            if name == "media/packages/Alpha/a.rwmod" {
                std::io::Read::read_to_end(&mut entry, &mut recovered).unwrap();
            }
        }
        assert_eq!(recovered, b"old", "backup holds the overwritten bytes");

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_install_without_existing_files_makes_no_backup() {
        let root = temp_root("fresh");
        let item = root.join("item");
        fs::create_dir_all(&item).unwrap();
        write_archive(&item.join("Alpha-1.0.0.zip"));
        let target = root.join("game");
        fs::create_dir_all(&target).unwrap();
        let prefix = root.join("cache");
        let backup_file = root.join("backup.zip");

        install_workshop_item_at(
            &item,
            &target.to_string_lossy(),
            Some((prefix.as_path(), backup_file.as_path())),
        )
        .unwrap();

        assert!(!backup_file.exists(), "nothing was overwritten");
        assert!(target
            .join("media")
            .join("packages")
            .join("Alpha")
            .join("a.rwmod")
            .is_file());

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
