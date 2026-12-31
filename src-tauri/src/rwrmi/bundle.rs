use anyhow::Result as AnyhowResult;
use std::fs;
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;
use walkdir::WalkDir;
use zip::write::SimpleFileOptions;

use super::constants::{CHANGELOG_FILE, CONFIG_FILE, MOD_FOLDER, README_FILE};
use super::extract::{safe_entry_path, selection_key, validate_unique_destinations};
use super::models::{FileEntry, ModInstallerConfig, OutputConfig};

/// Write mod to zip file
pub(super) fn write_zip(folder_path: &str, output_file_name: &str) -> AnyhowResult<()> {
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
    let walkdir = WalkDir::new(mod_file_path).max_open(10);
    let mut buffer = Vec::new();

    for item in walkdir.into_iter() {
        let entry = item?;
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
pub(super) fn read_zip(path: &str) -> AnyhowResult<String> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    // Validate before the UI proceeds to backup/install so duplicate entries
    // never overwrite an existing backup.zip.
    validate_unique_destinations(&mut archive)?;
    let mut installer_config_str = String::new();
    let mut file_log_info: Vec<String> = Vec::new();
    let mut file_path_list: Vec<String> = Vec::new();
    let mut file_entries: Vec<FileEntry> = Vec::new();

    let mut readme_content = String::new();
    let mut changelog_content = String::new();

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let name = file.name()?.into_owned();
        let outpath = match safe_entry_path(&name, file.enclosed_name()) {
            Some(path) => path,
            None => {
                println!("Entry {} has a suspicious path", i);
                continue;
            }
        };

        if name.ends_with('/') {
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
