use serde::{Deserialize, Serialize};

use super::error::SerializedError;
use crate::rext::manifest::ManifestDescription;

/// RExtCore as returned by the scan command (spec §9.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RextCoreView {
    /// `installed` or `broken`.
    pub status: String,
    /// Manifest name, when the manifest parsed.
    pub name: Option<String>,
    /// Manifest version, when the manifest parsed.
    pub version: Option<String>,
    /// `rextcoreCompatVersion`, when the manifest parsed.
    pub rextcore_compat_version: Option<String>,
    /// Optional manifest `description`, when the manifest parsed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<ManifestDescription>,
    /// Why the core is broken; empty when installed.
    pub broken_reasons: Vec<SerializedError>,
}

/// One installed sub-plugin as returned by the scan command (spec §9.1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledPluginView {
    /// Plugin ID (install directory name).
    pub name: String,
    /// Manifest version, when the manifest parsed.
    pub version: Option<String>,
    /// Optional manifest `description`, when the manifest parsed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<ManifestDescription>,
    /// `enabled`, `installed` or `broken`.
    pub status: String,
    /// 1-based position in `plugins.yaml`, when enabled.
    pub order: Option<usize>,
    /// Why the plugin is broken; empty when not broken.
    pub broken_reasons: Vec<SerializedError>,
}

/// One installable Workshop package (spec §9.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AvailablePackageView {
    /// Manifest `name`.
    pub name: String,
    /// Manifest `kind`: `plugin` or `core`.
    pub kind: String,
    /// Manifest `version`.
    pub version: String,
    /// Manifest `rextcoreCompatVersion`.
    pub rextcore_compat_version: String,
    /// Whether the installed RExtCore satisfies `rextcoreCompatVersion`.
    pub compatible: bool,
    /// An installed item with the same name has a lower version.
    pub needs_update: bool,
    /// Package file on disk.
    pub path: String,
    /// Manifest `entryDll`.
    pub entry_dll: String,
    /// Optional manifest `description`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<ManifestDescription>,
    /// Declared dependency plugin names (sorted, spec §3).
    pub dependencies: Vec<String>,
    /// Package file modification time in milliseconds since the Unix epoch;
    /// the UI keys its preview cache on it. Best-effort: `0` when the file
    /// metadata cannot be read.
    pub modified_ms: u64,
    /// Steam Workshop item id the package came from, when the path sits in
    /// `workshop/content/<app_id>/<item>`; `None` for a manually configured
    /// directory. The UI uses it to offer "remove this item".
    pub workshop_item_id: Option<String>,
}

/// One Workshop package rejected by protocol validation (spec §9.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IncompatiblePackageView {
    /// Package file name, or the full path when the name is unavailable.
    pub name: String,
    /// Package file on disk.
    pub path: String,
    /// Structured validation failure.
    pub error: SerializedError,
}

/// Complete read-only view returned by `rext_scan` (spec §9.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanView {
    /// RExtCore state; `None` when not installed.
    pub core: Option<RextCoreView>,
    /// Installed sub-plugins, sorted case insensitively by name.
    pub plugins: Vec<InstalledPluginView>,
    /// Effective `plugins.yaml` order (ghosts filtered out).
    pub enabled: Vec<String>,
    /// Installable plugin packages from the Workshop directory.
    pub available: Vec<AvailablePackageView>,
    /// Workshop packages that failed protocol validation.
    pub incompatible: Vec<IncompatiblePackageView>,
    /// Fail-soft findings from installed-state scanning.
    pub warnings: Vec<SerializedError>,
}

/// Successful install report (spec §9.8).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallReportView {
    /// Plugin `name`.
    pub name: String,
    /// Installed product version.
    pub version: String,
    /// `installed`, or `enabled` when a reinstall kept an existing entry.
    pub status: String,
    /// Transaction id.
    pub txid: String,
    /// Installed code directory.
    pub installed_dir: String,
    /// Native template directory for this version (spec §9.13).
    pub defaults_dir: String,
    /// Log directory (spec §9.8 step 7).
    pub logs_dir: String,
    /// Configuration targets copied on first install.
    pub config_installed: Vec<String>,
    /// Configuration targets backfilled from the package defaults because the
    /// user file was missing keys.
    pub config_merged: Vec<String>,
    /// Configuration targets preserved because they existed.
    pub config_preserved: Vec<String>,
    /// `gameFiles` targets installed by this package (spec §9.8 step 8).
    pub game_files: Vec<String>,
    /// Backup directory when anything was backed up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// Successful install result, including the optional enable step (spec §9.8).
///
/// "Install and enable" reports a failed enable step here instead of failing
/// the command: the install committed, so `enable` stays absent and
/// `enableError` carries the structured reason.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallView {
    /// Completed install transaction.
    pub install: InstallReportView,
    /// Completed enable step for "install and enable".
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable: Option<EnableReportView>,
    /// Structured enable failure; the installed files stay in place.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enable_error: Option<SerializedError>,
}

/// Successful enable report (spec §9.9).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnableReportView {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Derived state (`enabled`).
    pub status: String,
    /// Effective `plugins.yaml` order after the action.
    pub enabled: Vec<String>,
    /// Whether `plugins.yaml` was rewritten.
    pub changed: bool,
}

/// Successful disable report (spec §9.10).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisableReportView {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Derived state (`installed` means disabled but still on disk).
    pub status: String,
    /// Effective `plugins.yaml` order after the action.
    pub enabled: Vec<String>,
    /// Enabled dependents removed by `cascade = true`.
    pub cascaded: Vec<String>,
    /// Removal order: cascaded dependents first, then the requested plugin.
    pub removed: Vec<String>,
    /// Whether `plugins.yaml` was rewritten.
    pub changed: bool,
}

/// Successful uninstall report (spec §9.12).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UninstallReportView {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Removed code directory.
    pub removed_plugin_dir: String,
    /// Removed configuration directory, when `removeConfig` was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_config_dir: Option<String>,
    /// Configuration directory kept by default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retained_config_dir: Option<String>,
    /// Removed native template directory (spec §9.12 step 6).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_defaults_dir: Option<String>,
    /// Enabled dependents uninstalled first by `force = true`.
    pub cascaded: Vec<String>,
    /// `gameFiles` targets resolved by the uninstall (spec §9.12 step 3).
    pub game_files: Vec<GameFileOutcomeView>,
    /// Transaction id.
    pub txid: String,
    /// Backup directory when anything was backed up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// One `gameFiles` target resolved by an uninstall (spec §9.12 step 3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFileOutcomeView {
    /// `restored`, `removed`, `missing` or `conflict`.
    pub outcome: String,
    /// Game relative target.
    pub target: String,
    /// SHA-256 recorded at install time.
    pub expected_sha256: Option<String>,
    /// SHA-256 found at uninstall time (conflicts).
    pub actual_sha256: Option<String>,
    /// SHA-256 of the restored original (restores).
    pub restored_sha256: Option<String>,
}

/// Successful RExtCore install report (spec §9.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreInstallView {
    /// Manifest `name`, always `RExtCore`.
    pub name: String,
    /// Installed core version.
    pub version: String,
    /// Derived state after the install (`active`).
    pub status: String,
    /// Transaction id.
    pub txid: String,
    /// Installed core directory.
    pub core_dir: String,
    /// SHA-256 of the patched game executable.
    pub exe_sha256: String,
    /// §8.3 fingerprint backfilled into the installed manifest.
    pub section_fingerprint: String,
    /// Pristine EXE backup path.
    pub original_backup: String,
    /// Generated `ogre_init.cfg` path (spec §5.1).
    pub ogre_init_path: String,
    /// Whether an empty `plugins.yaml` was created.
    pub plugins_yaml_created: bool,
    /// Configuration targets copied on first install.
    pub config_installed: Vec<String>,
    /// Configuration targets backfilled from the package defaults because the
    /// user file was missing keys.
    pub config_merged: Vec<String>,
    /// Configuration targets preserved because they existed.
    pub config_preserved: Vec<String>,
    /// `gameFiles` targets installed.
    pub game_files: Vec<String>,
    /// Backup directory when anything was backed up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// Successful RExtCore update report (spec §9.6).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreUpdateView {
    /// Installed core version before the update.
    pub from_version: String,
    /// Installed core version after the update.
    pub to_version: String,
    /// Derived state after the update (`active` / `disabled`).
    pub status: String,
    /// Whether the game executable was rewritten.
    pub exe_changed: bool,
    /// SHA-256 of the game executable after the update.
    pub exe_sha256: String,
    /// §8.3 fingerprint backfilled into the new manifest.
    pub section_fingerprint: String,
    /// Transaction id.
    pub txid: String,
    /// Backup directory; the old core directory is backed up below it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// Successful RExtCore enable / disable report (spec §9.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreToggleView {
    /// Derived state after the action (`active` / `disabled`).
    pub status: String,
    /// Whether the game executable was rewritten.
    pub changed: bool,
    /// SHA-256 of the game executable after the action.
    pub exe_sha256: String,
    /// §8.3 fingerprint after the action.
    pub section_fingerprint: String,
    /// Transaction id when the executable was rewritten.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub txid: Option<String>,
    /// Backup directory when anything was backed up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// Successful RExtCore uninstall report (spec §9.7).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoreUninstallView {
    /// Transaction id.
    pub txid: String,
    /// Whether a managed modification was reverted to the pristine original.
    pub exe_restored: bool,
    /// SHA-256 of the game executable after the uninstall.
    pub exe_sha256: String,
    /// Removed core directory.
    pub removed_core_dir: String,
    /// Whether `ogre_init.cfg` was present inside the removed directory.
    pub removed_ogre_init: bool,
    /// Whether `plugins.yaml` was removed.
    pub removed_plugins_yaml: bool,
    /// Removed user configuration directory, with `removeConfig`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_config_dir: Option<String>,
    /// Removed runtime log directory, with `removeConfig`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_logs_dir: Option<String>,
    /// Removed native template record, with `removeConfig`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed_defaults_dir: Option<String>,
    /// `gameFiles` targets resolved by the uninstall.
    pub game_files: Vec<GameFileOutcomeView>,
    /// Pristine EXE backup kept for a future reinstall.
    pub original_backup: String,
    /// Backup directory when anything was backed up.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backup_dir: Option<String>,
}

/// Serializable new `plugins.yaml` order (spec §5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnabledOrderView {
    /// Effective `plugins.yaml` order after the reorder.
    pub enabled: Vec<String>,
}

/// Serializable summary of a successful pack run (spec §9.14).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackReportView {
    /// Number of entries written into the archive (directories included).
    pub entries: usize,
    /// Uncompressed total of all file entries.
    pub total_uncompressed_bytes: u64,
    /// SHA-256 of the produced archive file.
    pub archive_sha256: String,
    /// Path the archive was written to.
    pub output_path: String,
}
