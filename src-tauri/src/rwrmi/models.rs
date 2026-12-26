use serde::{Deserialize, Serialize};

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
