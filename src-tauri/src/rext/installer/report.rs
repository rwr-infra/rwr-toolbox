use std::path::PathBuf;

use crate::rext::compat::StrictVersion;
use crate::rext::manifest::Sha256Hex;
use crate::rext::state::{CoreStatus, PluginStatus};

use super::error::InstallerError;

/// Result of a successful sub-plugin install (spec §9.8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReport {
    /// Plugin `name`.
    pub name: String,
    /// Installed product version.
    pub version: StrictVersion,
    /// Derived state: `Installed`, or `Enabled` when a reinstall kept an
    /// existing `plugins.yaml` entry.
    pub status: PluginStatus,
    /// Transaction id.
    pub txid: String,
    /// Installed code directory.
    pub installed_dir: PathBuf,
    /// Native template directory for this version (spec §9.13).
    pub defaults_dir: PathBuf,
    /// Log directory (spec §9.8 step 7).
    pub logs_dir: PathBuf,
    /// Game relative configuration targets copied on first install.
    pub config_installed: Vec<String>,
    /// Game relative configuration targets backfilled from the package
    /// defaults because the user file was missing keys.
    pub config_merged: Vec<String>,
    /// Game relative configuration targets preserved because they existed.
    pub config_preserved: Vec<String>,
    /// `gameFiles` targets installed and backed up (spec §9.8 step 8).
    pub game_files: Vec<GameFileInstall>,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}

/// Result of enabling a sub-plugin (spec §9.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnableReport {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Derived state.
    pub status: PluginStatus,
    /// Effective `plugins.yaml` order after the action.
    pub enabled: Vec<String>,
    /// Whether `plugins.yaml` was rewritten.
    pub changed: bool,
}

/// Result of disabling a sub-plugin (spec §9.10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisableReport {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Derived state (`Installed` means disabled but still on disk).
    pub status: PluginStatus,
    /// Effective `plugins.yaml` order after the action.
    pub enabled: Vec<String>,
    /// Enabled dependents removed by `cascade = true`.
    pub cascaded: Vec<String>,
    /// Removal order: cascaded dependents first, then the requested plugin.
    pub removed: Vec<String>,
    /// Whether `plugins.yaml` was rewritten.
    pub changed: bool,
}

/// Result of uninstalling a sub-plugin (spec §9.12 subset).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UninstallReport {
    /// Plugin name, using the installed directory casing.
    pub name: String,
    /// Removed code directory.
    pub removed_plugin_dir: PathBuf,
    /// Removed configuration directory, when `remove_config` was requested.
    pub removed_config_dir: Option<PathBuf>,
    /// Configuration directory kept by default.
    pub retained_config_dir: Option<PathBuf>,
    /// Removed native template directory (spec §9.12 step 6).
    pub removed_defaults_dir: Option<PathBuf>,
    /// Enabled dependents uninstalled first by `force = true`, farthest
    /// dependents first.
    pub cascaded: Vec<String>,
    /// `gameFiles` targets resolved by the uninstall (spec §9.12 step 3).
    pub game_files: Vec<GameFileOutcome>,
    /// Game-file originals kept because conflicts remained on disk.
    pub game_files_backup_retained: Option<PathBuf>,
    /// Transaction id.
    pub txid: String,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}

/// Combined install + enable result (spec §9.8 last paragraph).
///
/// The enable step cascades the already installed dependency chain first. A
/// failing enable step never fails the command: the install committed, so the
/// report carries the structured enable failure instead and `enable` stays
/// `None`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallAndEnableReport {
    /// Completed install transaction.
    pub install: InstallReport,
    /// Completed enable step.
    pub enable: Option<EnableReport>,
    /// Structured enable failure; the installed files are kept as `installed`.
    pub enable_error: Option<InstallerError>,
}

/// One `gameFiles` target installed by a package (spec §6.5 / §9.8 step 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameFileInstall {
    /// Game relative target.
    pub target: String,
    /// Where the pre-install original was saved, when the target existed.
    pub backup: Option<PathBuf>,
}

/// One `gameFiles` target resolved while uninstalling (spec §9.12 step 3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GameFileOutcome {
    /// The file was unchanged since install and its pre-install original was
    /// written back.
    Restored {
        /// Game relative target.
        target: String,
        /// SHA-256 of the restored original.
        restored_sha256: Sha256Hex,
    },
    /// The file was unchanged since install and no pre-install original
    /// existed, so the installed file was removed.
    Removed {
        /// Game relative target.
        target: String,
    },
    /// The file was already gone at uninstall time; nothing was restored.
    Missing {
        /// Game relative target.
        target: String,
    },
    /// The file changed since install: it was left in place and the conflict
    /// is reported (spec §9.12 step 3).
    Conflict {
        /// Game relative target.
        target: String,
        /// SHA-256 recorded at install time.
        expected_sha256: Sha256Hex,
        /// SHA-256 found at uninstall time.
        actual_sha256: Sha256Hex,
    },
}

impl GameFileOutcome {
    /// Game relative target this outcome is about.
    pub const fn target(&self) -> &String {
        match self {
            Self::Restored { target, .. }
            | Self::Removed { target }
            | Self::Missing { target }
            | Self::Conflict { target, .. } => target,
        }
    }
}

/// Result of installing RExtCore (spec §9.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreInstallReport {
    /// Manifest `name`, always `RExtCore`.
    pub name: String,
    /// Installed core version.
    pub version: StrictVersion,
    /// Derived state after the install (`active`, spec §9.1).
    pub status: CoreStatus,
    /// Transaction id.
    pub txid: String,
    /// Installed core directory.
    pub core_dir: PathBuf,
    /// Patched game executable.
    pub exe_path: PathBuf,
    /// SHA-256 of the patched game executable.
    pub exe_sha256: Sha256Hex,
    /// §8.3 fingerprint of the patched executable, backfilled into the
    /// installed manifest.
    pub section_fingerprint: Sha256Hex,
    /// Persistent pristine EXE backup (spec §8.5 step 3).
    pub original_backup: PathBuf,
    /// Generated loader configuration (spec §5.1).
    pub ogre_init_path: PathBuf,
    /// Whether an empty `plugins.yaml` was created (spec §9.4 step 12).
    pub plugins_yaml_created: bool,
    /// Configuration targets copied on first install (spec §9.13).
    pub config_installed: Vec<String>,
    /// Configuration targets backfilled from the package defaults because the
    /// user file was missing keys.
    pub config_merged: Vec<String>,
    /// Configuration targets preserved because they existed.
    pub config_preserved: Vec<String>,
    /// `gameFiles` targets installed and backed up (spec §9.8 step 8).
    pub game_files: Vec<GameFileInstall>,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}

/// Result of a successful RExtCore update (spec §9.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreUpdateReport {
    /// Installed core version before the update.
    pub from_version: StrictVersion,
    /// Installed core version after the update.
    pub to_version: StrictVersion,
    /// Derived state after the update (`active` / `disabled`).
    pub status: CoreStatus,
    /// Whether the game executable was rewritten.
    pub exe_changed: bool,
    /// SHA-256 of the game executable after the update.
    pub exe_sha256: Sha256Hex,
    /// §8.3 fingerprint backfilled into the new manifest.
    pub section_fingerprint: Sha256Hex,
    /// Transaction id.
    pub txid: String,
    /// Backup directory; the old core directory is backed up below it.
    pub backup_dir: Option<PathBuf>,
}

/// Result of enabling or disabling RExtCore (spec §9.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreToggleReport {
    /// Derived state after the action (`active` / `disabled`).
    pub status: CoreStatus,
    /// Whether the game executable was rewritten.
    pub changed: bool,
    /// SHA-256 of the game executable after the action.
    pub exe_sha256: Sha256Hex,
    /// §8.3 fingerprint of the game executable after the action.
    pub section_fingerprint: Sha256Hex,
    /// Transaction id when the executable was rewritten.
    pub txid: Option<String>,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}

/// Result of uninstalling RExtCore (spec §9.7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreUninstallReport {
    /// Transaction id.
    pub txid: String,
    /// Whether a managed modification was reverted to the pristine original.
    pub exe_restored: bool,
    /// SHA-256 of the game executable after the uninstall.
    pub exe_sha256: Sha256Hex,
    /// Removed core directory (also hosts `manifest.yaml` and `ogre_init.cfg`).
    pub removed_core_dir: PathBuf,
    /// Whether `ogre_init.cfg` was present inside the removed directory.
    pub removed_ogre_init: bool,
    /// Whether `plugins.yaml` was removed (spec §9.7 step 3).
    pub removed_plugins_yaml: bool,
    /// Removed user configuration directory, with `remove_config`.
    pub removed_config_dir: Option<PathBuf>,
    /// Kept user configuration directory, by default.
    pub retained_config_dir: Option<PathBuf>,
    /// Removed runtime log directory, with `remove_config`.
    pub removed_logs_dir: Option<PathBuf>,
    /// Kept runtime log directory, by default.
    pub retained_logs_dir: Option<PathBuf>,
    /// Removed native template record, with `remove_config` (spec §9.13).
    pub removed_defaults_dir: Option<PathBuf>,
    /// `gameFiles` targets resolved by the uninstall (spec §9.12 step 3).
    pub game_files: Vec<GameFileOutcome>,
    /// Game-file originals kept because conflicts remained on disk.
    pub game_files_backup_retained: Option<PathBuf>,
    /// Persistent pristine EXE backup, kept for a future reinstall.
    pub original_backup: PathBuf,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}
