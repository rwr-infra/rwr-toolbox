use anyhow::{anyhow, Result as AnyhowResult};
use std::fs;
use std::path::Path;

use super::constants::CONFIG_FILE;
use super::models::ModInstallerConfig;

/// Get output file name from config
pub(super) fn get_output_file_name(folder_path: &str) -> AnyhowResult<String> {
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

/// Generate default config files
pub(super) fn generate_default_file(path: &str, content: &str) -> AnyhowResult<String> {
    let target_path = Path::new(path);

    if target_path.exists() {
        return Ok(String::from("已存在文件, 无需创建"));
    }

    fs::write(target_path, content)?;

    Ok(String::from("已创建文件"))
}
