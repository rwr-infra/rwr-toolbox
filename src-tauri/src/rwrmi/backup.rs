use anyhow::{anyhow, Result as AnyhowResult};
use std::fs;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;

use super::constants::{BACKUP_FILE, CACHE_FOLDER, MOD_FOLDER};
use super::extract::{is_safe_relative_path, validate_unique_destinations};

/// Get backup path
pub(super) fn get_backup_path() -> AnyhowResult<PathBuf> {
    let data_dir = dirs::data_dir().ok_or(anyhow!("Can't find data_dir"))?;
    let path = Path::new(&data_dir).join(format!("{}/{}", CACHE_FOLDER, BACKUP_FILE));
    Ok(path)
}

/// Create a backup of the target files a new install would overwrite, using
/// the user's cache/data dirs.
pub(super) fn backup(
    mod_path: &str,
    file_path_list: Vec<String>,
    target_path: &str,
) -> AnyhowResult<String> {
    if !mod_path.is_empty() && Path::new(mod_path).is_file() {
        let mut archive = zip::ZipArchive::new(File::open(mod_path)?)?;
        validate_unique_destinations(&mut archive)?;
    }
    let cache_dir = dirs::cache_dir().ok_or(anyhow!("Can't find cache_dir"))?;
    let prefix_path = cache_dir.join(CACHE_FOLDER);
    let backup_file = get_backup_path()?;
    backup_to(&prefix_path, &backup_file, file_path_list, target_path)
}

/// Copy the existing files in `file_path_list` from `target_path` into
/// `prefix_path` and zip them at `backup_file`, so `recover_backup` can undo
/// the overwrite. The roots are passed in so tests can run in a temp dir.
pub(super) fn backup_to(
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

    if prefix_path.exists() {
        let walkdir = WalkDir::new(prefix_path).max_open(10);
        let mut buffer = Vec::new();

        // Loop info, write zip
        for item in walkdir.into_iter() {
            let entry = item?;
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
    }

    zip.finish()?;

    Ok(output_path.to_string())
}
