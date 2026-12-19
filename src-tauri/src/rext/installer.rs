//! Sub-plugin install / enable / disable / uninstall transactions
//! (spec §9.3, §9.8–§9.13).
//!
//! ## Scope
//!
//! Sub-plugin and RExtCore lifecycles are implemented here (spec §9.3–§9.13),
//! including the same-baseline RExtCore update (spec §9.6). Workshop download,
//! `.rextpkg` packing and Tauri command wiring live outside this module. A
//! package that declares an unsupported feature is rejected with
//! [`InstallerError::UnsupportedFeature`] instead of silently skipping declared
//! payload, so an install can never leave a half-applied package.
//!
//! `state.yaml` persistence (§9.3 step 8) is not part of CP3 either: installed
//! state is derived from disk and `plugins.yaml` by [`super::state`], which is
//! what the acceptance checks observe.
//!
//! The game install lock / "game is not running" check (spec §9.2 step 7)
//! belongs to the CP5 Tauri command layer and is not part of this module.
//!
//! ## Transaction skeleton (spec §9.3)
//!
//! Every file mutation goes through [`Transaction`]:
//!
//! 1. expand the payload into `.rext-manager/staging/<txid>/`;
//! 2. validate target paths and conflicts;
//! 3. build the replacement / deletion / backup lists;
//! 4. back up everything that will be overwritten or deleted;
//! 5. write `.rext-manager/journal/<txid>.json` (pre-transaction state as
//!    backup references, target state as operations plus expected hashes);
//! 6. commit through same-volume temporary files plus rename;
//! 7. re-read and hash-verify every target;
//! 8. on failure restore the pre-transaction state from the journal.
//!
//! Transaction ids are a timestamp plus a random suffix. All writes stay below
//! the caller supplied game directory; tests run in a `std::env::temp_dir()`
//! sandbox only.

use std::cmp::Reverse;
use std::collections::hash_map::RandomState;
use std::collections::{BTreeMap, BinaryHeap, HashSet};
use std::fs;
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};
use zip::ZipArchive;

use super::compat::{ensure_core_compatible, is_core_compatible, CoreCompatError, StrictVersion};
use super::manifest::{
    backfill_patched_section_fingerprint, names_conflict, parse_manifest_bytes, validate_name,
    validate_relative_path, BackfillError, FileEntry, FileSection, Manifest, ManifestKind,
    NameErrorReason, PatchReplacement, PathErrorReason, Sha256Hex,
};
use super::package::{validate_package, PackageError};
use super::patch::{apply_patch, PatchError};
use super::pe::{identify_exe, section_fingerprint, ExeIdentity, PeError, VersionTags};
use super::state::{
    comment_external_core_load_line, read_installed_view, render_plugins_yaml, write_plugins_yaml,
    BrokenReason, CoreStatus, InstalledPlugin, InstalledView, PluginStatus, PluginsConfigError,
    StateError, GAME_ROOT_OGRE_INIT_REL,
};
use super::versioninfo::{add_version_resource, VersionInfoError};

/// Game relative directory holding all RExt runtime files (spec §4).
pub const REXT_ROOT_REL: &str = "RExtPlugins";
/// Game relative manager directory (spec §4).
pub const MANAGER_REL: &str = "RExtPlugins/.rext-manager";
/// Sub-plugin code root (spec §4).
pub const SUBPLUGINS_REL: &str = "RExtPlugins/SubPlugins";
/// RExtCore code root (spec §4).
pub const CORE_REL: &str = "RExtPlugins/RExtCore";
/// Plugin configuration root (spec §4).
pub const CONFIGS_REL: &str = "RExtPlugins/Configs";
/// Plugin log root (spec §4).
pub const LOGS_REL: &str = "RExtPlugins/Logs";
/// Native configuration templates (spec §9.13).
pub const DEFAULTS_REL: &str = "RExtPlugins/.rext-manager/defaults";
/// Loader configuration (spec §5.2).
pub const PLUGINS_YAML_REL: &str = "RExtPlugins/plugins.yaml";
/// The game executable patched by RExtCore (spec §8).
pub const GAME_EXE_REL: &str = "rwr_game.exe";
/// Root of every persistent backup (spec §9.12 step 3).
pub const BACKUPS_REL: &str = "RExtPlugins/.rext-manager/backups";
/// Persistent backup of the pristine game EXE (spec §8.5 step 3).
pub const ORIGINAL_EXE_BACKUP_REL: &str = "RExtPlugins/.rext-manager/backups/original/rwr_game.exe";
/// Persistent backups of game files a plugin overwrote (spec §9.12 step 3).
pub const GAME_FILE_BACKUP_ROOT_REL: &str = "RExtPlugins/.rext-manager/backups/game-files";
/// RExtCore loader configuration (spec §5.1).
pub const OGRE_INIT_CFG_REL: &str = "RExtPlugins/RExtCore/ogre_init.cfg";
/// Fixed `ogre_init.cfg` content (spec §5.1): CRLF line endings, 54 bytes.
pub const OGRE_INIT_CFG_CONTENT: &[u8] =
    b"PluginFolder=.\\RExtPlugins\\RExtCore\r\nPlugin=RExtCore\r\n";

const JOURNAL_SCHEMA_VERSION: u32 = 1;
static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Manager directory for one game directory (spec §4).
pub fn manager_dir(game_dir: &Path) -> PathBuf {
    game_dir.join(MANAGER_REL)
}

/// Which side declared a conflict (spec §7.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictSource {
    /// The package / plugin being enabled declares the conflict.
    PackageDeclares,
    /// An already installed plugin declares the conflict.
    InstalledDeclares,
}

/// Structured installer failure: reason code plus spec chapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallerError {
    /// File system failure.
    Io {
        /// What was being accessed.
        context: String,
        /// Underlying error text.
        message: String,
    },
    /// The `.rextpkg` failed protocol validation.
    Package(PackageError),
    /// Installed state could not be read.
    State(StateError),
    /// `plugins.yaml` could not be replaced.
    PluginsConfig(PluginsConfigError),
    /// RExtCore is not installed in the game directory (spec §9.8).
    CoreNotInstalled,
    /// RExtCore files are present but need repair (spec §9.1 / §9.8).
    CoreUnavailable {
        /// Derived core status.
        status: CoreStatus,
        /// Why the core is unusable.
        reasons: Vec<BrokenReason>,
    },
    /// The core directory exists but has no readable manifest.
    CoreManifestMissing,
    /// `rextcoreCompatVersion` is not satisfied by the current RExtCore
    /// (spec §7.3).
    Compat(CoreCompatError),
    /// The package is not `kind: plugin` (spec §9.8).
    PackageNotPlugin {
        /// Declared `kind`.
        kind: ManifestKind,
    },
    /// The package is not `kind: core` (spec §9.4).
    PackageNotCore {
        /// Declared `kind`.
        kind: ManifestKind,
    },
    /// A core package does not identify itself as RExtCore (spec §9.4.1).
    CoreIdentityInvalid {
        /// Manifest `name`.
        name: String,
        /// Manifest `entryDll`.
        entry_dll: String,
    },
    /// `<game>/rwr_game.exe` is missing (spec §8.5).
    GameExeMissing {
        /// Expected game relative path.
        path: String,
    },
    /// The current EXE is neither a known original nor a managed modification
    /// (spec §8.5 step 1).
    ExeUnknown {
        /// Game relative EXE path.
        path: String,
        /// Why the EXE could not be classified.
        detail: String,
    },
    /// The pristine EXE backup is missing (spec §8.5 step 6).
    OriginalBackupMissing {
        /// Game relative backup path.
        path: String,
    },
    /// The pristine EXE backup does not hash to `originalExeSha256`
    /// (spec §8.5 step 6).
    OriginalBackupMismatch {
        /// Game relative backup path.
        path: String,
        /// Manifest `originalExeSha256`.
        expected: Sha256Hex,
        /// Actual backup hash.
        actual: Sha256Hex,
    },
    /// A core update package targets a different game build than the
    /// installed RExtCore (spec §9.6 step 3).
    ///
    /// This is the "the game was updated" case: cross-baseline core updates
    /// need a package packed against the new executable.
    ExeBaselineChanged {
        /// `originalExeSha256` the installed core targets.
        installed: Sha256Hex,
        /// `originalExeSha256` the package declares.
        declared: Sha256Hex,
        /// Pristine backup digest when the backup is not the declared build.
        backup: Option<Sha256Hex>,
    },
    /// The package is the already installed core version (spec §9.6 step 2).
    CoreUpdateSameVersion {
        /// Installed and package version.
        version: StrictVersion,
    },
    /// Enabled sub-plugins are not compatible with the package's
    /// `rextcoreCompatVersion` (spec §9.6 step 6).
    CoreUpdateIncompatiblePlugins {
        /// Every incompatible enabled sub-plugin, in `plugins.yaml` order.
        plugins: Vec<String>,
    },
    /// RExtCore cannot be disabled while sub-plugins are enabled (spec §9.5).
    ///
    /// Retained in the serialized error catalog: [`disable_rext_core`] now
    /// disables the enabled sub-plugins first and never returns it.
    CoreHasEnabledPlugins {
        /// Enabled sub-plugin names from `plugins.yaml`.
        plugins: Vec<String>,
    },
    /// RExtCore cannot be uninstalled while sub-plugins are enabled
    /// (spec §9.7 step 1).
    CoreUninstallHasEnabledPlugins {
        /// Enabled sub-plugin names from `plugins.yaml`.
        plugins: Vec<String>,
    },
    /// A core manifest has no `patchInfo.replacements` entry for the game EXE
    /// (spec §9.4 step 5).
    CorePatchMissing {
        /// Executable the replacement was expected for.
        exe: String,
    },
    /// The computed §8.3 fingerprint contradicts the manifest declaration
    /// (spec §8.2 rule 6).
    FingerprintMismatch {
        /// `patchedSectionFingerprint` declared by the manifest.
        expected: Sha256Hex,
        /// Fingerprint computed from the patched EXE.
        actual: Sha256Hex,
    },
    /// `originalExeSha256` does not match the installed RExtCore (spec §9.8).
    OriginalExeMismatch {
        /// Plugin `name`.
        plugin: String,
        /// Core `originalExeSha256` (current game baseline).
        expected: Sha256Hex,
        /// Plugin declared `originalExeSha256`.
        declared: Sha256Hex,
    },
    /// A differently cased plugin with the same identity is installed
    /// (spec §6.6).
    NameConflict {
        /// Package name.
        name: String,
        /// Installed directory / manifest name.
        installed: String,
    },
    /// Caller supplied plugin name is invalid (spec §6.6).
    InvalidName {
        /// Rejected name.
        name: String,
        /// Name rule that failed.
        reason: NameErrorReason,
    },
    /// A declared dependency is not installed (spec §9.8).
    DependencyMissing {
        /// Plugin declaring the dependency.
        plugin: String,
        /// Missing dependency name.
        dependency: String,
    },
    /// A declared dependency exists but its manifest is unusable (spec §9.8).
    DependencyUnreadable {
        /// Plugin declaring the dependency.
        plugin: String,
        /// Dependency name.
        dependency: String,
        /// Broken reason codes.
        detail: String,
    },
    /// Installed dependency version does not satisfy the range (spec §7.4).
    DependencyVersionUnsatisfied {
        /// Plugin declaring the dependency.
        plugin: String,
        /// Dependency name.
        dependency: String,
        /// Required range.
        required: String,
        /// Installed dependency version.
        installed: StrictVersion,
    },
    /// An installed plugin depends on the version being installed outside its
    /// declared range (spec §9.8 step 4 / §9.11 step 4).
    DependentVersionUnsatisfied {
        /// Package being installed or reinstalled.
        plugin: String,
        /// Installed dependent that would break.
        dependent: String,
        /// Dependent's declared range.
        required: String,
        /// Version being installed.
        version: StrictVersion,
    },
    /// A dependency is installed but not enabled (spec §9.9).
    DependencyNotEnabled {
        /// Plugin being enabled.
        plugin: String,
        /// Dependency that is not enabled.
        dependency: String,
    },
    /// Dependency graph has a cycle (spec §9.9 / §5.2).
    DependencyCycle {
        /// Names participating in the cycle.
        plugins: Vec<String>,
    },
    /// A declared conflict matches an installed plugin (spec §7.4).
    Conflict {
        /// Plugin being installed / enabled.
        plugin: String,
        /// Conflicting installed plugin.
        conflicting: String,
        /// Which side declared the conflict.
        source: ConflictSource,
        /// Conflicting version range.
        range: String,
    },
    /// The plugin to act on is not installed (spec §9.9).
    PluginNotInstalled {
        /// Requested name.
        name: String,
    },
    /// The installed plugin needs repair before the action (spec §9.1).
    PluginBroken {
        /// Plugin name.
        name: String,
        /// Broken reason codes.
        reasons: Vec<BrokenReason>,
    },
    /// Other enabled plugins depend on the plugin (spec §9.10).
    RequiredByEnabled {
        /// Plugin that cannot be disabled.
        name: String,
        /// Enabled dependents.
        dependents: Vec<String>,
    },
    /// Other enabled plugins depend on the plugin being uninstalled
    /// (spec §9.12). `force = true` uninstalls them first.
    DependentsEnabled {
        /// Plugin requested for uninstall.
        name: String,
        /// Enabled dependents that block the uninstall.
        dependents: Vec<String>,
    },
    /// Other installed plugins depend on the plugin (spec §9.12).
    ///
    /// Retained in the serialized error catalog: only enabled dependents block
    /// an uninstall today ([`InstallerError::DependentsEnabled`]).
    RequiredByInstalled {
        /// Plugin that cannot be uninstalled.
        name: String,
        /// Installed dependents.
        dependents: Vec<String>,
    },
    /// The plugin is still listed in `plugins.yaml` (spec §9.12).
    ///
    /// Retained in the serialized error catalog: [`uninstall_subplugin`] drops
    /// the enabled entry itself, so it never returns this.
    StillEnabled {
        /// Plugin name.
        name: String,
    },
    /// A package feature outside CP3 was declared (spec §9.8).
    UnsupportedFeature {
        /// Feature name.
        feature: &'static str,
    },
    /// A path component is a symbolic link / junction (spec §9.3).
    SymlinkTarget {
        /// Offending path.
        path: String,
    },
    /// A target path conflicts with the expected file / directory shape
    /// (spec §9.3).
    TargetConflict {
        /// Offending path.
        path: String,
        /// What was expected.
        detail: String,
    },
    /// A package relative path violates the path rules (spec §3.2).
    InvalidTargetPath {
        /// Offending path.
        path: String,
        /// Path rule that failed.
        reason: PathErrorReason,
    },
    /// A committed target does not match its expected content (spec §9.3).
    VerificationFailed {
        /// Game relative target.
        path: String,
        /// Expected state.
        expected: String,
        /// Actual state.
        actual: String,
    },
    /// The package file changed between validation and staging (spec §9.3).
    PackageChanged,
    /// Rollback itself failed; the journal is kept for inspection (spec §9.3).
    TransactionRollback {
        /// Transaction id.
        txid: String,
        /// Error that triggered the rollback.
        source: Box<InstallerError>,
        /// Rollback failures.
        errors: Vec<String>,
    },
    /// §8.2 patch application failed.
    Patch(PatchError),
    /// §8.4 VERSIONINFO write failed.
    VersionInfo(VersionInfoError),
    /// §8.1 PE read failed.
    Pe(PeError),
    /// §8.2 rule 6 manifest backfill failed.
    Backfill(BackfillError),
}

impl InstallerError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "installer.io",
            Self::Package(source) => source.code(),
            Self::State(source) => source.code(),
            Self::PluginsConfig(source) => source.code(),
            Self::CoreNotInstalled => "installer.core_not_installed",
            Self::CoreUnavailable { .. } => "installer.core_unavailable",
            Self::CoreManifestMissing => "installer.core_manifest_missing",
            Self::Compat(source) => source.code(),
            Self::PackageNotPlugin { .. } => "installer.package_not_plugin",
            Self::PackageNotCore { .. } => "installer.package_not_core",
            Self::CoreIdentityInvalid { .. } => "installer.core_identity",
            Self::GameExeMissing { .. } => "installer.game_exe_missing",
            Self::ExeUnknown { .. } => "installer.exe_unknown",
            Self::OriginalBackupMissing { .. } => "installer.original_backup_missing",
            Self::OriginalBackupMismatch { .. } => "installer.original_backup_mismatch",
            Self::ExeBaselineChanged { .. } => "installer.exe_baseline_changed",
            Self::CoreUpdateSameVersion { .. } => "installer.core_update_same_version",
            Self::CoreUpdateIncompatiblePlugins { .. } => {
                "installer.core_update_incompatible_plugins"
            }
            Self::CoreHasEnabledPlugins { .. } => "installer.core_has_enabled_plugins",
            Self::CoreUninstallHasEnabledPlugins { .. } => "installer.core_uninstall_has_plugins",
            Self::CorePatchMissing { .. } => "installer.core_patch_missing",
            Self::FingerprintMismatch { .. } => "installer.fingerprint_mismatch",
            Self::OriginalExeMismatch { .. } => "installer.original_exe_mismatch",
            Self::NameConflict { .. } => "installer.name_conflict",
            Self::InvalidName { .. } => "installer.invalid_name",
            Self::DependencyMissing { .. } => "installer.dependency_missing",
            Self::DependencyUnreadable { .. } => "installer.dependency_unreadable",
            Self::DependencyVersionUnsatisfied { .. } => "installer.dependency_version",
            Self::DependentVersionUnsatisfied { .. } => "installer.dependent_version",
            Self::DependencyNotEnabled { .. } => "installer.dependency_not_enabled",
            Self::DependencyCycle { .. } => "installer.dependency_cycle",
            Self::Conflict { .. } => "installer.conflict",
            Self::PluginNotInstalled { .. } => "installer.plugin_not_installed",
            Self::PluginBroken { .. } => "installer.plugin_broken",
            Self::RequiredByEnabled { .. } => "installer.required_by_enabled",
            Self::DependentsEnabled { .. } => "installer.dependents_enabled",
            Self::RequiredByInstalled { .. } => "installer.required_by_installed",
            Self::StillEnabled { .. } => "installer.still_enabled",
            Self::UnsupportedFeature { .. } => "installer.unsupported_feature",
            Self::SymlinkTarget { .. } => "installer.symlink_target",
            Self::TargetConflict { .. } => "installer.target_conflict",
            Self::InvalidTargetPath { .. } => "installer.invalid_target_path",
            Self::VerificationFailed { .. } => "installer.verification",
            Self::PackageChanged => "installer.package_changed",
            Self::TransactionRollback { .. } => "installer.rollback",
            Self::Patch(source) => source.code(),
            Self::VersionInfo(source) => source.code(),
            Self::Pe(source) => source.code(),
            Self::Backfill(source) => source.code(),
        }
    }

    /// Spec chapter this rule comes from.
    pub fn spec_ref(&self) -> &'static str {
        match self {
            Self::Package(source) => source.spec_ref(),
            Self::State(source) => source.spec_ref(),
            Self::PluginsConfig(source) => source.spec_ref(),
            Self::Compat(source) => source.spec_ref(),
            Self::CoreNotInstalled
            | Self::CoreUnavailable { .. }
            | Self::CoreManifestMissing
            | Self::PackageNotPlugin { .. }
            | Self::DependencyMissing { .. }
            | Self::DependencyUnreadable { .. }
            | Self::UnsupportedFeature { .. } => "§9.8",
            Self::CoreIdentityInvalid { .. } | Self::PackageNotCore { .. } => "§9.4.1",
            Self::GameExeMissing { .. }
            | Self::ExeUnknown { .. }
            | Self::OriginalBackupMissing { .. }
            | Self::OriginalBackupMismatch { .. } => "§8.5",
            Self::CoreHasEnabledPlugins { .. } => "§9.5",
            Self::CoreUninstallHasEnabledPlugins { .. } => "§9.7",
            Self::ExeBaselineChanged { .. }
            | Self::CoreUpdateSameVersion { .. }
            | Self::CoreUpdateIncompatiblePlugins { .. } => "§9.6",
            Self::CorePatchMissing { .. } => "§9.4",
            Self::FingerprintMismatch { .. } => "§8.3",
            Self::Patch(source) => source.spec_ref(),
            Self::VersionInfo(source) => source.spec_ref(),
            Self::Pe(source) => source.spec_ref(),
            Self::Backfill(source) => source.spec_ref(),
            Self::OriginalExeMismatch { .. } => "§7.5",
            Self::NameConflict { .. } | Self::InvalidName { .. } => "§6.6",
            Self::DependencyVersionUnsatisfied { .. } | Self::Conflict { .. } => "§7.4",
            Self::DependentVersionUnsatisfied { .. } => "§9.8",
            Self::DependencyNotEnabled { .. }
            | Self::DependencyCycle { .. }
            | Self::PluginNotInstalled { .. } => "§9.9",
            Self::PluginBroken { .. } => "§9.1",
            Self::RequiredByEnabled { .. } => "§9.10",
            Self::DependentsEnabled { .. } => "§9.12",
            Self::RequiredByInstalled { .. } | Self::StillEnabled { .. } => "§9.12",
            Self::InvalidTargetPath { .. } => "§3.2",
            _ => "§9.3",
        }
    }
}

impl std::fmt::Display for InstallerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Keep the exact §7.3 log shape when a compatibility check fails.
        if let Self::Compat(source) = self {
            return write!(f, "{source}");
        }
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for InstallerError {}

impl From<PackageError> for InstallerError {
    fn from(source: PackageError) -> Self {
        Self::Package(source)
    }
}

impl From<StateError> for InstallerError {
    fn from(source: StateError) -> Self {
        Self::State(source)
    }
}

impl From<PluginsConfigError> for InstallerError {
    fn from(source: PluginsConfigError) -> Self {
        Self::PluginsConfig(source)
    }
}

impl From<CoreCompatError> for InstallerError {
    fn from(source: CoreCompatError) -> Self {
        Self::Compat(source)
    }
}

impl From<PatchError> for InstallerError {
    fn from(source: PatchError) -> Self {
        Self::Patch(source)
    }
}

impl From<VersionInfoError> for InstallerError {
    fn from(source: VersionInfoError) -> Self {
        Self::VersionInfo(source)
    }
}

impl From<PeError> for InstallerError {
    fn from(source: PeError) -> Self {
        Self::Pe(source)
    }
}

impl From<BackfillError> for InstallerError {
    fn from(source: BackfillError) -> Self {
        Self::Backfill(source)
    }
}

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

/// One target operation recorded in a transaction (spec §9.3 step 3).
#[derive(Debug, Clone)]
struct TransactionOperation {
    /// Game relative target path.
    target: String,
    kind: OperationKind,
    /// Staged source file for replacements.
    staged: Option<PathBuf>,
    /// Backup path relative to `backups/<txid>/`, when the target existed.
    backup: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperationKind {
    Replace { expected: Sha256Hex },
    Delete,
}

/// Journal operation persisted before the commit starts (spec §9.3 step 5).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalOperation {
    target: String,
    kind: JournalKind,
    backup: Option<String>,
    expected_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JournalKind {
    Replace,
    Delete,
}

/// Journal status. `Prepared` means commit may have started; `Committed` and
/// `RollbackFailed` are terminal. A successfully rolled back journal is
/// removed, so it has no status of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum JournalStatus {
    Prepared,
    Committed,
    RollbackFailed,
}

/// On-disk journal. `operations[].backup` is the pre-transaction state;
/// `operations[].kind` plus `expected_sha256` and `created_dirs` describe the
/// target state (spec §9.3).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    schema_version: u32,
    txid: String,
    status: JournalStatus,
    created_dirs: Vec<String>,
    operations: Vec<JournalOperation>,
}

/// Generic same-volume install transaction (spec §9.3).
///
/// The caller stages payload files through [`Transaction::stage_bytes`], adds
/// replacement / deletion / directory operations, then commits. Any failure
/// after the journal is written restores the pre-transaction state and keeps
/// the journal plus backups for inspection.
pub struct Transaction {
    game_dir: PathBuf,
    manager_dir: PathBuf,
    txid: String,
    staging_dir: PathBuf,
    journal_path: PathBuf,
    operations: Vec<TransactionOperation>,
    create_dirs: Vec<String>,
    created_dirs: Vec<String>,
    has_backups: bool,
    committed: bool,
}

impl Transaction {
    /// Create the manager skeleton and a fresh staging directory.
    pub fn begin(game_dir: &Path) -> Result<Self, InstallerError> {
        let metadata = fs::symlink_metadata(game_dir)
            .map_err(|error| io_error(format!("stat {}", game_dir.display()), error))?;
        if metadata_is_link(&metadata) {
            return Err(InstallerError::SymlinkTarget {
                path: game_dir.display().to_string(),
            });
        }
        if !metadata.is_dir() {
            return Err(InstallerError::TargetConflict {
                path: game_dir.display().to_string(),
                detail: "game directory expected".to_string(),
            });
        }

        let manager = manager_dir(game_dir);
        for relative in [
            MANAGER_REL,
            "RExtPlugins/.rext-manager/staging",
            "RExtPlugins/.rext-manager/backups",
            "RExtPlugins/.rext-manager/journal",
        ] {
            ensure_directory_if_present(game_dir, relative)?;
            let path = game_dir.join(relative);
            fs::create_dir_all(&path)
                .map_err(|error| io_error(format!("create {}", path.display()), error))?;
        }

        let txid = new_txid();
        let staging_dir = manager.join("staging").join(&txid);
        fs::create_dir(&staging_dir)
            .map_err(|error| io_error(format!("create {}", staging_dir.display()), error))?;
        let journal_path = manager.join("journal").join(format!("{txid}.json"));

        Ok(Self {
            game_dir: game_dir.to_path_buf(),
            manager_dir: manager,
            txid,
            staging_dir,
            journal_path,
            operations: Vec::new(),
            create_dirs: Vec::new(),
            created_dirs: Vec::new(),
            has_backups: false,
            committed: false,
        })
    }

    /// Transaction id (timestamp plus random suffix).
    pub fn txid(&self) -> &str {
        &self.txid
    }

    /// Staging root for this transaction.
    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    /// Backup root when at least one target was backed up.
    pub fn backup_dir(&self) -> Option<PathBuf> {
        self.has_backups
            .then(|| self.manager_dir.join("backups").join(&self.txid))
    }

    /// Write one package file into staging under its package relative path.
    pub fn stage_bytes(&self, relative: &str, bytes: &[u8]) -> Result<PathBuf, InstallerError> {
        validate_target_path(relative)?;
        let staged = self
            .staging_dir
            .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = staged.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        }
        fs::write(&staged, bytes)
            .map_err(|error| io_error(format!("write {}", staged.display()), error))?;
        Ok(staged)
    }

    /// Copy an existing file into staging under its game relative path. Used
    /// for persistent backups whose content already lives on disk, so large
    /// game files are never buffered in memory.
    pub fn stage_file(&self, relative: &str, source: &Path) -> Result<PathBuf, InstallerError> {
        validate_target_path(relative)?;
        let staged = self
            .staging_dir
            .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = staged.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        }
        fs::copy(source, &staged)
            .map_err(|error| io_error(format!("stage {}", source.display()), error))?;
        Ok(staged)
    }

    /// Queue a file replacement. `expected` is verified after the commit.
    pub fn replace_file(
        &mut self,
        target: &str,
        staged: &Path,
        expected: Sha256Hex,
    ) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        let metadata = fs::symlink_metadata(staged)
            .map_err(|error| io_error(format!("stat {}", staged.display()), error))?;
        if !metadata.is_file() {
            return Err(InstallerError::TargetConflict {
                path: staged.display().to_string(),
                detail: "staged payload is not a regular file".to_string(),
            });
        }
        self.operations.push(TransactionOperation {
            target: target.to_string(),
            kind: OperationKind::Replace { expected },
            staged: Some(staged.to_path_buf()),
            backup: None,
        });
        Ok(())
    }

    /// Queue a file or directory deletion.
    pub fn delete_path(&mut self, target: &str) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        self.operations.push(TransactionOperation {
            target: target.to_string(),
            kind: OperationKind::Delete,
            staged: None,
            backup: None,
        });
        Ok(())
    }

    /// Ensure a directory exists after the commit (created dirs are removed on
    /// rollback when the transaction created them).
    pub fn create_dir(&mut self, target: &str) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        self.create_dirs.push(target.to_string());
        Ok(())
    }

    /// Validate, back up, journal, commit and verify (spec §9.3 steps 2–8).
    pub fn commit(&mut self) -> Result<(), InstallerError> {
        self.created_dirs = self.plan_created_dirs()?;
        if let Err(error) = self.prepare_backups() {
            self.discard_preparation();
            return Err(error);
        }
        if let Err(error) = self.write_journal(JournalStatus::Prepared) {
            self.discard_preparation();
            return Err(error);
        }
        if let Err(error) = self.apply_operations() {
            return Err(self.fail_and_rollback(error));
        }
        if let Err(error) = self.verify_applied() {
            return Err(self.fail_and_rollback(error));
        }
        // The transaction is committed; a journal status write failure does not
        // make the installed files invalid, so it is best effort.
        let _ = self.write_journal(JournalStatus::Committed);
        self.discard_staging();
        self.committed = true;
        Ok(())
    }

    fn rollback_after_commit(&self, cause: InstallerError) -> InstallerError {
        match rollback_from_journal(&self.game_dir, &self.manager_dir, &self.txid) {
            Ok(()) => {
                // The pre-transaction state is restored; the journal is no
                // longer needed. Backups stay as the provable evidence
                // required by the checkpoint acceptance.
                let _ = fs::remove_file(&self.journal_path);
                cause
            }
            Err(errors) => {
                let _ = update_journal_status(&self.journal_path, JournalStatus::RollbackFailed);
                InstallerError::TransactionRollback {
                    txid: self.txid.clone(),
                    source: Box::new(cause),
                    errors,
                }
            }
        }
    }

    fn fail_and_rollback(&self, cause: InstallerError) -> InstallerError {
        let error = self.rollback_after_commit(cause);
        self.discard_staging();
        error
    }

    /// Validate every operation target and reject case-insensitive duplicates
    /// and conflicting file / directory shapes.
    fn validate_operations(&self) -> Result<(), InstallerError> {
        let mut seen: HashSet<String> = HashSet::new();
        for operation in &self.operations {
            validate_target_path(&operation.target)?;
            let key = operation.target.to_lowercase();
            if !seen.insert(key.clone()) {
                return Err(InstallerError::TargetConflict {
                    path: operation.target.clone(),
                    detail: "target is listed more than once".to_string(),
                });
            }
            match operation.kind {
                OperationKind::Replace { .. } => {
                    ensure_ancestors_are_directories(&self.game_dir, &operation.target, true)?;
                }
                OperationKind::Delete => {
                    ensure_ancestors_are_directories(&self.game_dir, &operation.target, false)?;
                }
            }
        }
        for dir in &self.create_dirs {
            validate_target_path(dir)?;
            if !seen.insert(dir.to_lowercase()) {
                return Err(InstallerError::TargetConflict {
                    path: dir.clone(),
                    detail: "target is listed more than once".to_string(),
                });
            }
            ensure_ancestors_are_directories(&self.game_dir, dir, false)?;
        }

        // A replacement target may live below a deletion target (reinstall of
        // the plugin directory), but two deletions may not nest and a file
        // target may not be an ancestor of another file.
        let delete_targets: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        for (index, first) in delete_targets.iter().enumerate() {
            for second in delete_targets.iter().skip(index + 1) {
                if path_is_within(first, second) || path_is_within(second, first) {
                    return Err(InstallerError::TargetConflict {
                        path: first.clone(),
                        detail: format!("nested deletion also lists {second}"),
                    });
                }
            }
        }
        let replace_targets: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Replace { .. }))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        for (index, first) in replace_targets.iter().enumerate() {
            for second in replace_targets.iter().skip(index + 1) {
                if path_is_within(first, second) || path_is_within(second, first) {
                    return Err(InstallerError::TargetConflict {
                        path: first.clone(),
                        detail: format!(
                            "file target is nested inside another file target {second}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Directories that must exist for the commit, shallowest first.
    fn needed_dirs(&self) -> Vec<String> {
        let mut dirs: BTreeMap<String, (usize, String)> = BTreeMap::new();
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Replace { .. }) {
                if let Some((parent, _)) = operation.target.rsplit_once('/') {
                    if !parent.is_empty() {
                        add_dir_chain(&mut dirs, parent);
                    }
                }
            }
        }
        for dir in &self.create_dirs {
            add_dir_chain(&mut dirs, dir);
        }
        let mut entries: Vec<(usize, String)> = dirs.into_values().collect();
        entries.sort_by(|first, second| {
            first
                .0
                .cmp(&second.0)
                .then_with(|| first.1.to_lowercase().cmp(&second.1.to_lowercase()))
        });
        entries.into_iter().map(|(_, path)| path).collect()
    }

    /// Determine which directories the transaction has to create. Directories
    /// below a deletion target are recreated even when they exist now.
    fn plan_created_dirs(&self) -> Result<Vec<String>, InstallerError> {
        self.validate_operations()?;
        let deleted: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        let mut created = Vec::new();
        for relative in self.needed_dirs() {
            let lower = relative.to_lowercase();
            let under_delete = deleted
                .iter()
                .any(|target| lower == *target || path_is_within(&lower, target));
            let path = self.game_dir.join(&relative);
            match fs::symlink_metadata(&path) {
                Ok(metadata) => {
                    if metadata_is_link(&metadata) {
                        return Err(InstallerError::SymlinkTarget {
                            path: path.display().to_string(),
                        });
                    }
                    if !metadata.is_dir() {
                        return Err(InstallerError::TargetConflict {
                            path: path.display().to_string(),
                            detail: "directory expected".to_string(),
                        });
                    }
                    if under_delete {
                        created.push(relative);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => created.push(relative),
                Err(error) => {
                    return Err(io_error(format!("stat {}", path.display()), error));
                }
            }
        }
        Ok(created)
    }

    /// Copy every target that will be overwritten or deleted (spec §9.3 step 4).
    fn prepare_backups(&mut self) -> Result<(), InstallerError> {
        let deleted: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        let backup_root = self.manager_dir.join("backups").join(&self.txid);
        let mut has_backups = false;
        for operation in &mut self.operations {
            let target = self.game_dir.join(&operation.target);
            let exists = match fs::symlink_metadata(&target) {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(io_error(format!("stat {}", target.display()), error));
                }
            };
            match operation.kind {
                OperationKind::Delete => {
                    if exists {
                        copy_backup(&backup_root, &operation.target, &target)?;
                        operation.backup = Some(operation.target.clone());
                        has_backups = true;
                    }
                }
                OperationKind::Replace { .. } => {
                    let lower = operation.target.to_lowercase();
                    let covered = deleted
                        .iter()
                        .any(|delete_target| path_is_within(&lower, delete_target));
                    if exists && !covered {
                        copy_backup(&backup_root, &operation.target, &target)?;
                        operation.backup = Some(operation.target.clone());
                        has_backups = true;
                    }
                }
            }
        }
        self.has_backups = has_backups;
        Ok(())
    }

    fn journal(&self, status: JournalStatus) -> Journal {
        Journal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            txid: self.txid.clone(),
            status,
            created_dirs: self.created_dirs.clone(),
            operations: self
                .operations
                .iter()
                .map(|operation| JournalOperation {
                    target: operation.target.clone(),
                    kind: match operation.kind {
                        OperationKind::Replace { .. } => JournalKind::Replace,
                        OperationKind::Delete => JournalKind::Delete,
                    },
                    backup: operation.backup.clone(),
                    expected_sha256: match operation.kind {
                        OperationKind::Replace { expected } => Some(expected.to_string()),
                        OperationKind::Delete => None,
                    },
                })
                .collect(),
        }
    }

    fn write_journal(&self, status: JournalStatus) -> Result<(), InstallerError> {
        let journal = self.journal(status);
        let bytes = serde_json::to_vec_pretty(&journal).map_err(|error| InstallerError::Io {
            context: format!("serialize journal {}", self.txid),
            message: error.to_string(),
        })?;
        write_atomic(&self.journal_path, &bytes)
    }

    fn apply_operations(&self) -> Result<(), InstallerError> {
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Delete) {
                let target = self.game_dir.join(&operation.target);
                force_remove_path(&target)
                    .map_err(|error| io_error(format!("remove {}", target.display()), error))?;
            }
        }
        for relative in &self.created_dirs {
            let path = self.game_dir.join(relative);
            fs::create_dir_all(&path)
                .map_err(|error| io_error(format!("create {}", path.display()), error))?;
        }
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Replace { .. }) {
                self.apply_replace(operation)?;
            }
        }
        Ok(())
    }

    fn apply_replace(&self, operation: &TransactionOperation) -> Result<(), InstallerError> {
        let staged = operation
            .staged
            .as_ref()
            .ok_or_else(|| InstallerError::Io {
                context: format!("resolve staged payload for {}", operation.target),
                message: "replacement has no staged source".to_string(),
            })?;
        let target = self.game_dir.join(&operation.target);
        let parent = target.parent().ok_or_else(|| InstallerError::Io {
            context: format!("resolve parent of {}", target.display()),
            message: "target has no parent directory".to_string(),
        })?;
        fs::create_dir_all(parent)
            .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        let file_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| InstallerError::Io {
                context: format!("resolve file name of {}", target.display()),
                message: "target has no file name".to_string(),
            })?;
        let temp = parent.join(format!(".{file_name}.rext-tmp-{}", self.txid));
        let write_result = (|| -> io::Result<()> {
            let mut source = fs::File::open(staged)?;
            let mut destination = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            io::copy(&mut source, &mut destination)?;
            destination.sync_all()
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(io_error(format!("write {}", temp.display()), error));
        }
        // `rename` replaces an existing file on the same volume on every
        // supported platform; a read-only target fails here and triggers the
        // journal rollback.
        if let Err(error) = fs::rename(&temp, &target) {
            let _ = fs::remove_file(&temp);
            return Err(io_error(format!("replace {}", target.display()), error));
        }
        Ok(())
    }

    /// Re-read and hash-verify every target (spec §9.3 step 7).
    fn verify_applied(&self) -> Result<(), InstallerError> {
        for operation in &self.operations {
            let target = self.game_dir.join(&operation.target);
            match operation.kind {
                OperationKind::Replace { expected } => {
                    let actual = hash_file(&target)
                        .map_err(|error| io_error(format!("read {}", target.display()), error))?;
                    if actual != expected {
                        return Err(InstallerError::VerificationFailed {
                            path: operation.target.clone(),
                            expected: expected.to_string(),
                            actual: actual.to_string(),
                        });
                    }
                }
                OperationKind::Delete => {
                    // A reinstall deletes the plugin directory and then
                    // recreates it for the new files; only verify deletion
                    // when nothing is installed below the target.
                    let lower = operation.target.to_lowercase();
                    let recreated = self.operations.iter().any(|candidate| {
                        matches!(candidate.kind, OperationKind::Replace { .. })
                            && path_is_within(&candidate.target.to_lowercase(), &lower)
                    }) || self
                        .created_dirs
                        .iter()
                        .any(|dir| path_is_within(&dir.to_lowercase(), &lower));
                    if recreated {
                        continue;
                    }
                    match fs::symlink_metadata(&target) {
                        Ok(_) => {
                            return Err(InstallerError::VerificationFailed {
                                path: operation.target.clone(),
                                expected: "absent".to_string(),
                                actual: "present".to_string(),
                            })
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(io_error(format!("stat {}", target.display()), error));
                        }
                    }
                }
            }
        }
        for relative in &self.created_dirs {
            let path = self.game_dir.join(relative);
            if !path.is_dir() {
                return Err(InstallerError::VerificationFailed {
                    path: relative.clone(),
                    expected: "directory".to_string(),
                    actual: "missing".to_string(),
                });
            }
        }
        Ok(())
    }

    fn discard_staging(&self) {
        let _ = fs::remove_dir_all(&self.staging_dir);
    }

    /// Clean up before the journal is written: no commit happened, so the
    /// staging tree and any partially created backup root are safe to remove.
    fn discard_preparation(&self) {
        self.discard_staging();
        let _ = fs::remove_dir_all(self.manager_dir.join("backups").join(&self.txid));
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if !self.committed {
            self.discard_staging();
        }
    }
}

/// Install one sub-plugin package (spec §9.8).
///
/// Preconditions: RExtCore installed with a readable manifest, package
/// `kind: plugin`, compatible `rextcoreCompatVersion` (spec §7.3), matching
/// `originalExeSha256`, installed dependencies with satisfied ranges and no
/// case-insensitive name / conflict collision. The install never touches
/// `plugins.yaml`.
pub fn install_subplugin(
    game_dir: &Path,
    package_path: &Path,
) -> Result<InstallReport, InstallerError> {
    let package = validate_package(package_path)?;
    let manifest = package.manifest.clone();
    if manifest.kind != ManifestKind::Plugin {
        return Err(InstallerError::PackageNotPlugin {
            kind: manifest.kind,
        });
    }

    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    ensure_core_compatible(
        core.rextcore_compat_version,
        manifest.rextcore_compat_version,
        &manifest.name,
    )?;
    ensure_original_exe_matches(&manifest, core)?;
    check_name_conflict(&manifest.name, &view)?;
    check_dependencies_installed(&manifest, &view)?;
    check_conflicts(&manifest, &view)?;
    check_dependent_ranges(&manifest, &view)?;

    let plugin_dir_rel = format!("{SUBPLUGINS_REL}/{}", manifest.name);
    let config_dir_rel = format!("{CONFIGS_REL}/{}", manifest.name);
    let logs_dir_rel = format!("{LOGS_REL}/{}", manifest.name);
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{}/{}", manifest.name, manifest.version);

    ensure_directory_if_present(game_dir, &plugin_dir_rel)?;
    ensure_directory_if_present(game_dir, &config_dir_rel)?;
    ensure_directory_if_present(game_dir, &logs_dir_rel)?;
    ensure_directory_if_present(game_dir, &defaults_dir_rel)?;

    let mut transaction = Transaction::begin(game_dir)?;
    let staged = stage_package(&transaction, package_path, &manifest)?;

    // A same-name reinstall replaces the whole plugin directory; the generic
    // transaction backs it up before deleting it (spec §9.8 step 8).
    if path_exists(&game_dir.join(&plugin_dir_rel))? {
        transaction.delete_path(&plugin_dir_rel)?;
    }

    for file in &staged.files {
        if file.section == FileSection::Plugin {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        }
    }
    transaction.replace_file(
        &format!("{plugin_dir_rel}/manifest.yaml"),
        &staged.manifest_staged,
        staged.manifest_sha256,
    )?;

    let ConfigPlan {
        installed: config_installed,
        merged: config_merged,
        preserved: config_preserved,
    } = plan_config_files(
        &mut transaction,
        game_dir,
        &manifest.name,
        manifest.version,
        &staged.files,
    )?;

    // §9.8 step 7: create Logs/<name>/, keeping an existing directory as-is.
    transaction.create_dir(&logs_dir_rel)?;
    let game_files = install_game_files(&mut transaction, game_dir, &manifest.name, &staged.files)?;
    transaction.commit()?;

    let status = match installed_status(game_dir, &manifest.name) {
        Ok(status) => status,
        Err(cause) => return Err(transaction.rollback_after_commit(cause)),
    };
    Ok(InstallReport {
        name: manifest.name.clone(),
        version: manifest.version,
        status,
        txid: transaction.txid().to_string(),
        installed_dir: game_dir.join(&plugin_dir_rel),
        defaults_dir: game_dir.join(&defaults_dir_rel),
        logs_dir: game_dir.join(&logs_dir_rel),
        config_installed,
        config_merged,
        config_preserved,
        game_files,
        backup_dir: transaction.backup_dir(),
    })
}

/// Install then enable as two sequential transactions (spec §9.8 last
/// paragraph).
///
/// The enable step only starts after the install transaction committed. It
/// first enables the already installed dependency chain (dependencies first,
/// spec §9.9 step 5), then the target. If any enable step fails, the installed
/// files are kept (state `installed`), `plugins.yaml` keeps only the steps that
/// succeeded, and the failure is reported through
/// [`InstallAndEnableReport::enable_error`] instead of failing the command. The
/// target is never enabled when a dependency step failed.
pub fn install_and_enable_subplugin(
    game_dir: &Path,
    package_path: &Path,
) -> Result<InstallAndEnableReport, InstallerError> {
    let install = install_subplugin(game_dir, package_path)?;
    match enable_subplugin(game_dir, &install.name) {
        Ok(enable) => Ok(InstallAndEnableReport {
            install,
            enable: Some(enable),
            enable_error: None,
        }),
        Err(enable_error) => Ok(InstallAndEnableReport {
            install,
            enable: None,
            enable_error: Some(enable_error),
        }),
    }
}

/// Collect the not-yet-enabled, installed and readable dependency chain of
/// `manifest` in dependency-first order, ending with the target.
///
/// The whole reachable graph is walked for cycle detection even when a node is
/// already enabled; only disabled nodes are added to the enable plan, but
/// every reachable node (including already-enabled intermediates) is returned
/// in the validation list so constraints on enabled nodes are checked too.
/// Missing or broken dependencies are skipped here and surface as structured
/// errors from [`check_dependencies_installed`] during prevalidation.
fn build_enable_plan(
    view: &InstalledView,
    target: &InstalledPlugin,
    manifest: &Manifest,
) -> Result<(Vec<String>, Vec<String>), InstallerError> {
    let mut plan = Vec::new();
    let mut validated = vec![target.name.clone()];
    let mut visiting = vec![target.name.clone()];
    let mut visited = Vec::new();
    collect_enable_plan(
        view,
        manifest,
        &mut plan,
        &mut validated,
        &mut visiting,
        &mut visited,
    )?;
    plan.push(target.name.clone());
    Ok((plan, validated))
}

fn collect_enable_plan(
    view: &InstalledView,
    manifest: &Manifest,
    plan: &mut Vec<String>,
    validated: &mut Vec<String>,
    visiting: &mut Vec<String>,
    visited: &mut Vec<String>,
) -> Result<(), InstallerError> {
    for (dependency, _) in &manifest.dependencies {
        if let Some(index) = visiting
            .iter()
            .position(|known| names_conflict(known, dependency))
        {
            return Err(InstallerError::DependencyCycle {
                plugins: visiting[index..].to_vec(),
            });
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            continue;
        };
        if dependency_plugin.status == PluginStatus::Broken {
            continue;
        }
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            continue;
        };
        if visited
            .iter()
            .any(|known| names_conflict(known, &dependency_plugin.name))
        {
            continue;
        }
        let already_enabled = view
            .enabled
            .iter()
            .any(|enabled| names_conflict(enabled, &dependency_plugin.name));
        visiting.push(dependency_plugin.name.clone());
        collect_enable_plan(
            view,
            dependency_manifest,
            plan,
            validated,
            visiting,
            visited,
        )?;
        visiting.pop();
        visited.push(dependency_plugin.name.clone());
        validated.push(dependency_plugin.name.clone());
        if !already_enabled {
            plan.push(dependency_plugin.name.clone());
        }
    }
    Ok(())
}

/// Enable one installed sub-plugin and its installed dependency chain
/// (spec §9.9).
///
/// Installed, not-yet-enabled dependencies are enabled first, dependency
/// before dependent, and the requested plugin last. Every plugin in the chain
/// is prevalidated before `plugins.yaml` is written, so compatibility, EXE
/// baseline, missing / broken / out-of-range dependencies, conflicts and
/// dependency cycles fail without enabling any node.
pub fn enable_subplugin(game_dir: &Path, name: &str) -> Result<EnableReport, InstallerError> {
    validate_name(name).map_err(|reason| InstallerError::InvalidName {
        name: name.to_string(),
        reason,
    })?;
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let plugin = view
        .plugin(name)
        .ok_or_else(|| InstallerError::PluginNotInstalled {
            name: name.to_string(),
        })?;
    let manifest = require_plugin_manifest(plugin)?.clone();

    let (plan, validated) = build_enable_plan(&view, plugin, &manifest)?;
    for node in &validated {
        let node_plugin = view
            .plugin(node)
            .ok_or_else(|| InstallerError::PluginNotInstalled { name: node.clone() })?;
        let node_manifest = require_plugin_manifest(node_plugin)?;
        ensure_core_compatible(
            core.rextcore_compat_version,
            node_manifest.rextcore_compat_version,
            &node_manifest.name,
        )?;
        ensure_original_exe_matches(node_manifest, core)?;
        check_dependencies_installed(node_manifest, &view)?;
        check_conflicts(node_manifest, &view)?;
    }

    let mut enabled = view.enabled.clone();
    let mut changed = false;
    for node in &plan {
        let report = enable_single_plugin(game_dir, node)?;
        enabled = report.enabled;
        changed |= report.changed;
    }
    Ok(EnableReport {
        name: plugin.name.clone(),
        status: PluginStatus::Enabled,
        enabled,
        changed,
    })
}

/// Enable one already-prevalidated plugin without following its dependency
/// chain. Re-reads the installed view so sequential steps see the previously
/// written `plugins.yaml` order.
fn enable_single_plugin(game_dir: &Path, name: &str) -> Result<EnableReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let plugin = view
        .plugin(name)
        .ok_or_else(|| InstallerError::PluginNotInstalled {
            name: name.to_string(),
        })?;
    let manifest = require_plugin_manifest(plugin)?.clone();
    ensure_core_compatible(
        core.rextcore_compat_version,
        manifest.rextcore_compat_version,
        &manifest.name,
    )?;
    ensure_original_exe_matches(&manifest, core)?;
    check_dependencies_enabled(&manifest, &view)?;
    check_conflicts(&manifest, &view)?;

    let already_enabled = view
        .enabled
        .iter()
        .any(|enabled| names_conflict(enabled, &plugin.name));
    let order = if already_enabled {
        view.enabled.clone()
    } else {
        compute_enable_order(&view, plugin, &manifest)?
    };
    if !already_enabled {
        write_plugins_yaml(&game_dir.join(PLUGINS_YAML_REL), &order)?;
    }
    Ok(EnableReport {
        name: plugin.name.clone(),
        status: PluginStatus::Enabled,
        enabled: order,
        changed: !already_enabled,
    })
}

/// Disable one sub-plugin (spec §9.10).
///
/// Other enabled plugins depending on it block the action unless `cascade` is
/// `true`, in which case the reverse dependency closure is removed as well.
pub fn disable_subplugin(
    game_dir: &Path,
    name: &str,
    cascade: bool,
) -> Result<DisableReport, InstallerError> {
    validate_name(name).map_err(|reason| InstallerError::InvalidName {
        name: name.to_string(),
        reason,
    })?;
    let view = read_installed_view(game_dir)?;
    let plugin = view
        .plugin(name)
        .ok_or_else(|| InstallerError::PluginNotInstalled {
            name: name.to_string(),
        })?;
    let canonical = plugin.name.clone();
    let enabled = view.enabled.clone();
    if !enabled
        .iter()
        .any(|entry| names_conflict(entry, &canonical))
    {
        return Ok(DisableReport {
            name: canonical,
            status: PluginStatus::Installed,
            enabled,
            cascaded: Vec::new(),
            removed: Vec::new(),
            changed: false,
        });
    }

    let dependents = direct_enabled_dependents(&view, &canonical);
    let mut removed: Vec<String> = vec![canonical.clone()];
    let cascaded = if dependents.is_empty() {
        Vec::new()
    } else if !cascade {
        return Err(InstallerError::RequiredByEnabled {
            name: canonical,
            dependents,
        });
    } else {
        let closure = dependency_closure_for_disable(&view, &canonical);
        let cascaded: Vec<String> = enabled
            .iter()
            .filter(|entry| {
                !names_conflict(entry, &canonical)
                    && closure
                        .iter()
                        .any(|removed_name| names_conflict(removed_name, entry))
            })
            .cloned()
            .collect();
        removed.extend(cascaded.iter().cloned());
        cascaded
    };

    let remaining: Vec<String> = enabled
        .iter()
        .filter(|entry| {
            !removed
                .iter()
                .any(|removed_name| names_conflict(removed_name, entry))
        })
        .cloned()
        .collect();
    let mut removal_order = cascaded.clone();
    removal_order.push(canonical.clone());
    write_plugins_yaml(&game_dir.join(PLUGINS_YAML_REL), &remaining)?;
    Ok(DisableReport {
        name: canonical,
        status: PluginStatus::Installed,
        enabled: remaining,
        cascaded,
        removed: removal_order,
        changed: true,
    })
}

/// Uninstall one sub-plugin (spec §9.12 subset).
///
/// The plugin does not need to be disabled first: its `plugins.yaml` entry is
/// dropped as part of the uninstall. Enabled dependents block the action with
/// [`InstallerError::DependentsEnabled`] unless `force` is `true`, in which
/// case they are uninstalled first, farthest dependents first. Dependents that
/// are installed but not enabled are left in place and report the missing
/// dependency when enabled later. `Configs/<name>/` is kept unless
/// `remove_config` is `true`, which also applies to the cascaded dependents;
/// `Logs/<name>/` and `.rext-manager/defaults/<name>/` are always kept.
pub fn uninstall_subplugin(
    game_dir: &Path,
    name: &str,
    remove_config: bool,
    force: bool,
) -> Result<UninstallReport, InstallerError> {
    validate_name(name).map_err(|reason| InstallerError::InvalidName {
        name: name.to_string(),
        reason,
    })?;
    let view = read_installed_view(game_dir)?;
    let plugin = view
        .plugin(name)
        .ok_or_else(|| InstallerError::PluginNotInstalled {
            name: name.to_string(),
        })?;
    let canonical = plugin.name.clone();
    let enabled_dependents = direct_enabled_dependents(&view, &canonical);
    if !enabled_dependents.is_empty() && !force {
        return Err(InstallerError::DependentsEnabled {
            name: canonical,
            dependents: enabled_dependents,
        });
    }

    // Farthest dependents first, the requested plugin last.
    let removal_order = if enabled_dependents.is_empty() {
        vec![canonical]
    } else {
        let closure = dependency_closure_for_disable(&view, &canonical);
        reverse_dependency_closure_order(&view, &canonical, &closure)
    };

    // Disable semantics before any file is deleted: an enabled entry must
    // never point at a directory that is already gone.
    let remaining: Vec<String> = view
        .enabled
        .iter()
        .filter(|entry| {
            !removal_order
                .iter()
                .any(|removed| names_conflict(removed, entry))
        })
        .cloned()
        .collect();
    if remaining != view.enabled {
        write_plugins_yaml(&game_dir.join(PLUGINS_YAML_REL), &remaining)?;
    }

    let Some((target, dependents)) = removal_order.split_last() else {
        return Err(InstallerError::PluginNotInstalled {
            name: name.to_string(),
        });
    };
    let mut cascaded = Vec::with_capacity(dependents.len());
    for dependent in dependents {
        let report = uninstall_plugin_files(game_dir, dependent, remove_config)?;
        cascaded.push(report.name);
    }
    let mut report = uninstall_plugin_files(game_dir, target, remove_config)?;
    report.cascaded = cascaded;
    Ok(report)
}

/// Delete one installed plugin's files (spec §9.12 steps 3–6).
fn uninstall_plugin_files(
    game_dir: &Path,
    name: &str,
    remove_config: bool,
) -> Result<UninstallReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let plugin = view
        .plugin(name)
        .ok_or_else(|| InstallerError::PluginNotInstalled {
            name: name.to_string(),
        })?;
    let canonical = plugin.name.clone();

    let plugin_dir_rel = format!("{SUBPLUGINS_REL}/{canonical}");
    let config_dir_rel = format!("{CONFIGS_REL}/{canonical}");
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{canonical}");
    let plugin_dir = game_dir.join(&plugin_dir_rel);
    let config_dir = game_dir.join(&config_dir_rel);
    let defaults_dir = game_dir.join(&defaults_dir_rel);
    let config_exists = path_exists(&config_dir)?;
    let defaults_exists = path_exists(&defaults_dir)?;
    ensure_directory_if_present(game_dir, &plugin_dir_rel)?;
    let config_removed = remove_config && config_exists;
    if config_removed {
        ensure_directory_if_present(game_dir, &config_dir_rel)?;
    }
    if defaults_exists {
        ensure_directory_if_present(game_dir, &defaults_dir_rel)?;
    }

    let mut transaction = Transaction::begin(game_dir)?;
    // §9.12 step 3: resolve owned `gameFiles` before the plugin directory goes.
    let owned_game_files: Vec<FileEntry> = plugin
        .manifest
        .as_ref()
        .map(|manifest| manifest.files.game_files.clone())
        .unwrap_or_default();
    let (game_files, game_files_backup_retained) =
        uninstall_game_files(&mut transaction, game_dir, &canonical, &owned_game_files)?;
    transaction.delete_path(&plugin_dir_rel)?;
    if config_removed {
        transaction.delete_path(&config_dir_rel)?;
    }
    if defaults_exists {
        // §9.12 step 6: the native template record is owned by the plugin.
        transaction.delete_path(&defaults_dir_rel)?;
    }
    transaction.commit()?;

    let view_after = read_installed_view(game_dir)?;
    if view_after.plugin(&canonical).is_some() {
        let cause = InstallerError::VerificationFailed {
            path: plugin_dir_rel.clone(),
            expected: "absent".to_string(),
            actual: "present".to_string(),
        };
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(UninstallReport {
        name: canonical.clone(),
        removed_plugin_dir: plugin_dir,
        removed_config_dir: config_removed.then_some(config_dir),
        retained_config_dir: (!config_removed && config_exists)
            .then_some(game_dir.join(config_dir_rel)),
        removed_defaults_dir: defaults_exists.then_some(defaults_dir),
        cascaded: Vec::new(),
        game_files,
        game_files_backup_retained,
        txid: transaction.txid().to_string(),
        backup_dir: transaction.backup_dir(),
    })
}

// ---------------------------------------------------------------------------
// RExtCore lifecycle (spec §9.4–§9.7)
//
// RExtCore update (spec §9.6) is deliberately not implemented here: it needs
// coordinated old/new package fixtures and belongs to the real-game validation
// phase. Installing over an existing core is only allowed as a same-version,
// same-original reinstall; anything else is rejected up front.
// ---------------------------------------------------------------------------

/// Install RExtCore from a `kind: core` package (spec §9.4).
///
/// Steps: classify the current EXE (§8.5) and pick the patch baseline, apply
/// `patchInfo` (§8.2), write the four VERSIONINFO tags (§8.4), backfill the
/// §8.3 fingerprint into the installed manifest, install the core files,
/// generate `ogre_init.cfg` (§5.1) and create an empty `plugins.yaml` on first
/// install (§9.4 step 12). Everything goes through one [`Transaction`].
pub fn install_rext_core(
    game_dir: &Path,
    package_path: &Path,
) -> Result<CoreInstallReport, InstallerError> {
    let package = validate_package(package_path)?;
    let manifest = package.manifest.clone();
    if manifest.kind != ManifestKind::Core {
        return Err(InstallerError::PackageNotCore {
            kind: manifest.kind,
        });
    }
    if manifest.name != "RExtCore" || manifest.entry_dll != "RExtCore.dll" {
        return Err(InstallerError::CoreIdentityInvalid {
            name: manifest.name.clone(),
            entry_dll: manifest.entry_dll.clone(),
        });
    }
    let installed_core = check_reinstall_only(game_dir, &manifest)?;

    let original_sha256 = manifest.original_info.original_exe_sha256;
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;
    // §9.4 steps 5–7: patch, tags, fingerprint. Fetched before the identity
    // match so the fingerprint-basis branch can use the declared value.
    let patch = core_replacement(&manifest)?;
    // The packager ships the core manifest with `patchedSectionFingerprint:
    // null`; the backfilled value lives in the installed manifest, so a
    // repair reinstall over an existing tree falls back to that record.
    let declared_fingerprint = patch.patched_section_fingerprint.or_else(|| {
        installed_core
            .as_ref()
            .and_then(|installed| core_replacement(installed).ok())
            .and_then(|replacement| replacement.patched_section_fingerprint)
    });
    let identity = classify_exe(&exe_bytes, original_sha256)?;
    let (baseline, write_original_backup) = match identity {
        ExeIdentity::Original => {
            // Guard against `identify_exe` semantics drifting: the original
            // branch must hash to `originalExeSha256` before anything writes.
            let actual = Sha256Hex::from_bytes(sha256_bytes(&exe_bytes));
            if actual != original_sha256 {
                return Err(InstallerError::VerificationFailed {
                    path: GAME_EXE_REL.to_string(),
                    expected: original_sha256.to_string(),
                    actual: actual.to_string(),
                });
            }
            (exe_bytes.clone(), true)
        }
        ExeIdentity::Managed(tags) => {
            if tags.original_sha256_hash() != Some(original_sha256) {
                return Err(InstallerError::ExeUnknown {
                    path: GAME_EXE_REL.to_string(),
                    detail: "managed EXE OriginalSha256 tag does not match the package \
                             originalExeSha256"
                        .to_string(),
                });
            }
            (
                read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
                false,
            )
        }
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, original_sha256, declared_fingerprint) =>
        {
            // The digest does not match `originalExeSha256` and there are no
            // VERSIONINFO tags, but the §8.3 section fingerprint equals the
            // declared `patchedSectionFingerprint` — the pristine build the
            // patch table targets (e.g. the shipped plugin test tree). The
            // untagged build becomes the patch baseline and the backup.
            (exe_bytes.clone(), true)
        }
        ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "no known original hash, no complete VERSIONINFO tags, and the \
                         section fingerprint does not match the declared \
                         patchedSectionFingerprint"
                    .to_string(),
            })
        }
    };
    let patched = apply_patch(
        &baseline,
        &patch
            .writes
            .iter()
            .map(|write| (write.foa, write.bytes.clone()))
            .collect::<Vec<_>>(),
    )?;
    let section_fingerprint = section_fingerprint(&patched)?;
    if let Some(expected) = patch.patched_section_fingerprint {
        if expected != section_fingerprint {
            return Err(InstallerError::FingerprintMismatch {
                expected,
                actual: section_fingerprint,
            });
        }
    }
    let tags = build_core_tags(&manifest, section_fingerprint);
    let exe_out = add_version_resource(&patched, &tags)?;

    // §9.4 step 7: backfill `patchedSectionFingerprint` into the installed
    // manifest, keeping comments and layout (§8.2 rule 6).
    // §8.5 step 3: the pristine EXE backup is deliberately written *outside*
    // the transaction journal — a rollback must never delete the only copy of
    // the original executable.
    if write_original_backup {
        persist_original_backup(game_dir, &baseline, original_sha256, declared_fingerprint)?;
    }
    let mut transaction = Transaction::begin(game_dir)?;
    let staged = stage_package(&transaction, package_path, &manifest)?;
    let backfilled = backfill_patched_section_fingerprint(
        &staged.manifest_bytes,
        GAME_EXE_REL,
        &section_fingerprint,
    )?;
    let backfilled_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backfilled));

    // A reinstall replaces the whole core directory (spec §9.4 step 13).
    if path_exists(&game_dir.join(CORE_REL))? {
        transaction.delete_path(CORE_REL)?;
    }

    // The EXE is replaced first so a late failure exercises the full journal
    // rollback over an already written executable.
    let exe_staged = transaction.stage_bytes("installed/rwr_game.exe", &exe_out)?;
    transaction.replace_file(
        GAME_EXE_REL,
        &exe_staged,
        Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
    )?;

    for file in &staged.files {
        if file.section == FileSection::Plugin {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        }
    }
    let ConfigPlan {
        installed: config_installed,
        merged: config_merged,
        preserved: config_preserved,
    } = plan_config_files(
        &mut transaction,
        game_dir,
        &manifest.name,
        manifest.version,
        &staged.files,
    )?;

    let manifest_staged = transaction.stage_bytes("installed/manifest.yaml", &backfilled)?;
    transaction.replace_file(
        &format!("{CORE_REL}/manifest.yaml"),
        &manifest_staged,
        backfilled_sha256,
    )?;
    let ogre_staged = transaction.stage_bytes("installed/ogre_init.cfg", OGRE_INIT_CFG_CONTENT)?;
    transaction.replace_file(
        OGRE_INIT_CFG_REL,
        &ogre_staged,
        Sha256Hex::from_bytes(sha256_bytes(OGRE_INIT_CFG_CONTENT)),
    )?;

    // §9.4 step 12: an empty `plugins.yaml` on first install only.
    let plugins_yaml_created = !path_exists(&game_dir.join(PLUGINS_YAML_REL))?;
    if plugins_yaml_created {
        let content = render_plugins_yaml(&[]);
        let staged_yaml = transaction.stage_bytes("installed/plugins.yaml", content.as_bytes())?;
        transaction.replace_file(
            PLUGINS_YAML_REL,
            &staged_yaml,
            Sha256Hex::from_bytes(sha256_bytes(content.as_bytes())),
        )?;
    }

    // §9.4 step 10.
    let logs_dir_rel = format!("{LOGS_REL}/{}", manifest.name);
    ensure_directory_if_present(game_dir, &logs_dir_rel)?;
    transaction.create_dir(&logs_dir_rel)?;

    let game_files = install_game_files(&mut transaction, game_dir, &manifest.name, &staged.files)?;
    transaction.commit()?;

    // §9.3 step 7 plus the §9.4 acceptance: the written EXE must classify as a
    // managed modification carrying exactly the written tags.
    if let Err(cause) = verify_core_exe(&exe_path, original_sha256, &tags, section_fingerprint) {
        return Err(transaction.rollback_after_commit(cause));
    }
    let status = match read_installed_view(game_dir) {
        Ok(view) => view
            .core
            .map(|core| core.status)
            .unwrap_or(CoreStatus::Installed),
        Err(cause) => return Err(transaction.rollback_after_commit(cause.into())),
    };

    Ok(CoreInstallReport {
        name: manifest.name.clone(),
        version: manifest.version,
        status,
        txid: transaction.txid().to_string(),
        core_dir: game_dir.join(CORE_REL),
        exe_path,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
        section_fingerprint,
        original_backup: game_dir.join(ORIGINAL_EXE_BACKUP_REL),
        ogre_init_path: game_dir.join(OGRE_INIT_CFG_REL),
        plugins_yaml_created,
        config_installed,
        config_merged,
        config_preserved,
        game_files,
        backup_dir: transaction.backup_dir(),
    })
}

/// Update RExtCore with a package of the same game baseline (spec §9.6).
///
/// Same-baseline only: the package must declare the `originalExeSha256` the
/// installed core targets. A package for another game build (for example after
/// a Steam update) is rejected with [`InstallerError::ExeBaselineChanged`];
/// cross-baseline updates are a separate feature. The installed version must
/// differ from the package version — the same version is
/// [`InstallerError::CoreUpdateSameVersion`] (reinstall / repair is the right
/// flow) — while a lower package version is an explicitly allowed downgrade.
///
/// The EXE baseline is resolved from the live executable (spec §9.6 step 3):
///
/// | current `rwr_game.exe` | update branch | EXE effect |
/// |---|---|---|
/// | managed modification for the installed original | active | re-patched from the pristine backup |
/// | pristine original (digest match) | disabled | untouched |
/// | pristine build (section fingerprint match) | disabled | untouched |
/// | anything else | — | [`InstallerError::ExeUnknown`] |
///
/// Every enabled sub-plugin is pre-checked against the package's
/// `rextcoreCompatVersion` before a byte is written; one incompatible entry
/// blocks the whole update and names the offenders (spec §9.6 steps 4–6). The
/// transaction backs up the old core directory, replaces its files, merges the
/// package defaults into the existing native configuration (§9.13) and leaves
/// `Configs/RExtCore`, `Logs/RExtCore` and `plugins.yaml` untouched (spec
/// §9.6 step 11 / step 12). An active core gets the canonical
/// `ogre_init.cfg`; a disabled core keeps its own loader configuration and
/// stays disabled (spec §9.6 last paragraph).
pub fn update_rext_core(
    game_dir: &Path,
    package_path: &Path,
) -> Result<CoreUpdateReport, InstallerError> {
    let package = validate_package(package_path)?;
    let manifest = package.manifest.clone();
    if manifest.kind != ManifestKind::Core {
        return Err(InstallerError::PackageNotCore {
            kind: manifest.kind,
        });
    }
    if manifest.name != "RExtCore" || manifest.entry_dll != "RExtCore.dll" {
        return Err(InstallerError::CoreIdentityInvalid {
            name: manifest.name.clone(),
            entry_dll: manifest.entry_dll.clone(),
        });
    }

    let view = read_installed_view(game_dir)?;
    let core = require_update_core(&view)?;
    // A same-version package is a repair reinstall, matching the install
    // command's semantics: rerunning the full update flow is idempotent for
    // the core directory (files replace to the same content, user config and
    // plugins.yaml untouched), so it no longer errors (user feedback: the
    // "install from file" path already accepted the same version).
    let installed_original = core.original_info.original_exe_sha256;
    let new_original = manifest.original_info.original_exe_sha256;
    if installed_original != new_original {
        return Err(InstallerError::ExeBaselineChanged {
            installed: installed_original,
            declared: new_original,
            backup: None,
        });
    }

    // §9.6 steps 4–6: no write may happen before every enabled sub-plugin is
    // known to stay compatible with the new core.
    let incompatible = incompatible_enabled_plugins(&view, &manifest)?;
    if !incompatible.is_empty() {
        return Err(InstallerError::CoreUpdateIncompatiblePlugins {
            plugins: incompatible,
        });
    }

    let patch = core_replacement(&manifest)?;
    // The packager ships `patchedSectionFingerprint: null`; the backfilled
    // value of the installed manifest describes the same game build, so it is
    // the fallback identity basis (§8.2 rule 6).
    let declared_fingerprint = patch
        .patched_section_fingerprint
        .or(core_replacement(core)?.patched_section_fingerprint);
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;
    let writes = patch
        .writes
        .iter()
        .map(|write| (write.foa, write.bytes.clone()))
        .collect::<Vec<_>>();

    // §9.6 step 3: the live EXE selects the branch. A managed modification is
    // re-patched from the pristine backup (the live file itself may be
    // corrupted); the pristine build is the disabled state.
    let active = match classify_exe(&exe_bytes, new_original)? {
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(new_original) => true,
        ExeIdentity::Managed(_) => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "managed EXE OriginalSha256 tag does not match the installed \
                         originalExeSha256"
                    .to_string(),
            })
        }
        ExeIdentity::Original => false,
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, new_original, declared_fingerprint) =>
        {
            // Fingerprint-basis pristine build (e.g. the shipped plugin test
            // tree, whose EXE digest differs from the declared original).
            false
        }
        ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "no known original hash, no complete VERSIONINFO tags, and the \
                         section fingerprint does not match the declared \
                         patchedSectionFingerprint"
                    .to_string(),
            })
        }
    };

    let (exe_out, section_fingerprint) = if active {
        // §9.6 steps 3 and 8: the pristine backup is the patch input, never
        // the live executable.
        let backup_path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
        let baseline = fs::read(&backup_path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => InstallerError::OriginalBackupMissing {
                path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            },
            _ => io_error(format!("read {}", backup_path.display()), error),
        })?;
        if !exe_matches_declared_build(&baseline, new_original, declared_fingerprint) {
            let actual = Sha256Hex::from_bytes(sha256_bytes(&baseline));
            return Err(InstallerError::ExeBaselineChanged {
                installed: installed_original,
                declared: new_original,
                backup: Some(actual),
            });
        }
        let patched = apply_patch(&baseline, &writes)?;
        let fingerprint = section_fingerprint(&patched)?;
        if let Some(expected) = patch.patched_section_fingerprint {
            if expected != fingerprint {
                return Err(InstallerError::FingerprintMismatch {
                    expected,
                    actual: fingerprint,
                });
            }
        }
        let tags = build_core_tags(&manifest, fingerprint);
        let exe_final = add_version_resource(&patched, &tags)?;
        (Some((exe_final, tags)), fingerprint)
    } else {
        // §9.6 last paragraph: a disabled core keeps its EXE. The patch is
        // applied in memory only, so the new manifest can be backfilled with
        // the patched-build fingerprint.
        let patched = apply_patch(&exe_bytes, &writes)?;
        let fingerprint = section_fingerprint(&patched)?;
        if let Some(expected) = patch.patched_section_fingerprint {
            if expected != fingerprint {
                return Err(InstallerError::FingerprintMismatch {
                    expected,
                    actual: fingerprint,
                });
            }
        }
        (None, fingerprint)
    };

    let mut transaction = Transaction::begin(game_dir)?;
    let staged = stage_package(&transaction, package_path, &manifest)?;
    let backfilled = backfill_patched_section_fingerprint(
        &staged.manifest_bytes,
        GAME_EXE_REL,
        &section_fingerprint,
    )?;
    let backfilled_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backfilled));

    // §9.6 step 11: a disabled core keeps its own loader configuration byte
    // for byte; the canonical active content is written further below.
    let preserved_ogre = if active {
        None
    } else {
        let ogre_path = game_dir.join(OGRE_INIT_CFG_REL);
        match fs::read(&ogre_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(format!("read {}", ogre_path.display()), error)),
        }
    };

    // §9.6 step 7: the whole old core directory is backed up and removed by
    // this same transaction, so a late failure restores it exactly.
    if path_exists(&game_dir.join(CORE_REL))? {
        transaction.delete_path(CORE_REL)?;
    }

    // The EXE is replaced first so a late failure exercises the full journal
    // rollback over an already written executable.
    if let Some((exe_final, _)) = &exe_out {
        let exe_staged = transaction.stage_bytes("updated/rwr_game.exe", exe_final)?;
        transaction.replace_file(
            GAME_EXE_REL,
            &exe_staged,
            Sha256Hex::from_bytes(sha256_bytes(exe_final)),
        )?;
    }
    for file in &staged.files {
        if file.section == FileSection::Plugin {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        }
    }
    let ConfigPlan { .. } = plan_config_files(
        &mut transaction,
        game_dir,
        &manifest.name,
        manifest.version,
        &staged.files,
    )?;
    let manifest_staged = transaction.stage_bytes("updated/manifest.yaml", &backfilled)?;
    transaction.replace_file(
        &format!("{CORE_REL}/manifest.yaml"),
        &manifest_staged,
        backfilled_sha256,
    )?;
    let ogre_bytes = if active {
        Some(OGRE_INIT_CFG_CONTENT.to_vec())
    } else {
        preserved_ogre
    };
    if let Some(ogre_bytes) = ogre_bytes {
        let ogre_staged = transaction.stage_bytes("updated/ogre_init.cfg", &ogre_bytes)?;
        transaction.replace_file(
            OGRE_INIT_CFG_REL,
            &ogre_staged,
            Sha256Hex::from_bytes(sha256_bytes(&ogre_bytes)),
        )?;
    }

    // The runtime log directory lives outside the core directory and survives
    // the update (spec §9.6 step 11).
    let logs_dir_rel = format!("{LOGS_REL}/{}", manifest.name);
    ensure_directory_if_present(game_dir, &logs_dir_rel)?;
    transaction.create_dir(&logs_dir_rel)?;

    install_game_files(&mut transaction, game_dir, &manifest.name, &staged.files)?;
    transaction.commit()?;

    if let Some((_, tags)) = &exe_out {
        if let Err(cause) = verify_core_exe(&exe_path, new_original, tags, section_fingerprint) {
            return Err(transaction.rollback_after_commit(cause));
        }
    }
    let expected_status = if active {
        CoreStatus::Active
    } else {
        CoreStatus::Disabled
    };
    let status = match read_installed_view(game_dir) {
        Ok(updated) => updated.core.as_ref().and_then(|core| {
            let installed = core.manifest.as_ref()?;
            (core.status == expected_status && installed.version == manifest.version)
                .then_some(core.status)
        }),
        Err(cause) => return Err(transaction.rollback_after_commit(cause.into())),
    };
    let Some(status) = status else {
        return Err(
            transaction.rollback_after_commit(InstallerError::VerificationFailed {
                path: format!("{CORE_REL}/manifest.yaml"),
                expected: format!(
                    "installed RExtCore {} with status {expected_status:?}",
                    manifest.version
                ),
                actual: "installed state does not match the committed update".to_string(),
            }),
        );
    };

    let exe_sha256 = match &exe_out {
        Some((exe_final, _)) => Sha256Hex::from_bytes(sha256_bytes(exe_final)),
        None => Sha256Hex::from_bytes(sha256_bytes(&exe_bytes)),
    };
    Ok(CoreUpdateReport {
        from_version: core.version,
        to_version: manifest.version,
        status,
        exe_changed: active,
        exe_sha256,
        section_fingerprint,
        txid: transaction.txid().to_string(),
        backup_dir: transaction.backup_dir(),
    })
}

/// Enable RExtCore: bring the game EXE back to the patched state (spec §9.5).
///
/// The patch input is the pristine backup while the EXE is currently patched
/// (a managed modification), and the EXE itself while it is still the declared
/// pristine build — a shipped tree may carry no backup at all, in which case
/// enabling also backfills the backup for later toggles. Enabling an already
/// active core is a no-op (`changed = false`).
pub fn enable_rext_core(game_dir: &Path) -> Result<CoreToggleReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;
    let patch = core_replacement(core)?;
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;

    // §9.5 step 4: refuse to write the EXE while an enabled sub-plugin is
    // incompatible with the current core.
    check_enabled_plugins_compatible(&view, core)?;

    // Baseline resolution first: only a currently patched EXE needs the
    // pristine backup; the declared pristine build is patched in place and
    // also backfills the backup (spec §9.5 step 2, fingerprint-basis form).
    let baseline = {
        let identity = classify_exe(&exe_bytes, original_sha256)?;
        match identity {
            ExeIdentity::Managed(tags)
                if tags.original_sha256_hash() == Some(original_sha256)
                    && patch.patched_section_fingerprint.is_some()
                    && tags.section_fingerprint
                        == patch
                            .patched_section_fingerprint
                            .as_ref()
                            .map(|fingerprint| fingerprint.to_string()) =>
            {
                return Ok(CoreToggleReport {
                    status: CoreStatus::Active,
                    changed: false,
                    exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_bytes)),
                    section_fingerprint: patch
                        .patched_section_fingerprint
                        .expect("no-op arm requires a declared patchedSectionFingerprint"),
                    txid: None,
                    backup_dir: None,
                });
            }
            ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => {
                // Currently patched: the pristine backup is the patch input.
                read_original_backup(game_dir, original_sha256, declared_fingerprint)?
            }
            ExeIdentity::Original => {
                // Digest-declared original: patch in place and make sure the
                // backup exists for later toggles (idempotent).
                persist_original_backup(
                    game_dir,
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                )?;
                exe_bytes.clone()
            }
            ExeIdentity::Unknown
                if exe_matches_declared_build(
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                ) =>
            {
                // Fingerprint-basis pristine build (e.g. a shipped tree
                // without a backup): patch in place and backfill the backup.
                persist_original_backup(
                    game_dir,
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                )?;
                exe_bytes.clone()
            }
            ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
                return Err(InstallerError::ExeUnknown {
                    path: GAME_EXE_REL.to_string(),
                    detail: "the game EXE is not the known original nor a matching managed \
                             modification"
                        .to_string(),
                })
            }
        }
    };

    let patched = apply_patch(
        &baseline,
        &patch
            .writes
            .iter()
            .map(|write| (write.foa, write.bytes.clone()))
            .collect::<Vec<_>>(),
    )?;
    let section_fingerprint = section_fingerprint(&patched)?;
    if let Some(expected) = patch.patched_section_fingerprint {
        if expected != section_fingerprint {
            return Err(InstallerError::FingerprintMismatch {
                expected,
                actual: section_fingerprint,
            });
        }
    }

    // §9.5 steps 3 and 5: re-patch, write tags and restore `ogre_init.cfg`.
    let tags = build_core_tags(core, section_fingerprint);
    let exe_out = add_version_resource(&patched, &tags)?;
    let mut transaction = Transaction::begin(game_dir)?;
    let exe_staged = transaction.stage_bytes("enabled/rwr_game.exe", &exe_out)?;
    transaction.replace_file(
        GAME_EXE_REL,
        &exe_staged,
        Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
    )?;
    let ogre_staged = transaction.stage_bytes("enabled/ogre_init.cfg", OGRE_INIT_CFG_CONTENT)?;
    transaction.replace_file(
        OGRE_INIT_CFG_REL,
        &ogre_staged,
        Sha256Hex::from_bytes(sha256_bytes(OGRE_INIT_CFG_CONTENT)),
    )?;
    transaction.commit()?;

    if let Err(cause) = verify_core_exe(&exe_path, original_sha256, &tags, section_fingerprint) {
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreToggleReport {
        status: CoreStatus::Active,
        changed: true,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
        section_fingerprint,
        txid: Some(transaction.txid().to_string()),
        backup_dir: transaction.backup_dir(),
    })
}

/// Disable RExtCore: restore the pristine EXE from the backup (spec §9.5).
///
/// Every enabled sub-plugin is disabled first (dependents before their
/// dependencies, spec §9.9), so one action leaves `plugins.yaml` empty and the
/// core disabled instead of the contradictory "core disabled, plugins enabled"
/// state. RExtCore files, sub-plugin files and configuration are kept so the
/// core can be enabled again.
pub fn disable_rext_core(game_dir: &Path) -> Result<CoreToggleReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;

    let exe_bytes = read_game_exe(game_dir)?;
    let exe_fingerprint = section_fingerprint(&exe_bytes)?;
    // Classify before touching the backup: the declared pristine build —
    // with or without a backup present — is already in the disabled EXE
    // state, so disabling is a no-op there. Only a currently patched EXE
    // needs the pristine backup to restore (its absence is a genuine error
    // in that case).
    let backup = match classify_exe(&exe_bytes, original_sha256)? {
        ExeIdentity::Original => None,
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, original_sha256, declared_fingerprint) =>
        {
            None
        }
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => Some(
            read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
        ),
        ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "the game EXE is not the known original nor a matching managed \
                         modification"
                    .to_string(),
            })
        }
    };
    // The EXE state is usable: disable the sub-plugins before the core.
    disable_all_enabled_plugins(game_dir)?;
    let Some(backup) = backup else {
        return disable_no_op_report(game_dir, &exe_bytes, exe_fingerprint);
    };
    let backup_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backup));

    let mut transaction = Transaction::begin(game_dir)?;
    let exe_staged = transaction.stage_bytes("disabled/rwr_game.exe", &backup)?;
    transaction.replace_file(GAME_EXE_REL, &exe_staged, backup_sha256)?;
    // The pristine executable reads the game-root `ogre_init.cfg`
    // independently of the patched one; leave no load source behind (§9.5).
    comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    transaction.commit()?;

    let restored =
        read_game_exe(game_dir).map_err(|cause| transaction.rollback_after_commit(cause))?;
    if !exe_matches_declared_build(&restored, original_sha256, declared_fingerprint) {
        let cause = InstallerError::VerificationFailed {
            path: GAME_EXE_REL.to_string(),
            expected: format!(
                "the declared game build (digest {original_sha256} or fingerprint \
                 {})",
                declared_fingerprint
                    .as_ref()
                    .map(|fingerprint| fingerprint.to_string())
                    .unwrap_or_else(|| "<none>".to_string())
            ),
            actual: Sha256Hex::from_bytes(sha256_bytes(&restored)).to_string(),
        };
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreToggleReport {
        status: CoreStatus::Disabled,
        changed: true,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&restored)),
        section_fingerprint: section_fingerprint(&restored)?,
        txid: Some(transaction.txid().to_string()),
        backup_dir: transaction.backup_dir(),
    })
}

/// Queue a transaction operation that comments out the `Plugin=RExtCore`
/// line in the game-root `ogre_init.cfg` — the pristine executable's plugin
/// list, read independently of the patched executable. Without this, a
/// disabled or uninstalled core would still load on machines where that
/// line exists (manual deployments, older toolboxes). Returns whether the
/// content changed; a missing file or absent line is a no-op.
fn comment_external_core_load_in_transaction(
    transaction: &mut Transaction,
    game_dir: &Path,
) -> Result<bool, InstallerError> {
    let path = game_dir.join(GAME_ROOT_OGRE_INIT_REL);
    let Ok(content) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    let Some(commented) = comment_external_core_load_line(&content) else {
        return Ok(false);
    };
    let staged = transaction.stage_bytes("disabled/ogre_init.cfg", commented.as_bytes())?;
    transaction.replace_file(
        GAME_ROOT_OGRE_INIT_REL,
        &staged,
        Sha256Hex::from_bytes(sha256_bytes(commented.as_bytes())),
    )?;
    Ok(true)
}

/// No-op disable on an already pristine EXE: the EXE needs no restore, but
/// the game-root `ogre_init.cfg` may still enable `Plugin=RExtCore` for the
/// pristine executable (manual deployments, older toolboxes) — comment that
/// line inside its own transaction so the disabled state holds (§9.5).
fn disable_no_op_report(
    game_dir: &Path,
    exe_bytes: &[u8],
    exe_fingerprint: Sha256Hex,
) -> Result<CoreToggleReport, InstallerError> {
    let mut transaction = Transaction::begin(game_dir)?;
    let ogre_commented = comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    if ogre_commented {
        transaction.commit()?;
        Ok(CoreToggleReport {
            status: CoreStatus::Disabled,
            changed: false,
            exe_sha256: Sha256Hex::from_bytes(sha256_bytes(exe_bytes)),
            section_fingerprint: exe_fingerprint,
            txid: Some(transaction.txid().to_string()),
            backup_dir: transaction.backup_dir(),
        })
    } else {
        drop(transaction);
        Ok(CoreToggleReport {
            status: CoreStatus::Disabled,
            changed: false,
            exe_sha256: Sha256Hex::from_bytes(sha256_bytes(exe_bytes)),
            section_fingerprint: exe_fingerprint,
            txid: None,
            backup_dir: None,
        })
    }
}

/// Uninstall RExtCore (spec §9.7).
///
/// Requires an empty `plugins.yaml` enabled list. A managed EXE modification
/// is reverted to the pristine original. `RExtPlugins/RExtCore/` (which hosts
/// `manifest.yaml` and `ogre_init.cfg`) and `plugins.yaml` are removed;
/// sub-plugin directories stay. User configuration, runtime logs and the
/// pristine EXE backup are kept unless `remove_config` is set (spec §9.7
/// step 4); the backup is deliberately kept by default so the core can be
/// reinstalled without a Steam verification.
pub fn uninstall_rext_core(
    game_dir: &Path,
    remove_config: bool,
) -> Result<CoreUninstallReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_core_manifest(&view)?;
    if !view.enabled.is_empty() {
        return Err(InstallerError::CoreUninstallHasEnabledPlugins {
            plugins: view.enabled.clone(),
        });
    }
    let config_dir_rel = format!("{CONFIGS_REL}/{}", core.name);
    let logs_dir_rel = format!("{LOGS_REL}/{}", core.name);
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{}", core.name);
    let config_exists = path_exists(&game_dir.join(&config_dir_rel))?;
    let logs_exists = path_exists(&game_dir.join(&logs_dir_rel))?;
    let defaults_exists = path_exists(&game_dir.join(&defaults_dir_rel))?;
    let removed_ogre_init = path_exists(&game_dir.join(OGRE_INIT_CFG_REL))?;
    let plugins_yaml_exists = path_exists(&game_dir.join(PLUGINS_YAML_REL))?;

    // §9.7 step 2: a pristine EXE needs no restore and therefore no backup.
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;
    let restore_bytes = match classify_exe(&read_game_exe(game_dir)?, original_sha256)? {
        ExeIdentity::Original => None,
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => Some(
            read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
        ),
        ExeIdentity::Unknown
            if {
                let bytes = read_game_exe(game_dir)?;
                exe_matches_declared_build(&bytes, original_sha256, declared_fingerprint)
            } =>
        {
            None
        }
        ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "the game EXE is not the known original nor a matching managed \
                         modification"
                    .to_string(),
            })
        }
    };
    let exe_restored = restore_bytes.is_some();

    let mut transaction = Transaction::begin(game_dir)?;
    if let Some(backup) = &restore_bytes {
        let backup_sha256 = Sha256Hex::from_bytes(sha256_bytes(backup));
        let exe_staged = transaction.stage_bytes("uninstalled/rwr_game.exe", backup)?;
        transaction.replace_file(GAME_EXE_REL, &exe_staged, backup_sha256)?;
    }
    // The pristine executable reads the game-root `ogre_init.cfg`
    // independently of the patched one; after an uninstall no load source
    // may survive (§9.7).
    comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    let (game_files, game_files_backup_retained) = uninstall_game_files(
        &mut transaction,
        game_dir,
        &core.name,
        &core.files.game_files,
    )?;

    transaction.delete_path(CORE_REL)?;
    if plugins_yaml_exists {
        transaction.delete_path(PLUGINS_YAML_REL)?;
    }
    let removed_config_dir = if remove_config && config_exists {
        transaction.delete_path(&config_dir_rel)?;
        Some(game_dir.join(&config_dir_rel))
    } else {
        None
    };
    let removed_logs_dir = if remove_config && logs_exists {
        transaction.delete_path(&logs_dir_rel)?;
        Some(game_dir.join(&logs_dir_rel))
    } else {
        None
    };
    let removed_defaults_dir = if remove_config && defaults_exists {
        transaction.delete_path(&defaults_dir_rel)?;
        Some(game_dir.join(&defaults_dir_rel))
    } else {
        None
    };
    transaction.commit()?;

    let view_after = read_installed_view(game_dir)?;
    if view_after.core.is_some() {
        let cause = InstallerError::VerificationFailed {
            path: CORE_REL.to_string(),
            expected: "absent".to_string(),
            actual: "present".to_string(),
        };
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreUninstallReport {
        txid: transaction.txid().to_string(),
        exe_restored,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&read_game_exe(game_dir)?)),
        removed_core_dir: game_dir.join(CORE_REL),
        removed_ogre_init,
        removed_plugins_yaml: plugins_yaml_exists,
        removed_config_dir,
        retained_config_dir: (config_exists && !remove_config)
            .then(|| game_dir.join(&config_dir_rel)),
        removed_logs_dir,
        retained_logs_dir: (logs_exists && !remove_config).then(|| game_dir.join(&logs_dir_rel)),
        removed_defaults_dir,
        game_files,
        game_files_backup_retained,
        original_backup: game_dir.join(ORIGINAL_EXE_BACKUP_REL),
        backup_dir: transaction.backup_dir(),
    })
}

// ---------------------------------------------------------------------------
// Precondition helpers
// ---------------------------------------------------------------------------

/// Read `<game>/rwr_game.exe` (spec §8).
fn read_game_exe(game_dir: &Path) -> Result<Vec<u8>, InstallerError> {
    let path = game_dir.join(GAME_EXE_REL);
    fs::read(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => InstallerError::GameExeMissing {
            path: GAME_EXE_REL.to_string(),
        },
        _ => io_error(format!("read {}", path.display()), error),
    })
}

/// Classify the current game EXE against one known original (spec §8.5).
fn classify_exe(exe_bytes: &[u8], original: Sha256Hex) -> Result<ExeIdentity, InstallerError> {
    identify_exe(exe_bytes, &[original]).map_err(InstallerError::Pe)
}

/// Whether `bytes` is the declared game build: its digest equals
/// `originalExeSha256`, or its §8.3 section fingerprint equals the declared
/// `patchedSectionFingerprint`. §8.2 patching preserves the section
/// fingerprint, so the equality holds for the pristine build and the patched
/// modification alike, while a different game build (e.g. after a Steam
/// update) cannot produce it. This is the identity basis for the shipped
/// plugin test tree, whose EXE digest intentionally differs from the
/// manifest-declared `originalExeSha256`.
fn exe_matches_declared_build(
    bytes: &[u8],
    original: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> bool {
    if Sha256Hex::from_bytes(sha256_bytes(bytes)) == original {
        return true;
    }
    match declared_fingerprint {
        Some(expected) => section_fingerprint(bytes).is_ok_and(|actual| actual == expected),
        None => false,
    }
}

/// The `patchInfo.replacements.rwr_game.exe` entry of a core manifest
/// (spec §8.2).
fn core_replacement(manifest: &Manifest) -> Result<&PatchReplacement, InstallerError> {
    manifest
        .patch_info
        .as_ref()
        .and_then(|info| {
            info.replacements
                .iter()
                .find(|(exe, _)| exe.eq_ignore_ascii_case(GAME_EXE_REL))
        })
        .map(|(_, replacement)| replacement)
        .ok_or(InstallerError::CorePatchMissing {
            exe: GAME_EXE_REL.to_string(),
        })
}

/// Build the four §8.4 tags for a patched core install.
///
/// `GameVersion` comes from `originalInfo.rwr_game.exe.gameVersionLabel`
/// (spec §8.4); an informational label is not mandatory in the manifest, so a
/// missing one is written as `unknown` rather than blocking the install.
fn build_core_tags(manifest: &Manifest, section_fingerprint: Sha256Hex) -> VersionTags {
    VersionTags {
        original_sha256: Some(manifest.original_info.original_exe_sha256.to_string()),
        section_fingerprint: Some(section_fingerprint.to_string()),
        game_version: Some(
            manifest
                .original_info
                .game_version_label
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        ),
        patched_timestamp: Some(iso8601_utc_now()),
    }
}

/// Current time as `YYYY-MM-DDTHH:MM:SSZ` (spec §8.4).
fn iso8601_utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    iso8601_utc_from_unix_seconds(seconds)
}

/// Format a Unix timestamp as `YYYY-MM-DDTHH:MM:SSZ` without a date crate.
fn iso8601_utc_from_unix_seconds(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_unix_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60
    )
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's `civil_from_days`).
fn civil_from_unix_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    (year + i64::from(month <= 2), month, day)
}

/// Read the pristine EXE backup and verify it is the declared game build:
/// its digest matches `originalExeSha256`, or its section fingerprint
/// matches the declared `patchedSectionFingerprint` (spec §8.5 step 4).
fn read_original_backup(
    game_dir: &Path,
    expected: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> Result<Vec<u8>, InstallerError> {
    let path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
    let bytes = fs::read(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => InstallerError::OriginalBackupMissing {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
        },
        _ => io_error(format!("read {}", path.display()), error),
    })?;
    if !exe_matches_declared_build(&bytes, expected, declared_fingerprint) {
        let actual = Sha256Hex::from_bytes(sha256_bytes(&bytes));
        return Err(InstallerError::OriginalBackupMismatch {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            expected,
            actual,
        });
    }
    Ok(bytes)
}

/// Write the pristine EXE backup outside any transaction (spec §8.5 step 3).
///
/// Idempotent: an existing backup that already hashes to `originalExeSha256`
/// is left untouched. The write itself is atomic (staged temporary file plus
/// same-volume rename and `sync_all`), and because it never enters a
/// transaction journal, a rollback can never delete it.
fn persist_original_backup(
    game_dir: &Path,
    baseline: &[u8],
    expected: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> Result<(), InstallerError> {
    let path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
    if path_exists(&path)? {
        let existing =
            fs::read(&path).map_err(|error| io_error(format!("read {}", path.display()), error))?;
        if exe_matches_declared_build(&existing, expected, declared_fingerprint) {
            return Ok(());
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
    }
    write_atomic(&path, baseline)?;
    let written =
        fs::read(&path).map_err(|error| io_error(format!("read {}", path.display()), error))?;
    if written != baseline {
        let actual = Sha256Hex::from_bytes(sha256_bytes(&written));
        return Err(InstallerError::VerificationFailed {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            expected: Sha256Hex::from_bytes(sha256_bytes(baseline)).to_string(),
            actual: actual.to_string(),
        });
    }
    Ok(())
}

/// Re-read the written EXE and check identity, tags and fingerprint
/// (spec §9.3 step 7).
fn verify_core_exe(
    exe_path: &Path,
    original: Sha256Hex,
    tags: &VersionTags,
    expected_fingerprint: Sha256Hex,
) -> Result<(), InstallerError> {
    let bytes = fs::read(exe_path)
        .map_err(|error| io_error(format!("read {}", exe_path.display()), error))?;
    match classify_exe(&bytes, original)? {
        ExeIdentity::Managed(found) if &found == tags => {}
        found => {
            return Err(InstallerError::VerificationFailed {
                path: GAME_EXE_REL.to_string(),
                expected: format!("managed modification with tags {tags:?}"),
                actual: format!("{found:?}"),
            })
        }
    }
    let actual_fingerprint = section_fingerprint(&bytes)?;
    if actual_fingerprint != expected_fingerprint {
        return Err(InstallerError::VerificationFailed {
            path: GAME_EXE_REL.to_string(),
            expected: expected_fingerprint.to_string(),
            actual: actual_fingerprint.to_string(),
        });
    }
    Ok(())
}

/// Reject an install that is not a same-core reinstall (spec §9.4 premise).
///
/// A core package for another game baseline or another core version is a core
/// update (spec §9.6) and belongs to [`update_rext_core`]; it is rejected here
/// instead of being half-applied as a reinstall. A core directory whose
/// manifest cannot be read is treated as a repair reinstall of the same core.
///
/// Returns the parsed installed core manifest when present and readable —
/// the install flow uses its backfilled `patchedSectionFingerprint` when the
/// package declares none.
fn check_reinstall_only(
    game_dir: &Path,
    manifest: &Manifest,
) -> Result<Option<Manifest>, InstallerError> {
    let core_manifest_path = game_dir.join(format!("{CORE_REL}/manifest.yaml"));
    let Ok(bytes) = fs::read(&core_manifest_path) else {
        return Ok(None);
    };
    let Ok(installed) = parse_manifest_bytes(&bytes) else {
        return Ok(None);
    };
    if installed.name != manifest.name
        || installed.original_info.original_exe_sha256 != manifest.original_info.original_exe_sha256
        || installed.version != manifest.version
    {
        // §9.6 (RExtCore update) is not implemented in this checkpoint: a
        // different game baseline or a different core version is an update,
        // and updates must never be half-applied as a reinstall.
        return Err(InstallerError::UnsupportedFeature {
            feature: "rextcore-update",
        });
    }
    Ok(Some(installed))
}

/// Names of the enabled sub-plugins that `core` does not satisfy, in
/// `plugins.yaml` order (spec §9.6 steps 4–6).
///
/// The game baseline is identical before and after a same-baseline update, so
/// the declared `originalExeSha256` of a plugin cannot newly mismatch; only
/// the core compatibility rule (§7.3) can block.
fn incompatible_enabled_plugins(
    view: &InstalledView,
    core: &Manifest,
) -> Result<Vec<String>, InstallerError> {
    let mut incompatible = Vec::new();
    for name in &view.enabled {
        let plugin = view
            .plugin(name)
            .ok_or_else(|| InstallerError::PluginNotInstalled { name: name.clone() })?;
        let manifest = require_plugin_manifest(plugin)?;
        // §9.6 step 4: both the compat rule and the original-game identity
        // are checked explicitly; within one same-baseline baseline they can
        // only diverge if a plugin was installed against a foreign core.
        if manifest.original_info.original_exe_sha256 != core.original_info.original_exe_sha256
            || !is_core_compatible(
                core.rextcore_compat_version,
                manifest.rextcore_compat_version,
            )
        {
            incompatible.push(manifest.name.clone());
        }
    }
    Ok(incompatible)
}

/// Every enabled sub-plugin must stay compatible with `core` before the EXE
/// is written (spec §9.5 step 4).
fn check_enabled_plugins_compatible(
    view: &InstalledView,
    core: &Manifest,
) -> Result<(), InstallerError> {
    for name in &view.enabled {
        let plugin = view
            .plugin(name)
            .ok_or_else(|| InstallerError::PluginNotInstalled { name: name.clone() })?;
        let manifest = require_plugin_manifest(plugin)?;
        ensure_core_compatible(
            core.rextcore_compat_version,
            manifest.rextcore_compat_version,
            &manifest.name,
        )?;
        ensure_original_exe_matches(manifest, core)?;
    }
    Ok(())
}

/// Record `gameFiles` backups and queue their installation (spec §9.8 step 8).
///
/// Every target that is overwritten and has no recorded original yet is copied
/// to `<manager>/backups/game-files/<owner>/<target>` inside the same
/// transaction, so an uninstall can restore it (spec §9.12 step 3). Targets
/// created by the install have no backup and are deleted on uninstall.
fn install_game_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    owner: &str,
    staged_files: &[StagedFile],
) -> Result<Vec<GameFileInstall>, InstallerError> {
    let mut installed = Vec::new();
    for file in staged_files
        .iter()
        .filter(|file| file.section == FileSection::GameFiles)
    {
        ensure_ancestors_are_directories(game_dir, &file.target, true)?;
        let backup_rel = game_file_backup_rel(owner, &file.target);
        let target = game_dir.join(&file.target);
        let backup = game_dir.join(&backup_rel);
        let mut recorded_backup = None;
        if !path_exists(&backup)? && path_exists(&target)? {
            // Only the first overwrite records an original: a reinstall must
            // not replace the pristine pre-RExt file with our own payload.
            let staged_backup = transaction.stage_file(&backup_rel, &target)?;
            let original_hash = hash_file(&target)
                .map_err(|error| io_error(format!("read {}", target.display()), error))?;
            transaction.replace_file(&backup_rel, &staged_backup, original_hash)?;
            recorded_backup = Some(backup);
        } else if path_exists(&backup)? {
            recorded_backup = Some(backup);
        }
        transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        installed.push(GameFileInstall {
            target: file.target.clone(),
            backup: recorded_backup,
        });
    }
    Ok(installed)
}

/// Resolve owned `gameFiles` on uninstall (spec §9.12 step 3).
///
/// Unchanged files get their recorded original back (or are deleted when the
/// install created them), modified files are kept and reported as conflicts,
/// and already deleted files are only recorded. The backup tree is dropped
/// once everything is resolved and kept while conflicts remain.
fn uninstall_game_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    owner: &str,
    owned: &[FileEntry],
) -> Result<(Vec<GameFileOutcome>, Option<PathBuf>), InstallerError> {
    let mut outcomes = Vec::new();
    // Missing and conflict outcomes both leave the recorded originals as the
    // only recovery path, so the backup tree survives either (spec §9.12
    // step 3).
    let mut keep_backups = false;
    for entry in owned {
        let backup_rel = game_file_backup_rel(owner, &entry.target);
        let backup = game_dir.join(&backup_rel);
        let target = game_dir.join(&entry.target);
        let current = match hash_file(&target) {
            Ok(hash) => hash,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                keep_backups = true;
                outcomes.push(GameFileOutcome::Missing {
                    target: entry.target.clone(),
                });
                continue;
            }
            Err(error) => return Err(io_error(format!("read {}", target.display()), error)),
        };
        if current != entry.sha256 {
            keep_backups = true;
            outcomes.push(GameFileOutcome::Conflict {
                target: entry.target.clone(),
                expected_sha256: entry.sha256,
                actual_sha256: current,
            });
            continue;
        }
        if path_exists(&backup)? {
            let staged = transaction.stage_file(&entry.target, &backup)?;
            let restored_sha256 = hash_file(&backup)
                .map_err(|error| io_error(format!("read {}", backup.display()), error))?;
            transaction.replace_file(&entry.target, &staged, restored_sha256)?;
            outcomes.push(GameFileOutcome::Restored {
                target: entry.target.clone(),
                restored_sha256,
            });
        } else {
            transaction.delete_path(&entry.target)?;
            outcomes.push(GameFileOutcome::Removed {
                target: entry.target.clone(),
            });
        }
    }

    let backup_root_rel = format!("{GAME_FILE_BACKUP_ROOT_REL}/{owner}");
    let backup_root = game_dir.join(&backup_root_rel);
    if keep_backups {
        // Keep the recorded originals so the user can still recover them.
        Ok((outcomes, Some(backup_root)))
    } else {
        if path_exists(&backup_root)? {
            transaction.delete_path(&backup_root_rel)?;
        }
        Ok((outcomes, None))
    }
}

/// `<manager>/backups/game-files/<owner>/<target>` for one owned game file.
fn game_file_backup_rel(owner: &str, target: &str) -> String {
    format!("{GAME_FILE_BACKUP_ROOT_REL}/{owner}/{target}")
}

/// Configuration targets handled by [`plan_config_files`].
#[derive(Debug, Default)]
struct ConfigPlan {
    /// Targets copied because they did not exist yet.
    installed: Vec<String>,
    /// Existing targets rewritten because the package defaults added keys.
    merged: Vec<String>,
    /// Existing targets left byte-identical.
    preserved: Vec<String>,
}

/// Queue §9.13 configuration handling for every `payload/config` file.
///
/// The native template is always recorded under
/// `.rext-manager/defaults/<name>/<version>/`; the user target is only copied
/// when it does not exist yet. An existing YAML target is deep-merged with the
/// new package defaults so keys the user deleted or never had are backfilled
/// while every user value wins; unmergeable targets stay byte-identical.
fn plan_config_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    name: &str,
    version: StrictVersion,
    staged_files: &[StagedFile],
) -> Result<ConfigPlan, InstallerError> {
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{name}/{version}");
    let config_root = format!("{CONFIGS_REL}/{name}");
    let mut plan = ConfigPlan::default();
    for file in staged_files
        .iter()
        .filter(|file| file.section == FileSection::Config)
    {
        let rest = file
            .target
            .strip_prefix(&format!("{config_root}/"))
            .ok_or_else(|| InstallerError::TargetConflict {
                path: file.target.clone(),
                detail: format!("configuration target is outside {config_root}"),
            })?;
        let defaults_target = format!("{defaults_dir_rel}/{rest}");
        ensure_ancestors_are_directories(game_dir, &defaults_target, true)?;
        transaction.replace_file(&defaults_target, &file.staged, file.sha256)?;

        let config_target = game_dir.join(&file.target);
        ensure_ancestors_are_directories(game_dir, &file.target, true)?;
        if path_exists(&config_target)? {
            // §9.13: the user target wins, but keys it is missing are
            // backfilled from the package defaults.
            match merged_config_bytes(&file.target, &file.staged, &config_target)? {
                Some(bytes) => {
                    let staged =
                        transaction.stage_bytes(&format!("merged/{}", file.target), &bytes)?;
                    transaction.replace_file(
                        &file.target,
                        &staged,
                        Sha256Hex::from_bytes(sha256_bytes(&bytes)),
                    )?;
                    plan.merged.push(file.target.clone());
                }
                None => plan.preserved.push(file.target.clone()),
            }
        } else {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
            plan.installed.push(file.target.clone());
        }
    }
    Ok(plan)
}

/// Compute the backfilled bytes for an existing YAML configuration target.
///
/// Returns `None` when the target must stay untouched: a non-YAML extension,
/// unreadable or unparseable YAML on either side, multiple documents, a merge
/// that adds no structure (idempotence keeps comments on reinstalls), or a
/// merged document the emitter cannot render. Mappings merge recursively, keys
/// only present in the defaults are backfilled, keys only present in the user
/// file are kept, and every other pairing (scalars, sequences) keeps the user
/// value. An empty user document is treated as an empty mapping while the
/// defaults hold keys, so a blanked config file is fully backfilled.
///
/// Anchors and aliases are resolved by `yaml-rust2` before the merge and
/// [`YamlEmitter`] writes the expanded form, so a rewrite duplicates an
/// aliased subtree inline. That happens only on the single rewrite that
/// backfills keys; a file needing no backfill is never rewritten.
fn merged_config_bytes(
    target: &str,
    defaults: &Path,
    existing: &Path,
) -> Result<Option<Vec<u8>>, InstallerError> {
    if !has_yaml_extension(target) {
        return Ok(None);
    }
    let defaults_bytes = fs::read(defaults)
        .map_err(|error| io_error(format!("read {}", defaults.display()), error))?;
    let existing_bytes = fs::read(existing)
        .map_err(|error| io_error(format!("read {}", existing.display()), error))?;
    let (Ok(defaults_text), Ok(existing_text)) = (
        std::str::from_utf8(&defaults_bytes),
        std::str::from_utf8(&existing_bytes),
    ) else {
        return Ok(None);
    };
    let (Ok(defaults_documents), Ok(existing_documents)) = (
        YamlLoader::load_from_str(defaults_text),
        YamlLoader::load_from_str(existing_text),
    ) else {
        return Ok(None);
    };
    let [defaults_document] = defaults_documents.as_slice() else {
        return Ok(None);
    };
    if defaults_document.is_badvalue() {
        return Ok(None);
    }
    // A blank user file parses as no document, a bare `---` as a null
    // placeholder; both are an empty mapping to backfill.
    let existing_document = match existing_documents.as_slice() {
        [] => None,
        [document] => Some(document),
        _ => return Ok(None),
    };
    let mut merged_document = match existing_document {
        None | Some(Yaml::BadValue | Yaml::Null) => {
            // Seed the merge from an empty mapping so the package defaults are
            // written instead of leaving the user file blank.
            if !matches!(defaults_document, Yaml::Hash(map) if !map.is_empty()) {
                return Ok(None);
            }
            Yaml::Hash(Hash::new())
        }
        Some(document) => document.clone(),
    };
    backfill_yaml(&mut merged_document, defaults_document);

    // The in-memory structural diff decides whether to write: a merge that
    // adds nothing never rewrites the user file (comments survive reinstalls),
    // and a successful merge is not discarded because of an emitter round-trip
    // quirk.
    if existing_document.is_some_and(|document| merged_document == *document) {
        return Ok(None);
    }

    let mut emitted = String::new();
    if YamlEmitter::new(&mut emitted)
        .dump(&merged_document)
        .is_err()
    {
        return Ok(None);
    }
    let Ok(reloaded) = YamlLoader::load_from_str(&emitted) else {
        return Ok(None);
    };
    // The bytes we are about to write must read back as the merged structure
    // (e.g. an alias expansion must still be valid YAML).
    if !matches!(reloaded.as_slice(), [document] if *document == merged_document) {
        return Ok(None);
    }
    Ok(Some(emitted.into_bytes()))
}

/// `true` for a `.yaml` / `.yml` target (ASCII case insensitive).
fn has_yaml_extension(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
        })
}

/// Backfill every key `user` is missing; mappings recurse, everything else
/// keeps the user node.
fn backfill_yaml(user: &mut Yaml, defaults: &Yaml) {
    let Yaml::Hash(user_map) = user else {
        return;
    };
    let Yaml::Hash(default_map) = defaults else {
        return;
    };
    for (key, default_value) in default_map {
        if let Some(user_value) = user_map.get_mut(key) {
            backfill_yaml(user_value, default_value);
        } else {
            user_map.insert(key.clone(), default_value.clone());
        }
    }
}

fn require_core_manifest(view: &InstalledView) -> Result<&Manifest, InstallerError> {
    let Some(core) = view.core.as_ref() else {
        return Err(InstallerError::CoreNotInstalled);
    };
    core.manifest
        .as_ref()
        .ok_or(InstallerError::CoreManifestMissing)
}

fn require_installed_core(view: &InstalledView) -> Result<&Manifest, InstallerError> {
    let Some(core) = view.core.as_ref() else {
        return Err(InstallerError::CoreNotInstalled);
    };
    if !core.status.files_complete() {
        return Err(InstallerError::CoreUnavailable {
            status: core.status,
            reasons: core.broken_reasons.clone(),
        });
    }
    core.manifest
        .as_ref()
        .ok_or(InstallerError::CoreManifestMissing)
}

/// Installed core manifest for an update (spec §9.6 step 2).
///
/// A broken core stays blocked with [`InstallerError::CoreUnavailable`],
/// except when the only broken reason is the game EXE itself: the update's
/// baseline resolution turns an unrecognised executable into the specific
/// cross-baseline / unknown-EXE error, which is exactly the actionable case
/// after a game update.
fn require_update_core(view: &InstalledView) -> Result<&Manifest, InstallerError> {
    let Some(core) = view.core.as_ref() else {
        return Err(InstallerError::CoreNotInstalled);
    };
    let manifest = core
        .manifest
        .as_ref()
        .ok_or(InstallerError::CoreManifestMissing)?;
    let exe_only = core.broken_reasons.iter().all(|reason| {
        matches!(
            reason,
            BrokenReason::GameExeUnknown { .. } | BrokenReason::GameExeMissing { .. }
        )
    });
    if !exe_only {
        return Err(InstallerError::CoreUnavailable {
            status: core.status,
            reasons: core.broken_reasons.clone(),
        });
    }
    Ok(manifest)
}

fn require_plugin_manifest(plugin: &InstalledPlugin) -> Result<&Manifest, InstallerError> {
    let Some(manifest) = plugin.manifest.as_ref() else {
        return Err(InstallerError::PluginBroken {
            name: plugin.name.clone(),
            reasons: plugin.broken_reasons.clone(),
        });
    };
    if plugin.status == PluginStatus::Broken {
        return Err(InstallerError::PluginBroken {
            name: plugin.name.clone(),
            reasons: plugin.broken_reasons.clone(),
        });
    }
    Ok(manifest)
}

fn ensure_original_exe_matches(manifest: &Manifest, core: &Manifest) -> Result<(), InstallerError> {
    if manifest.original_info.original_exe_sha256 != core.original_info.original_exe_sha256 {
        return Err(InstallerError::OriginalExeMismatch {
            plugin: manifest.name.clone(),
            expected: core.original_info.original_exe_sha256,
            declared: manifest.original_info.original_exe_sha256,
        });
    }
    Ok(())
}

fn check_name_conflict(name: &str, view: &InstalledView) -> Result<(), InstallerError> {
    for plugin in &view.plugins {
        // Exact same name is a reinstall; only differently cased identities
        // cannot coexist on Windows (spec §6.6).
        if names_conflict(&plugin.name, name) && plugin.name != name {
            return Err(InstallerError::NameConflict {
                name: name.to_string(),
                installed: plugin.name.clone(),
            });
        }
    }
    Ok(())
}

fn broken_detail(plugin: &InstalledPlugin) -> String {
    if plugin.broken_reasons.is_empty() {
        "manifest unreadable".to_string()
    } else {
        plugin
            .broken_reasons
            .iter()
            .map(BrokenReason::code)
            .collect::<Vec<_>>()
            .join(",")
    }
}

fn check_dependencies_installed(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    for (dependency, range) in &manifest.dependencies {
        if names_conflict(dependency, &manifest.name) {
            return Err(InstallerError::DependencyCycle {
                plugins: vec![manifest.name.clone()],
            });
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            return Err(InstallerError::DependencyMissing {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
            });
        };
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            return Err(InstallerError::DependencyUnreadable {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                detail: broken_detail(dependency_plugin),
            });
        };
        if dependency_plugin.status == PluginStatus::Broken {
            return Err(InstallerError::DependencyUnreadable {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                detail: broken_detail(dependency_plugin),
            });
        }
        if !range.matches(dependency_manifest.version) {
            return Err(InstallerError::DependencyVersionUnsatisfied {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                required: range.to_string(),
                installed: dependency_manifest.version,
            });
        }
    }
    Ok(())
}

fn check_dependencies_enabled(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    check_dependencies_installed(manifest, view)?;
    for (dependency, _) in &manifest.dependencies {
        if !view
            .enabled
            .iter()
            .any(|enabled| names_conflict(enabled, dependency))
        {
            return Err(InstallerError::DependencyNotEnabled {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
            });
        }
    }
    Ok(())
}

/// Reject an install / reinstall that would break an installed reverse
/// dependency's version range (spec §9.8 step 4 / §9.11 step 4).
fn check_dependent_ranges(manifest: &Manifest, view: &InstalledView) -> Result<(), InstallerError> {
    for plugin in &view.plugins {
        if names_conflict(&plugin.name, &manifest.name) {
            continue;
        }
        let Some(dependent_manifest) = plugin.manifest.as_ref() else {
            continue;
        };
        for (dependency, range) in &dependent_manifest.dependencies {
            if names_conflict(dependency, &manifest.name) && !range.matches(manifest.version) {
                return Err(InstallerError::DependentVersionUnsatisfied {
                    plugin: manifest.name.clone(),
                    dependent: plugin.name.clone(),
                    required: range.to_string(),
                    version: manifest.version,
                });
            }
        }
    }
    Ok(())
}

fn check_conflicts(manifest: &Manifest, view: &InstalledView) -> Result<(), InstallerError> {
    for conflict in &manifest.conflicts {
        if names_conflict(&conflict.name, &manifest.name) {
            continue;
        }
        let Some(other) = view.plugin(&conflict.name) else {
            continue;
        };
        let Some(other_manifest) = other.manifest.as_ref() else {
            continue;
        };
        if conflict.version.matches(other_manifest.version) {
            return Err(InstallerError::Conflict {
                plugin: manifest.name.clone(),
                conflicting: other.name.clone(),
                source: ConflictSource::PackageDeclares,
                range: conflict.version.to_string(),
            });
        }
    }
    for other in &view.plugins {
        if names_conflict(&other.name, &manifest.name) {
            continue;
        }
        let Some(other_manifest) = other.manifest.as_ref() else {
            continue;
        };
        for conflict in &other_manifest.conflicts {
            if names_conflict(&conflict.name, &manifest.name)
                && conflict.version.matches(manifest.version)
            {
                return Err(InstallerError::Conflict {
                    plugin: manifest.name.clone(),
                    conflicting: other.name.clone(),
                    source: ConflictSource::InstalledDeclares,
                    range: conflict.version.to_string(),
                });
            }
        }
    }
    Ok(())
}

/// Stable topological order of the enabled list plus the new plugin.
///
/// Dependencies are placed before their dependents; unrelated entries keep the
/// user's current relative order and the new plugin starts at the end
/// (spec §9.9 step 5).
fn compute_enable_order(
    view: &InstalledView,
    plugin: &InstalledPlugin,
    manifest: &Manifest,
) -> Result<Vec<String>, InstallerError> {
    let mut names = view.enabled.clone();
    names.push(plugin.name.clone());
    let mut dependency_edges: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
    for (index, name) in names.iter().enumerate() {
        let dependencies = if index + 1 == names.len() {
            &manifest.dependencies
        } else {
            match view
                .plugin(name)
                .and_then(|installed| installed.manifest.as_ref())
            {
                Some(installed_manifest) => &installed_manifest.dependencies,
                None => continue,
            }
        };
        for (dependency, _) in dependencies {
            if let Some(dependency_index) = names
                .iter()
                .position(|candidate| names_conflict(candidate, dependency))
            {
                if dependency_index != index {
                    dependency_edges[index].push(dependency_index);
                }
            }
        }
    }

    let mut indegree = vec![0usize; names.len()];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
    for (index, edges) in dependency_edges.iter().enumerate() {
        indegree[index] = edges.len();
        for &dependency in edges {
            dependents[dependency].push(index);
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> = (0..names.len())
        .filter(|&index| indegree[index] == 0)
        .map(Reverse)
        .collect();
    let mut order = Vec::with_capacity(names.len());
    while let Some(Reverse(index)) = ready.pop() {
        order.push(names[index].clone());
        for &dependent in &dependents[index] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.push(Reverse(dependent));
            }
        }
    }
    if order.len() != names.len() {
        let cycle: Vec<String> = names
            .iter()
            .enumerate()
            .filter(|(index, _)| indegree[*index] > 0)
            .map(|(_, name)| name.clone())
            .collect();
        return Err(InstallerError::DependencyCycle { plugins: cycle });
    }
    Ok(order)
}

/// Whether the enabled plugin `candidate` declares a dependency on `name`.
///
/// An enabled plugin whose manifest cannot be read has unknown dependency
/// edges; it is treated as a dependent so a cascade never leaves a dangling
/// enabled entry behind.
fn enabled_depends_on(view: &InstalledView, candidate: &str, name: &str) -> bool {
    let Some(plugin) = view.plugin(candidate) else {
        return false;
    };
    let Some(manifest) = plugin.manifest.as_ref() else {
        return true;
    };
    manifest
        .dependencies
        .iter()
        .any(|(dependency, _)| names_conflict(dependency, name))
}

fn direct_enabled_dependents(view: &InstalledView, name: &str) -> Vec<String> {
    view.enabled
        .iter()
        .filter(|enabled| !names_conflict(enabled, name))
        .filter(|enabled| enabled_depends_on(view, enabled, name))
        .cloned()
        .collect()
}

/// Reverse dependency closure below `root`, including `root` itself.
fn dependency_closure_for_disable(view: &InstalledView, root: &str) -> Vec<String> {
    let mut removed: Vec<String> = vec![root.to_string()];
    loop {
        let mut added = Vec::new();
        for enabled in &view.enabled {
            if removed
                .iter()
                .any(|removed_name| names_conflict(removed_name, enabled))
            {
                continue;
            }
            if removed
                .iter()
                .any(|removed_name| enabled_depends_on(view, enabled, removed_name))
            {
                added.push(enabled.clone());
            }
        }
        if added.is_empty() {
            return removed;
        }
        removed.extend(added);
    }
}

/// Removal order of a reverse dependency closure: farthest dependents first,
/// `root` last.
///
/// Post-order depth-first walk over the "is required by" edges of `closure`,
/// so every dependent is listed before the plugin it depends on.
fn reverse_dependency_closure_order(
    view: &InstalledView,
    root: &str,
    closure: &[String],
) -> Vec<String> {
    fn visit(
        view: &InstalledView,
        name: &str,
        closure: &[String],
        stack: &mut Vec<String>,
        order: &mut Vec<String>,
    ) {
        if order
            .iter()
            .chain(stack.iter())
            .any(|known| names_conflict(known, name))
        {
            return;
        }
        stack.push(name.to_string());
        for candidate in closure {
            if names_conflict(candidate, name) {
                continue;
            }
            if enabled_depends_on(view, candidate, name) {
                visit(view, candidate, closure, stack, order);
            }
        }
        stack.pop();
        order.push(name.to_string());
    }

    let mut stack = Vec::new();
    let mut order = Vec::new();
    visit(view, root, closure, &mut stack, &mut order);
    order
}

/// Disable every enabled sub-plugin, dependents before their dependencies.
///
/// `plugins.yaml` ends up empty; a dependency cycle among the enabled plugins
/// is reported instead of looping forever.
fn disable_all_enabled_plugins(game_dir: &Path) -> Result<(), InstallerError> {
    loop {
        let view = read_installed_view(game_dir)?;
        if view.enabled.is_empty() {
            return Ok(());
        }
        let mut progressed = false;
        for name in &view.enabled {
            match disable_subplugin(game_dir, name, false) {
                Ok(_) => progressed = true,
                Err(InstallerError::RequiredByEnabled { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        if !progressed {
            return Err(InstallerError::DependencyCycle {
                plugins: view.enabled,
            });
        }
    }
}

// ---------------------------------------------------------------------------
// Staging
// ---------------------------------------------------------------------------

struct StagedFile {
    section: FileSection,
    target: String,
    staged: PathBuf,
    sha256: Sha256Hex,
}

struct StagedPackage {
    manifest_staged: PathBuf,
    manifest_sha256: Sha256Hex,
    /// Raw `manifest.yaml` bytes as validated (spec §8.2 rule 6 backfill).
    manifest_bytes: Vec<u8>,
    files: Vec<StagedFile>,
}

fn stage_package(
    transaction: &Transaction,
    package_path: &Path,
    manifest: &Manifest,
) -> Result<StagedPackage, InstallerError> {
    let file = fs::File::open(package_path)
        .map_err(|error| io_error(format!("open {}", package_path.display()), error))?;
    let mut archive = ZipArchive::new(file).map_err(|error| {
        InstallerError::Package(PackageError::Zip {
            message: error.to_string(),
        })
    })?;

    let manifest_bytes = {
        let mut entry = archive
            .by_name("manifest.yaml")
            .map_err(|error| InstallerError::Io {
                context: format!("read manifest.yaml from {}", package_path.display()),
                message: error.to_string(),
            })?;
        let mut bytes = Vec::new();
        entry
            .read_to_end(&mut bytes)
            .map_err(|error| io_error("read manifest.yaml", error))?;
        bytes
    };
    let reparsed = parse_manifest_bytes(&manifest_bytes)
        .map_err(|error| InstallerError::Package(PackageError::Manifest { source: error }))?;
    if &reparsed != manifest {
        return Err(InstallerError::PackageChanged);
    }
    let manifest_sha256 = Sha256Hex::from_bytes(sha256_bytes(&manifest_bytes));
    let manifest_staged = transaction.stage_bytes("manifest.yaml", &manifest_bytes)?;

    let mut files = Vec::new();
    for (section, entry) in manifest.files.all() {
        let mut zip_entry = archive
            .by_name(&entry.path)
            .map_err(|error| InstallerError::Io {
                context: format!("read {} from {}", entry.path, package_path.display()),
                message: error.to_string(),
            })?;
        let mut bytes = Vec::new();
        zip_entry
            .read_to_end(&mut bytes)
            .map_err(|error| io_error(format!("read {}", entry.path), error))?;
        let actual = Sha256Hex::from_bytes(sha256_bytes(&bytes));
        if actual != entry.sha256 {
            return Err(InstallerError::Package(PackageError::HashMismatch {
                path: entry.path.clone(),
                expected: entry.sha256.to_string(),
                actual: actual.to_string(),
            }));
        }
        let staged = transaction.stage_bytes(&entry.path, &bytes)?;
        files.push(StagedFile {
            section,
            target: entry.target.clone(),
            staged,
            sha256: actual,
        });
    }
    Ok(StagedPackage {
        manifest_staged,
        manifest_sha256,
        manifest_bytes,
        files,
    })
}

fn installed_status(game_dir: &Path, name: &str) -> Result<PluginStatus, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let Some(plugin) = view.plugin(name) else {
        return Err(InstallerError::VerificationFailed {
            path: format!("{SUBPLUGINS_REL}/{name}"),
            expected: "installed plugin".to_string(),
            actual: "missing".to_string(),
        });
    };
    if plugin.status == PluginStatus::Broken {
        return Err(InstallerError::VerificationFailed {
            path: format!("{SUBPLUGINS_REL}/{name}"),
            expected: "installed".to_string(),
            actual: broken_detail(plugin),
        });
    }
    Ok(plugin.status)
}

// ---------------------------------------------------------------------------
// Journal rollback
// ---------------------------------------------------------------------------

fn rollback_from_journal(
    game_dir: &Path,
    manager_dir: &Path,
    txid: &str,
) -> Result<(), Vec<String>> {
    let journal_path = manager_dir.join("journal").join(format!("{txid}.json"));
    let bytes = fs::read(&journal_path)
        .map_err(|error| vec![format!("read {}: {error}", journal_path.display())])?;
    let journal: Journal = serde_json::from_slice(&bytes)
        .map_err(|error| vec![format!("parse {}: {error}", journal_path.display())])?;
    if journal.txid != txid {
        return Err(vec![format!(
            "journal {} belongs to transaction {}",
            journal_path.display(),
            journal.txid
        )]);
    }
    let backup_root = manager_dir.join("backups").join(txid);
    let mut errors = Vec::new();

    for operation in journal.operations.iter().rev() {
        let target = game_dir.join(&operation.target);
        if let Some(backup) = &operation.backup {
            if let Err(error) = restore_backup(&backup_root.join(backup), &target) {
                errors.push(format!("restore {}: {error}", operation.target));
            }
        } else if matches!(operation.kind, JournalKind::Replace) {
            if let Err(error) = force_remove_path(&target) {
                errors.push(format!("remove {}: {error}", operation.target));
            }
        }
    }

    // A created directory must be kept only when it is a restored target or an
    // ancestor of one: removing an ancestor would delete restored content.
    // Created directories inside a restored target are new transaction output
    // and must be removed.
    let restored: Vec<String> = journal
        .operations
        .iter()
        .filter(|operation| operation.backup.is_some())
        .map(|operation| operation.target.to_lowercase())
        .collect();
    for relative in journal.created_dirs.iter().rev() {
        let lower = relative.to_lowercase();
        if restored.iter().any(|target| path_is_within(target, &lower)) {
            continue;
        }
        let path = game_dir.join(relative);
        if let Err(error) = force_remove_path(&path) {
            errors.push(format!("remove {relative}: {error}"));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn update_journal_status(journal_path: &Path, status: JournalStatus) -> Result<(), InstallerError> {
    let bytes = fs::read(journal_path)
        .map_err(|error| io_error(format!("read {}", journal_path.display()), error))?;
    let mut journal: Journal =
        serde_json::from_slice(&bytes).map_err(|error| InstallerError::Io {
            context: format!("parse {}", journal_path.display()),
            message: error.to_string(),
        })?;
    journal.status = status;
    let bytes = serde_json::to_vec_pretty(&journal).map_err(|error| InstallerError::Io {
        context: format!("serialize {}", journal_path.display()),
        message: error.to_string(),
    })?;
    write_atomic(journal_path, &bytes)
}

fn restore_backup(backup: &Path, target: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(backup)?;
    if metadata.is_dir() {
        return restore_directory_exact(backup, target);
    }
    // A failed same-volume rename leaves the old target untouched; restoring
    // identical content would only fail on read-only parents, so skip it.
    if same_file_content(backup, target)? {
        return Ok(());
    }
    force_remove_path(target)?;
    copy_path_io(backup, target)
}

/// Restore a directory as an exact copy of the backup: overwrite files, add
/// missing entries and delete target entries the backup does not contain.
fn restore_directory_exact(backup: &Path, target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => force_remove_path(target)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(target)?;

    let source_names = fs::read_dir(backup)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<HashSet<std::ffi::OsString>>>()?;
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        if !source_names.contains(&entry.file_name()) {
            force_remove_path(&entry.path())?;
        }
    }

    for entry in fs::read_dir(backup)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type_is_link(&file_type) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to follow symbolic link {}",
                    entry.path().display()
                ),
            ));
        }
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            restore_directory_exact(&entry.path(), &destination)?;
            continue;
        }
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                if metadata.is_dir() || file_type_is_link(&metadata.file_type()) {
                    force_remove_path(&destination)?;
                } else {
                    clear_readonly(&destination, &metadata);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::copy(entry.path(), &destination)?;
    }
    Ok(())
}

fn same_file_content(first: &Path, second: &Path) -> io::Result<bool> {
    let first_metadata = fs::symlink_metadata(first)?;
    let second_metadata = match fs::symlink_metadata(second) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !first_metadata.is_file()
        || !second_metadata.is_file()
        || first_metadata.len() != second_metadata.len()
    {
        return Ok(false);
    }
    Ok(hash_file(first)? == hash_file(second)?)
}

// ---------------------------------------------------------------------------
// File system helpers
// ---------------------------------------------------------------------------

fn io_error(context: impl Into<String>, error: io::Error) -> InstallerError {
    InstallerError::Io {
        context: context.into(),
        message: error.to_string(),
    }
}

fn validate_target_path(path: &str) -> Result<(), InstallerError> {
    validate_relative_path(path).map_err(|reason| InstallerError::InvalidTargetPath {
        path: path.to_string(),
        reason,
    })
}

fn file_type_is_link(file_type: &fs::FileType) -> bool {
    if file_type.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if file_type.is_symlink_dir() || file_type.is_symlink_file() {
            return true;
        }
    }
    false
}

fn metadata_is_link(metadata: &fs::Metadata) -> bool {
    file_type_is_link(&metadata.file_type())
}

/// Reject symlinks / junctions and non-directories on the existing part of a
/// game relative path. `expect_file` also rejects a directory at the final
/// component.
fn ensure_ancestors_are_directories(
    game_dir: &Path,
    relative: &str,
    expect_file: bool,
) -> Result<(), InstallerError> {
    validate_target_path(relative)?;
    let components: Vec<&str> = relative.split('/').collect();
    let mut current = game_dir.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(component);
        let last = index + 1 == components.len();
        match fs::symlink_metadata(&current) {
            Ok(metadata) => {
                if metadata_is_link(&metadata) {
                    return Err(InstallerError::SymlinkTarget {
                        path: current.display().to_string(),
                    });
                }
                if last {
                    if expect_file && metadata.is_dir() {
                        return Err(InstallerError::TargetConflict {
                            path: current.display().to_string(),
                            detail: "file expected but found a directory".to_string(),
                        });
                    }
                } else if !metadata.is_dir() {
                    return Err(InstallerError::TargetConflict {
                        path: current.display().to_string(),
                        detail: "path component is not a directory".to_string(),
                    });
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(error) => return Err(io_error(format!("stat {}", current.display()), error)),
        }
    }
    Ok(())
}

/// Ensure a directory target is absent or a real directory; a file occupying
/// the directory name is a conflict, never a replaceable payload.
fn ensure_directory_if_present(game_dir: &Path, relative: &str) -> Result<(), InstallerError> {
    ensure_ancestors_are_directories(game_dir, relative, false)?;
    let path = game_dir.join(relative);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() => Ok(()),
        Ok(_) => Err(InstallerError::TargetConflict {
            path: path.display().to_string(),
            detail: "directory expected but found a file".to_string(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(format!("stat {}", path.display()), error)),
    }
}

fn path_exists(path: &Path) -> Result<bool, InstallerError> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(io_error(format!("stat {}", path.display()), error)),
    }
}

/// True when `path` equals `prefix` or lives below it. Both inputs are game
/// relative and already lowercased.
fn path_is_within(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn add_dir_chain(dirs: &mut BTreeMap<String, (usize, String)>, relative: &str) {
    let mut current = String::new();
    for (depth, component) in relative.split('/').enumerate() {
        if !current.is_empty() {
            current.push('/');
        }
        current.push_str(component);
        dirs.entry(current.to_lowercase())
            .or_insert_with(|| (depth + 1, current.clone()));
    }
}

fn copy_path(source: &Path, destination: &Path) -> Result<(), InstallerError> {
    copy_path_io(source, destination)
        .map_err(|error| io_error(format!("backup {}", source.display()), error))
}

fn copy_backup(backup_root: &Path, relative: &str, source: &Path) -> Result<(), InstallerError> {
    let destination = backup_root.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    copy_path(source, &destination)
}

fn copy_path_io(source: &Path, destination: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(source)?;
    if file_type_is_link(&metadata.file_type()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("refusing to follow symbolic link {}", source.display()),
        ));
    }
    if metadata.is_dir() {
        fs::create_dir_all(destination)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            let file_type = entry.file_type()?;
            if file_type_is_link(&file_type) {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!(
                        "refusing to follow symbolic link {}",
                        entry.path().display()
                    ),
                ));
            }
            copy_path_io(&entry.path(), &destination.join(entry.file_name()))?;
        }
        Ok(())
    } else {
        copy_file_atomic(source, destination)
    }
}

/// Copy one file through a staged temporary file, `sync_all` and a
/// same-volume rename — the backup copies must be atomic like every other
/// write (spec §9.3 step 6).
fn copy_file_atomic(source: &Path, destination: &Path) -> io::Result<()> {
    let parent = destination.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no parent directory", destination.display()),
        )
    })?;
    fs::create_dir_all(parent)?;
    let file_name = destination.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{} has no file name", destination.display()),
        )
    })?;
    let temp = parent.join(format!(
        ".{}.rext-copy-{}",
        file_name.to_string_lossy(),
        SESSION_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let result = (|| {
        // A manual stream copy keeps the temporary file writable on Windows
        // (`fs::copy` would carry over a read-only source attribute).
        let mut source_file = fs::File::open(source)?;
        let mut temp_file = fs::File::create(&temp)?;
        io::copy(&mut source_file, &mut temp_file)?;
        temp_file.sync_all()?;
        drop(temp_file);
        fs::rename(&temp, destination)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Remove a file or directory, clearing read-only attributes first so a
/// rollback can restore a target that deliberately failed the commit.
fn force_remove_path(path: &Path) -> io::Result<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    if file_type_is_link(&metadata.file_type()) {
        return fs::remove_file(path);
    }
    make_writable_recursive(path);
    if metadata.is_dir() {
        fs::remove_dir_all(path)
    } else {
        fs::remove_file(path)
    }
}

fn make_writable_recursive(path: &Path) {
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    if file_type_is_link(&metadata.file_type()) {
        return;
    }
    clear_readonly(path, &metadata);
    if metadata.is_dir() {
        if let Ok(entries) = fs::read_dir(path) {
            for entry in entries.flatten() {
                make_writable_recursive(&entry.path());
            }
        }
    }
}

/// Clear the read-only bit so a rollback can restore a target that
/// deliberately failed the commit.
fn clear_readonly(path: &Path, metadata: &fs::Metadata) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut permissions = metadata.permissions();
        let mode = permissions.mode();
        // Only add the owner write bit; `set_readonly(false)` would make the
        // file world writable on Unix.
        if mode & 0o200 == 0 {
            permissions.set_mode(mode | 0o200);
            let _ = fs::set_permissions(path, permissions);
        }
    }
    #[cfg(windows)]
    {
        // On Windows read-only is a file attribute, not a permission mode.
        #[allow(clippy::permissions_set_readonly_false)]
        {
            let mut permissions = metadata.permissions();
            if permissions.readonly() {
                permissions.set_readonly(false);
                let _ = fs::set_permissions(path, permissions);
            }
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), InstallerError> {
    let parent = path.parent().ok_or_else(|| InstallerError::Io {
        context: format!("resolve parent of {}", path.display()),
        message: "path has no parent directory".to_string(),
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| InstallerError::Io {
            context: format!("resolve file name of {}", path.display()),
            message: "file name is missing or not valid UTF-8".to_string(),
        })?;
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".{file_name}.tmp-{}-{counter}", std::process::id()));
    let write_result = (|| -> io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp);
        return Err(io_error(format!("write {}", temp.display()), error));
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(io_error(format!("replace {}", path.display()), error));
    }
    Ok(())
}

fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

fn hash_file(path: &Path) -> io::Result<Sha256Hex> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(Sha256Hex::from_bytes(hasher.finalize().into()))
}

fn new_txid() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    let counter = SESSION_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u128(nanos);
    hasher.write_u64(counter);
    format!("{nanos:x}-{:016x}", hasher.finish())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rext::pe::tests::{
        build_pe, icon_resources, managed_exe_fixture, reloc_section_bytes, resource_blob,
        TestSection,
    };
    use crate::rext::pe::{PeImage, EXCLUDED_SECTION};
    use crate::rext::state::{read_plugins_yaml, write_plugins_yaml};
    use base64::Engine;
    use tempfile::TempDir;

    const SHA_EXE: &str = "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec";
    const SHA_EXE_OTHER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const DLL: &[u8] = b"MZ\x90\x00 synthetic installer payload";
    const DLL_OTHER: &[u8] = b"MZ\x90\x00 second synthetic installer payload";
    const CONFIG: &[u8] = b"# default config\nkey: default\n";
    const USER_CONFIG: &[u8] = b"# user config\nkey: user\n";

    /// All writes happen inside a `std::env::temp_dir()` sandbox.
    fn sandbox() -> TempDir {
        let dir = tempfile::tempdir().expect("temp dir");
        assert!(
            dir.path().starts_with(std::env::temp_dir()),
            "test sandbox escaped temp_dir: {:?}",
            dir.path()
        );
        dir
    }

    fn write(path: &Path, bytes: &[u8]) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, bytes).expect("write fixture");
    }

    fn sha_hex(bytes: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(bytes);
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn game_sandbox() -> (TempDir, PathBuf) {
        let dir = sandbox();
        let game = dir.path().join("game");
        fs::create_dir_all(&game).expect("game dir");
        (dir, game)
    }

    fn core_manifest(version: &str, compat: &str, original_sha: &str) -> String {
        let sha = sha_hex(b"MZ-core");
        format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: {version}\n\
             rextcoreCompatVersion: {compat}\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {original_sha}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn install_core(game: &Path, version: &str, compat: &str, original_sha: &str) {
        let core = game.join("RExtPlugins/RExtCore");
        write(
            &core.join("manifest.yaml"),
            core_manifest(version, compat, original_sha).as_bytes(),
        );
        write(&core.join("RExtCore.dll"), b"MZ-core");
        // A managed game EXE: without one the core derives `broken`
        // (spec §8.5).
        write(&game.join("rwr_game.exe"), &managed_exe_fixture());
    }

    fn installed_plugin_manifest(
        name: &str,
        version: &str,
        dependencies: &[(String, String)],
    ) -> String {
        let sha = sha_hex(b"MZ");
        let mut text = format!(
            "schemaVersion: 1\n\
             kind: plugin\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: {name}.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA_EXE}\n"
        );
        if !dependencies.is_empty() {
            text.push_str("dependencies:\n");
            for (dependency, range) in dependencies {
                text.push_str(&format!("  {dependency}: '{range}'\n"));
            }
        }
        text.push_str(&format!(
            "files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{name}.dll\n\
             \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        ));
        text
    }

    fn install_fixture_plugin(
        game: &Path,
        name: &str,
        version: &str,
        dependencies: &[(String, String)],
    ) {
        let dir = game.join(format!("RExtPlugins/SubPlugins/{name}"));
        write(
            &dir.join("manifest.yaml"),
            installed_plugin_manifest(name, version, dependencies).as_bytes(),
        );
        write(&dir.join(format!("{name}.dll")), b"MZ");
    }

    struct PackageSpec {
        name: String,
        version: String,
        compat: String,
        original_sha: String,
        entry_dll: String,
        dll: Vec<u8>,
        private_files: Vec<(String, String, Vec<u8>)>,
        dependencies: Vec<(String, String)>,
        conflicts: Vec<(String, String)>,
        config_files: Vec<(String, Vec<u8>)>,
        game_files: Vec<(String, Vec<u8>)>,
    }

    impl PackageSpec {
        fn plugin(name: &str, version: &str) -> Self {
            Self {
                name: name.to_string(),
                version: version.to_string(),
                compat: "1.0.0".to_string(),
                original_sha: SHA_EXE.to_string(),
                entry_dll: format!("{name}.dll"),
                dll: DLL.to_vec(),
                private_files: Vec::new(),
                dependencies: Vec::new(),
                conflicts: Vec::new(),
                config_files: Vec::new(),
                game_files: Vec::new(),
            }
        }

        fn config(mut self, file: &str, bytes: &[u8]) -> Self {
            self.config_files.push((file.to_string(), bytes.to_vec()));
            self
        }

        fn dependency(mut self, name: &str, range: &str) -> Self {
            self.dependencies
                .push((name.to_string(), range.to_string()));
            self
        }

        fn conflict(mut self, name: &str, range: &str) -> Self {
            self.conflicts.push((name.to_string(), range.to_string()));
            self
        }

        fn private(mut self, file: &str, bytes: &[u8]) -> Self {
            self.private_files
                .push((file.to_string(), file.to_string(), bytes.to_vec()));
            self
        }

        /// Private payload whose install target is nested below the plugin
        /// directory, e.g. source `nested.dll` -> `SubPlugins/<name>/sub/nested.dll`.
        fn private_target(mut self, source: &str, target_rest: &str, bytes: &[u8]) -> Self {
            self.private_files
                .push((source.to_string(), target_rest.to_string(), bytes.to_vec()));
            self
        }

        fn original_sha(mut self, sha: &str) -> Self {
            self.original_sha = sha.to_string();
            self
        }

        fn compat(mut self, compat: &str) -> Self {
            self.compat = compat.to_string();
            self
        }

        fn dll(mut self, bytes: &[u8]) -> Self {
            self.dll = bytes.to_vec();
            self
        }

        fn game_file(mut self, target: &str, bytes: &[u8]) -> Self {
            self.game_files.push((target.to_string(), bytes.to_vec()));
            self
        }

        fn plugin_files(&self) -> Vec<(String, String, Vec<u8>)> {
            let mut files = vec![(
                format!("payload/plugin/{}", self.entry_dll),
                format!("RExtPlugins/SubPlugins/{}/{}", self.name, self.entry_dll),
                self.dll.clone(),
            )];
            for (source, target_rest, bytes) in &self.private_files {
                files.push((
                    format!("payload/plugin/{source}"),
                    format!("RExtPlugins/SubPlugins/{}/{target_rest}", self.name),
                    bytes.clone(),
                ));
            }
            files
        }

        fn config_files_with_targets(&self) -> Vec<(String, String, Vec<u8>)> {
            self.config_files
                .iter()
                .map(|(file, bytes)| {
                    (
                        format!("payload/config/{file}"),
                        format!("RExtPlugins/Configs/{}/{file}", self.name),
                        bytes.clone(),
                    )
                })
                .collect()
        }

        fn manifest_yaml(&self) -> String {
            let mut text = format!(
                "schemaVersion: 1\n\
                 kind: plugin\n\
                 name: {name}\n\
                 version: {version}\n\
                 rextcoreCompatVersion: {compat}\n\
                 entryDll: {entry_dll}\n\
                 originalInfo:\n\
                 \x20 rwr_game.exe:\n\
                 \x20   originalExeSha256: {original_sha}\n",
                name = self.name,
                version = self.version,
                compat = self.compat,
                entry_dll = self.entry_dll,
                original_sha = self.original_sha,
            );
            if !self.conflicts.is_empty() {
                text.push_str("conflicts:\n");
                for (name, range) in &self.conflicts {
                    text.push_str(&format!("  - name: {name}\n    version: '{range}'\n"));
                }
            }
            if !self.dependencies.is_empty() {
                text.push_str("dependencies:\n");
                for (name, range) in &self.dependencies {
                    text.push_str(&format!("  {name}: '{range}'\n"));
                }
            }
            text.push_str("files:\n  plugin:\n");
            for (path, target, bytes) in self.plugin_files() {
                text.push_str(&format!(
                    "  - path: {path}\n    target: {target}\n    sha256: {}\n",
                    sha_hex(&bytes)
                ));
            }
            if self.game_files.is_empty() {
                text.push_str("  gameFiles: []\n");
            } else {
                text.push_str("  gameFiles:\n");
                for (target, bytes) in &self.game_files {
                    text.push_str(&format!(
                        "  - path: payload/game_files/{target}\n    target: {target}\n    sha256: {}\n",
                        sha_hex(bytes)
                    ));
                }
            }
            if self.config_files.is_empty() {
                text.push_str("  config: []\n");
            } else {
                text.push_str("  config:\n");
                for (path, target, bytes) in self.config_files_with_targets() {
                    text.push_str(&format!(
                        "  - path: {path}\n    target: {target}\n    sha256: {}\n",
                        sha_hex(&bytes)
                    ));
                }
            }
            text
        }

        fn zip_entries(&self) -> Vec<(String, Vec<u8>)> {
            let mut entries = vec![(
                "manifest.yaml".to_string(),
                self.manifest_yaml().into_bytes(),
            )];
            for (path, _, bytes) in self
                .plugin_files()
                .into_iter()
                .chain(self.config_files_with_targets())
            {
                entries.push((path, bytes));
            }
            for (target, bytes) in &self.game_files {
                entries.push((format!("payload/game_files/{target}"), bytes.clone()));
            }
            entries
        }
    }

    fn write_package(path: &Path, spec: &PackageSpec) {
        let file = fs::File::create(path).expect("create package");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in spec.zip_entries() {
            zip.start_file(name, options).expect("zip entry");
            zip.write_all(&bytes).expect("write zip entry");
        }
        zip.finish().expect("finish zip");
    }

    fn package_path(sandbox: &Path, spec: &PackageSpec) -> PathBuf {
        let path = sandbox.join(format!("{}-{}.rextpkg", spec.name, spec.version));
        write_package(&path, spec);
        path
    }

    fn plugin_dir(game: &Path, name: &str) -> PathBuf {
        game.join(format!("RExtPlugins/SubPlugins/{name}"))
    }

    fn config_dir(game: &Path, name: &str) -> PathBuf {
        game.join(format!("RExtPlugins/Configs/{name}"))
    }

    fn defaults_dir(game: &Path, name: &str, version: &str) -> PathBuf {
        game.join(format!(
            "RExtPlugins/.rext-manager/defaults/{name}/{version}"
        ))
    }

    fn assert_file(path: &Path, expected: &[u8]) {
        assert_eq!(
            fs::read(path).expect("read fixture"),
            expected,
            "unexpected content at {}",
            path.display()
        );
    }

    fn assert_absent(path: &Path) {
        assert!(!path.exists(), "unexpected path {}", path.display());
    }

    fn staging_entries(game: &Path) -> usize {
        fs::read_dir(manager_dir(game).join("staging"))
            .map(|entries| entries.count())
            .unwrap_or(0)
    }

    /// Payload tree snapshot (paths plus file hashes), excluding the manager
    /// directory whose journal/backups are deliberately kept after a failure.
    fn snapshot_payload_tree(game: &Path) -> BTreeMap<String, Option<String>> {
        fn walk(root: &Path, current: &Path, entries: &mut BTreeMap<String, Option<String>>) {
            let Ok(dir) = fs::read_dir(current) else {
                return;
            };
            for entry in dir.flatten() {
                let path = entry.path();
                let relative = path
                    .strip_prefix(root)
                    .expect("walk below root")
                    .to_string_lossy()
                    .replace('\\', "/");
                if relative.starts_with("RExtPlugins/.rext-manager") {
                    continue;
                }
                match fs::symlink_metadata(&path) {
                    Ok(metadata) if metadata.is_dir() => {
                        entries.insert(format!("{relative}/"), None);
                        walk(root, &path, entries);
                    }
                    Ok(_) => {
                        entries.insert(
                            relative,
                            Some(sha_hex(&fs::read(&path).unwrap_or_default())),
                        );
                    }
                    Err(_) => {}
                }
            }
        }
        let mut entries = BTreeMap::new();
        walk(game, game, &mut entries);
        entries
    }

    fn journal_entries(game: &Path) -> Vec<Journal> {
        let Ok(entries) = fs::read_dir(manager_dir(game).join("journal")) else {
            return Vec::new();
        };
        entries
            .filter_map(|entry| entry.ok())
            .map(|entry| {
                let bytes = fs::read(entry.path()).expect("read journal");
                serde_json::from_slice(&bytes).expect("parse journal")
            })
            .collect()
    }

    fn prepare_installed_chain(game: &Path, sandbox: &Path) {
        install_core(game, "1.2.2", "1.0.0", SHA_EXE);
        let utf8 = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
        install_subplugin(game, &package_path(sandbox, &utf8)).expect("install UTF8Ext");
        let ime = PackageSpec::plugin("IMExt", "1.2.2")
            .dependency("UTF8Ext", ">=1.2.2")
            .config("imext_config.yaml", CONFIG);
        install_subplugin(game, &package_path(sandbox, &ime)).expect("install IMExt");
    }

    /// Makes a target fail its commit: read-only file on Windows, read-only
    /// parent directory (so the same-volume temp file cannot be created) on
    /// Unix.
    fn make_unwritable(target: &Path) {
        #[cfg(windows)]
        {
            let mut permissions = fs::metadata(target).expect("target metadata").permissions();
            permissions.set_readonly(true);
            fs::set_permissions(target, permissions).expect("mark read-only");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let parent = target.parent().expect("target parent");
            fs::set_permissions(parent, fs::Permissions::from_mode(0o555))
                .expect("mark parent read-only");
        }
    }

    fn restore_writable(target: &Path) {
        #[cfg(windows)]
        {
            // Windows read-only is an attribute, not a permission mode.
            #[allow(clippy::permissions_set_readonly_false)]
            {
                if let Ok(metadata) = fs::metadata(target) {
                    let mut permissions = metadata.permissions();
                    if permissions.readonly() {
                        permissions.set_readonly(false);
                        let _ = fs::set_permissions(target, permissions);
                    }
                }
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Some(parent) = target.parent() {
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o755));
            }
        }
    }

    #[test]
    fn rext_installer_installs_dependency_chain() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

        let utf8 = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .config("utf8ext_config.yaml", CONFIG)
            .private("UTF8Ext.extra.dll", DLL_OTHER);
        let utf8_path = package_path(dir.path(), &utf8);
        let report = install_subplugin(&game, &utf8_path).expect("install UTF8Ext");
        assert_eq!(report.name, "UTF8Ext");
        assert_eq!(report.version, StrictVersion::new(1, 2, 2));
        assert_eq!(report.status, PluginStatus::Installed);
        assert_eq!(
            report.config_installed,
            vec!["RExtPlugins/Configs/UTF8Ext/utf8ext_config.yaml".to_string()]
        );
        assert!(report.config_preserved.is_empty());

        let installed = plugin_dir(&game, "UTF8Ext");
        for (_, target, bytes) in utf8.plugin_files() {
            let relative = target
                .strip_prefix("RExtPlugins/SubPlugins/UTF8Ext/")
                .expect("plugin target");
            assert_file(&installed.join(relative), &bytes);
            assert_eq!(
                sha_hex(&fs::read(installed.join(relative)).expect("read installed")),
                sha_hex(&bytes)
            );
        }
        let installed_manifest = fs::read(installed.join("manifest.yaml")).expect("manifest");
        assert_eq!(
            parse_manifest_bytes(&installed_manifest).expect("installed manifest"),
            {
                let spec = &utf8;
                parse_manifest_bytes(&spec.manifest_yaml().into_bytes()).expect("package manifest")
            }
        );
        assert_file(
            &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
            CONFIG,
        );
        assert_file(
            &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
            CONFIG,
        );
        assert!(game.join("RExtPlugins/Logs/UTF8Ext").is_dir());
        assert_absent(&game.join(PLUGINS_YAML_REL));
        assert_eq!(staging_entries(&game), 0);

        let ime = PackageSpec::plugin("IMExt", "1.2.2")
            .dependency("UTF8Ext", ">=1.2.2")
            .config("imext_config.yaml", CONFIG);
        let ime_path = package_path(dir.path(), &ime);
        let ime_report = install_subplugin(&game, &ime_path).expect("install IMExt");
        assert_eq!(ime_report.status, PluginStatus::Installed);
        assert_file(&plugin_dir(&game, "IMExt").join("IMExt.dll"), &ime.dll);
        assert_file(
            &defaults_dir(&game, "IMExt", "1.2.2").join("imext_config.yaml"),
            CONFIG,
        );

        let view = read_installed_view(&game).expect("installed view");
        assert!(view.enabled.is_empty());
        assert_eq!(view.plugins.len(), 2);
        for name in ["UTF8Ext", "IMExt"] {
            assert_eq!(
                view.plugin(name).expect("installed plugin").status,
                PluginStatus::Installed
            );
            assert!(view
                .plugin(name)
                .expect("installed plugin")
                .broken_reasons
                .is_empty());
        }
    }

    #[test]
    fn rext_installer_preserves_existing_config() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        write(
            &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
            USER_CONFIG,
        );

        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install UTF8Ext");

        assert!(report.config_installed.is_empty());
        assert_eq!(
            report.config_preserved,
            vec!["RExtPlugins/Configs/UTF8Ext/utf8ext_config.yaml".to_string()]
        );
        assert_file(
            &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
            USER_CONFIG,
        );
        assert_file(
            &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
            CONFIG,
        );
    }

    fn parse_single_yaml_document(text: &str) -> Yaml {
        let documents = YamlLoader::load_from_str(text).expect("parse yaml");
        assert_eq!(documents.len(), 1, "expected exactly one YAML document");
        documents.into_iter().next().expect("document")
    }

    #[test]
    fn rext_installer_backfills_missing_config_key() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "Backfill").join("config.yaml");
        write(&target, b"# user\nuser_key: mine\n");

        let spec = PackageSpec::plugin("Backfill", "1.2.2").config(
            "config.yaml",
            b"# default\nuser_key: default\nextra: backfilled\n",
        );
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install Backfill");

        assert!(report.config_installed.is_empty());
        assert_eq!(
            report.config_merged,
            vec!["RExtPlugins/Configs/Backfill/config.yaml".to_string()]
        );
        assert!(report.config_preserved.is_empty());
        let text = fs::read_to_string(&target).expect("read merged config");
        let document = parse_single_yaml_document(&text);
        assert_eq!(document["user_key"], Yaml::String("mine".to_string()));
        assert_eq!(document["extra"], Yaml::String("backfilled".to_string()));
    }

    #[test]
    fn rext_installer_keeps_config_when_structure_matches() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "Complete").join("config.yaml");
        let user = b"alpha: mine\nbeta: also-mine\n";
        write(&target, user);

        let spec = PackageSpec::plugin("Complete", "1.2.2")
            .config("config.yaml", b"alpha: default\nbeta: default\n");
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install Complete");

        assert!(report.config_merged.is_empty());
        assert_eq!(
            report.config_preserved,
            vec!["RExtPlugins/Configs/Complete/config.yaml".to_string()]
        );
        assert_file(&target, user);

        // No backfill means no rewrite: quoted scalars keep their exact bytes
        // and are never normalized through the emitter.
        let quoted_target = config_dir(&game, "Quoted").join("config.yaml");
        let quoted = b"alpha: \"true\"\nspeed: \"077\"\n";
        write(&quoted_target, quoted);
        let quoted_spec = PackageSpec::plugin("Quoted", "1.2.2")
            .config("config.yaml", b"alpha: default\nspeed: default\n");
        let quoted_path = package_path(dir.path(), &quoted_spec);
        let quoted_report = install_subplugin(&game, &quoted_path).expect("install Quoted");
        assert!(quoted_report.config_merged.is_empty());
        assert_eq!(
            quoted_report.config_preserved,
            vec!["RExtPlugins/Configs/Quoted/config.yaml".to_string()]
        );
        assert_file(&quoted_target, quoted);
    }

    #[test]
    fn rext_installer_handles_unparseable_and_empty_config() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

        let broken_target = config_dir(&game, "Broken").join("config.yaml");
        let broken = b"alpha: [unterminated\n";
        write(&broken_target, broken);
        let broken_spec =
            PackageSpec::plugin("Broken", "1.2.2").config("config.yaml", b"alpha: default\n");
        let broken_path = package_path(dir.path(), &broken_spec);
        let broken_report = install_subplugin(&game, &broken_path).expect("install Broken");
        assert!(broken_report.config_merged.is_empty());
        assert_eq!(
            broken_report.config_preserved,
            vec!["RExtPlugins/Configs/Broken/config.yaml".to_string()]
        );
        assert_file(&broken_target, broken);

        let multi_target = config_dir(&game, "MultiDoc").join("config.yaml");
        let multi = b"alpha: mine\n---\nbeta: other\n";
        write(&multi_target, multi);
        let multi_spec = PackageSpec::plugin("MultiDoc", "1.2.2")
            .config("config.yaml", b"alpha: default\nbeta: default\n");
        let multi_path = package_path(dir.path(), &multi_spec);
        let multi_report = install_subplugin(&game, &multi_path).expect("install MultiDoc");
        assert!(multi_report.config_merged.is_empty());
        assert_eq!(
            multi_report.config_preserved,
            vec!["RExtPlugins/Configs/MultiDoc/config.yaml".to_string()]
        );
        assert_file(&multi_target, multi);

        let empty_target = config_dir(&game, "EmptyDoc").join("config.yaml");
        let empty = b"---\n";
        write(&empty_target, empty);
        let empty_spec =
            PackageSpec::plugin("EmptyDoc", "1.2.2").config("config.yaml", b"alpha: default\n");
        let empty_path = package_path(dir.path(), &empty_spec);
        let empty_report = install_subplugin(&game, &empty_path).expect("install EmptyDoc");
        assert_eq!(
            empty_report.config_merged,
            vec!["RExtPlugins/Configs/EmptyDoc/config.yaml".to_string()]
        );
        assert!(empty_report.config_preserved.is_empty());
        let text = fs::read_to_string(&empty_target).expect("read backfilled config");
        let document = parse_single_yaml_document(&text);
        assert_eq!(document["alpha"], Yaml::String("default".to_string()));
    }

    #[test]
    fn rext_installer_backfills_nested_config_and_keeps_user_sequences() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "Nested").join("config.yaml");
        write(&target, b"nested:\n  kept: mine\nlist:\n  - mine\n");

        let spec = PackageSpec::plugin("Nested", "1.2.2").config(
            "config.yaml",
            b"nested:\n  added: default\n  kept: default\nlist:\n  - default\n",
        );
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install Nested");

        assert_eq!(
            report.config_merged,
            vec!["RExtPlugins/Configs/Nested/config.yaml".to_string()]
        );
        let text = fs::read_to_string(&target).expect("read merged config");
        let document = parse_single_yaml_document(&text);
        assert_eq!(document["nested"]["kept"], Yaml::String("mine".to_string()));
        assert_eq!(
            document["nested"]["added"],
            Yaml::String("default".to_string())
        );
        assert_eq!(document["list"][0], Yaml::String("mine".to_string()));
        assert_eq!(document["list"].as_vec().expect("sequence").len(), 1);
    }

    #[test]
    fn rext_installer_preserves_non_yaml_config() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "Binary").join("settings.cfg");
        let user = b"user=1\n";
        write(&target, user);

        let spec = PackageSpec::plugin("Binary", "1.2.2").config("settings.cfg", b"default=1\n");
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install Binary");

        assert!(report.config_merged.is_empty());
        assert_eq!(
            report.config_preserved,
            vec!["RExtPlugins/Configs/Binary/settings.cfg".to_string()]
        );
        assert_file(&target, user);
    }

    #[test]
    fn rext_installer_config_merge_is_idempotent_across_reinstall() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target_rel = "RExtPlugins/Configs/Idem/config.yaml".to_string();
        let target = config_dir(&game, "Idem").join("config.yaml");
        let spec = PackageSpec::plugin("Idem", "1.2.2").config("config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);

        let first = install_subplugin(&game, &path).expect("first install");
        assert_eq!(first.config_installed, vec![target_rel.clone()]);
        assert!(first.config_merged.is_empty());

        let uninstall = uninstall_subplugin(&game, "Idem", false, false).expect("uninstall");
        assert_eq!(
            uninstall.retained_config_dir,
            Some(config_dir(&game, "Idem"))
        );

        let second = install_subplugin(&game, &path).expect("second install");
        assert_eq!(second.config_preserved, vec![target_rel.clone()]);
        assert!(second.config_merged.is_empty());
        assert_file(&target, CONFIG);

        let third = install_subplugin(&game, &path).expect("third install");
        assert_eq!(third.config_preserved, vec![target_rel]);
        assert!(third.config_merged.is_empty());
        assert_file(&target, CONFIG);
    }

    #[test]
    fn rext_installer_merge_writes_once_then_preserves() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "Once").join("config.yaml");
        write(&target, b"user_key: mine\n");

        let spec = PackageSpec::plugin("Once", "1.2.2")
            .config("config.yaml", b"user_key: default\nextra: default\n");
        let path = package_path(dir.path(), &spec);

        let first = install_subplugin(&game, &path).expect("first reinstall");
        assert_eq!(
            first.config_merged,
            vec!["RExtPlugins/Configs/Once/config.yaml".to_string()]
        );
        let after_merge = fs::read(&target).expect("read merged config");
        let document =
            parse_single_yaml_document(std::str::from_utf8(&after_merge).expect("merged utf8"));
        assert_eq!(document["extra"], Yaml::String("default".to_string()));

        let second = install_subplugin(&game, &path).expect("second reinstall");
        assert!(second.config_merged.is_empty());
        assert_eq!(
            second.config_preserved,
            vec!["RExtPlugins/Configs/Once/config.yaml".to_string()]
        );
        assert_file(&target, &after_merge);
    }

    #[test]
    fn rext_installer_merge_keeps_non_string_keys() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = config_dir(&game, "NumericKey").join("config.yaml");
        write(&target, b"1: mine\n");

        let spec = PackageSpec::plugin("NumericKey", "1.2.2")
            .config("config.yaml", b"1: default\nadded: backfilled\n");
        let path = package_path(dir.path(), &spec);
        let report = install_subplugin(&game, &path).expect("install NumericKey");

        assert_eq!(
            report.config_merged,
            vec!["RExtPlugins/Configs/NumericKey/config.yaml".to_string()]
        );
        let text = fs::read_to_string(&target).expect("read merged config");
        let document = parse_single_yaml_document(&text);
        let map = document.as_hash().expect("mapping");
        assert_eq!(
            map.get(&Yaml::Integer(1)),
            Some(&Yaml::String("mine".to_string()))
        );
        assert_eq!(
            map.get(&Yaml::String("added".to_string())),
            Some(&Yaml::String("backfilled".to_string()))
        );
    }

    #[test]
    fn rext_installer_enables_in_dependency_order_and_disables_one() {
        let (dir, game) = game_sandbox();
        prepare_installed_chain(&game, dir.path());

        let utf8 = enable_subplugin(&game, "UTF8Ext").expect("enable UTF8Ext");
        assert_eq!(utf8.enabled, vec!["UTF8Ext".to_string()]);
        assert!(utf8.changed);
        let repeated = enable_subplugin(&game, "UTF8Ext").expect("enable again");
        assert!(!repeated.changed);
        assert_eq!(repeated.enabled, vec!["UTF8Ext".to_string()]);
        let ime = enable_subplugin(&game, "IMExt").expect("enable IMExt");
        assert_eq!(
            ime.enabled,
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );

        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("UTF8Ext").expect("UTF8Ext").status,
            PluginStatus::Enabled
        );
        assert_eq!(
            view.plugin("IMExt").expect("IMExt").status,
            PluginStatus::Enabled
        );

        let disable = disable_subplugin(&game, "IMExt", false).expect("disable IMExt");
        assert_eq!(disable.enabled, vec!["UTF8Ext".to_string()]);
        assert!(disable.cascaded.is_empty());
        assert!(disable.changed);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string()]
        );
        let text = fs::read_to_string(game.join(PLUGINS_YAML_REL)).expect("read text");
        let utf8_offset = text.find("- UTF8Ext").expect("UTF8Ext entry");
        assert!(!text.contains("- IMExt"));
        assert!(utf8_offset > 0);
    }

    #[test]
    fn rext_installer_disable_blocks_dependents_and_cascades() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "B", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        enable_subplugin(&game, "B").expect("enable B");
        enable_subplugin(&game, "A").expect("enable A");
        let before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml before");

        let error = disable_subplugin(&game, "B", false).expect_err("dependent blocks");
        assert_eq!(error.code(), "installer.required_by_enabled");
        assert_eq!(error.spec_ref(), "§9.10");
        let InstallerError::RequiredByEnabled { dependents, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(dependents, &vec!["A".to_string()]);
        assert_eq!(
            fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml after block"),
            before
        );

        let report = disable_subplugin(&game, "B", true).expect("cascade disable B");
        assert_eq!(report.cascaded, vec!["A".to_string()]);
        assert_eq!(report.removed, vec!["A".to_string(), "B".to_string()]);
        assert!(report.enabled.is_empty());
        assert!(plugin_dir(&game, "A").is_dir());
        assert!(plugin_dir(&game, "B").is_dir());
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
    }

    #[test]
    fn rext_installer_enable_auto_enables_installed_dependency() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
        install_fixture_plugin(
            &game,
            "IMExt",
            "1.2.2",
            &[("UTF8Ext".to_string(), ">=1.2.2".to_string())],
        );

        let report = enable_subplugin(&game, "IMExt").expect("enable IMExt");
        assert_eq!(report.name, "IMExt");
        assert_eq!(report.status, PluginStatus::Enabled);
        assert_eq!(
            report.enabled,
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );
        assert!(report.changed);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("UTF8Ext").expect("UTF8Ext").status,
            PluginStatus::Enabled
        );
        assert_eq!(
            view.plugin("IMExt").expect("IMExt").status,
            PluginStatus::Enabled
        );

        let yaml_before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml before");
        let repeated = enable_subplugin(&game, "IMExt").expect("enable again");
        assert!(!repeated.changed);
        assert_eq!(repeated.enabled, report.enabled);
        assert_eq!(
            fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml after"),
            yaml_before,
            "idempotent enable must not rewrite plugins.yaml"
        );
    }

    #[test]
    fn rext_installer_enable_auto_enables_transitive_chain() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "A", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "B",
            "1.0.0",
            &[("A".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "C",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );

        let report = enable_subplugin(&game, "C").expect("enable C");
        assert_eq!(report.name, "C");
        assert_eq!(report.status, PluginStatus::Enabled);
        assert_eq!(
            report.enabled,
            vec!["A".to_string(), "B".to_string(), "C".to_string()]
        );
        assert!(report.changed);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["A".to_string(), "B".to_string(), "C".to_string()]
        );
        let view = read_installed_view(&game).expect("view");
        for name in ["A", "B", "C"] {
            assert_eq!(
                view.plugin(name).expect("plugin").status,
                PluginStatus::Enabled,
                "{name} must be enabled"
            );
        }
    }

    #[test]
    fn rext_installer_enable_auto_enables_partially_enabled_chain() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "A", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "B",
            "1.0.0",
            &[("A".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "C",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        enable_subplugin(&game, "A").expect("enable A");

        let report = enable_subplugin(&game, "C").expect("enable C");
        assert_eq!(report.name, "C");
        assert_eq!(report.status, PluginStatus::Enabled);
        assert_eq!(
            report.enabled,
            vec!["A".to_string(), "B".to_string(), "C".to_string()]
        );
        assert!(report.changed);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["A".to_string(), "B".to_string(), "C".to_string()],
            "already enabled A is kept once, then B and C are added"
        );
        let view = read_installed_view(&game).expect("view");
        for name in ["A", "B", "C"] {
            assert_eq!(
                view.plugin(name).expect("plugin").status,
                PluginStatus::Enabled,
                "{name} must be enabled"
            );
        }
    }

    #[test]
    fn rext_installer_enable_missing_dependency_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(
            &game,
            "X",
            "1.0.0",
            &[("Y".to_string(), ">=1.0.0".to_string())],
        );

        let error = enable_subplugin(&game, "X").expect_err("missing dependency");
        assert_eq!(error.code(), "installer.dependency_missing");
        assert_eq!(error.spec_ref(), "§9.8");
        let InstallerError::DependencyMissing { plugin, dependency } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "X");
        assert_eq!(dependency, "Y");
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_broken_dependency_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Y", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "X",
            "1.0.0",
            &[("Y".to_string(), ">=1.0.0".to_string())],
        );
        fs::remove_file(plugin_dir(&game, "Y").join("Y.dll")).expect("break Y");

        let error = enable_subplugin(&game, "X").expect_err("broken dependency");
        assert_eq!(error.code(), "installer.dependency_unreadable");
        assert_eq!(error.spec_ref(), "§9.8");
        let InstallerError::DependencyUnreadable {
            plugin, dependency, ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "X");
        assert_eq!(dependency, "Y");
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_unsatisfied_dependency_version_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Y", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "X",
            "1.0.0",
            &[("Y".to_string(), ">=2.0.0".to_string())],
        );

        let error = enable_subplugin(&game, "X").expect_err("version unsatisfied");
        assert_eq!(error.code(), "installer.dependency_version");
        assert_eq!(error.spec_ref(), "§7.4");
        let InstallerError::DependencyVersionUnsatisfied {
            plugin,
            dependency,
            required,
            installed,
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "X");
        assert_eq!(dependency, "Y");
        assert_eq!(required, ">=2.0.0");
        assert_eq!(*installed, StrictVersion::new(1, 0, 0));
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_validates_enabled_intermediate_dependency() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Base", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Mid",
            "1.0.0",
            &[("Base".to_string(), ">=2.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Top",
            "1.0.0",
            &[("Mid".to_string(), ">=1.0.0".to_string())],
        );
        // `Mid` is already enabled, yet its own dependency constraint on the
        // disabled `Base 1.0.0` is unsatisfied; enabling `Top` must validate
        // every reachable node before writing anything.
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Mid".to_string()])
            .expect("plugins.yaml");

        let error = enable_subplugin(&game, "Top").expect_err("unsatisfied intermediate");
        assert_eq!(error.code(), "installer.dependency_version");
        let InstallerError::DependencyVersionUnsatisfied {
            plugin,
            dependency,
            required,
            installed,
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "Mid");
        assert_eq!(dependency, "Base");
        assert_eq!(required, ">=2.0.0");
        assert_eq!(*installed, StrictVersion::new(1, 0, 0));
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["Mid".to_string()],
            "nothing is enabled when a reachable node fails validation"
        );
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("Top").expect("Top").status,
            PluginStatus::Installed
        );
        assert_eq!(
            view.plugin("Base").expect("Base").status,
            PluginStatus::Installed
        );
    }

    #[test]
    fn rext_installer_enable_cycle_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "B",
            "1.0.0",
            &[("A".to_string(), ">=1.0.0".to_string())],
        );

        let error = enable_subplugin(&game, "A").expect_err("dependency cycle");
        assert_eq!(error.code(), "installer.dependency_cycle");
        assert_eq!(error.spec_ref(), "§9.9");
        let InstallerError::DependencyCycle { plugins } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugins, &vec!["A".to_string(), "B".to_string()]);
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(view.plugin("A").expect("A").status, PluginStatus::Installed);
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_conflict_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Other", "2.0.0", &[]);
        let manifest = PackageSpec::plugin("Target", "1.0.0")
            .conflict("Other", ">=2.0.0")
            .manifest_yaml();
        write(
            &plugin_dir(&game, "Target").join("manifest.yaml"),
            manifest.as_bytes(),
        );
        write(&plugin_dir(&game, "Target").join("Target.dll"), b"MZ");

        let error = enable_subplugin(&game, "Target").expect_err("conflict");
        assert_eq!(error.code(), "installer.conflict");
        assert_eq!(error.spec_ref(), "§7.4");
        let InstallerError::Conflict {
            plugin,
            conflicting,
            source,
            ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "Target");
        assert_eq!(conflicting, "Other");
        assert_eq!(*source, ConflictSource::PackageDeclares);
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("Target").expect("Target").status,
            PluginStatus::Installed
        );
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_conflicting_dependency_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "A", "1.0.0", &[]);
        install_fixture_plugin(&game, "Other", "2.0.0", &[]);
        let manifest = PackageSpec::plugin("B", "1.0.0")
            .dependency("A", ">=1.0.0")
            .conflict("Other", ">=2.0.0")
            .manifest_yaml();
        write(
            &plugin_dir(&game, "B").join("manifest.yaml"),
            manifest.as_bytes(),
        );
        write(&plugin_dir(&game, "B").join("B.dll"), b"MZ");
        install_fixture_plugin(
            &game,
            "X",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );

        let error = enable_subplugin(&game, "X").expect_err("dependency conflict");
        assert_eq!(error.code(), "installer.conflict");
        let InstallerError::Conflict {
            plugin,
            conflicting,
            ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "B");
        assert_eq!(conflicting, "Other");
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        for name in ["A", "B", "X"] {
            assert_eq!(
                view.plugin(name).expect("plugin").status,
                PluginStatus::Installed,
                "{name} must stay disabled"
            );
        }
        assert!(view.enabled.is_empty());
    }

    #[test]
    fn rext_installer_enable_cycle_with_enabled_node_writes_nothing() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "B",
            "1.0.0",
            &[("A".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["A".to_string()]).expect("plugins.yaml");

        let error = enable_subplugin(&game, "B").expect_err("dependency cycle");
        assert_eq!(error.code(), "installer.dependency_cycle");
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["A".to_string()]
        );
    }

    // TC-UN-002: uninstalling an enabled plugin needs no prior disable; its
    // `plugins.yaml` entry is dropped and the user configuration is kept.
    #[test]
    fn rext_installer_uninstall_enabled_plugin_drops_yaml_entry_and_keeps_config() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "B", "1.0.0", &[]);
        write(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
        write(
            &defaults_dir(&game, "B", "1.0.0").join("default.yaml"),
            CONFIG,
        );
        enable_subplugin(&game, "B").expect("enable B");

        let report = uninstall_subplugin(&game, "B", false, false).expect("uninstall enabled B");
        assert_eq!(report.name, "B");
        assert!(report.cascaded.is_empty());
        assert_absent(&plugin_dir(&game, "B"));
        assert!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
                .expect("plugins.yaml")
                .is_empty(),
            "the uninstall drops the enabled entry"
        );
        assert_file(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
        let defaults_root = game.join(DEFAULTS_REL).join("B");
        assert_absent(&defaults_root);
        assert_eq!(report.removed_defaults_dir, Some(defaults_root));
        assert_eq!(report.removed_config_dir, None);
        assert_eq!(report.retained_config_dir, Some(config_dir(&game, "B")));
        assert_eq!(staging_entries(&game), 0);

        let error = uninstall_subplugin(&game, "B", false, false).expect_err("already removed");
        assert_eq!(error.code(), "installer.plugin_not_installed");
    }

    // TC-UN-003: enabled dependents block the uninstall with a structured
    // list; `force` uninstalls them farthest-first, then the target.
    #[test]
    fn rext_installer_uninstall_force_cascades_enabled_dependents() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "C", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "B",
            "1.0.0",
            &[("C".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        enable_subplugin(&game, "C").expect("enable C");
        enable_subplugin(&game, "B").expect("enable B");
        enable_subplugin(&game, "A").expect("enable A");
        write(&config_dir(&game, "A").join("user.yaml"), USER_CONFIG);
        write(&config_dir(&game, "C").join("user.yaml"), USER_CONFIG);

        let error = uninstall_subplugin(&game, "C", false, false).expect_err("dependent blocks");
        assert_eq!(error.code(), "installer.dependents_enabled");
        assert_eq!(error.spec_ref(), "§9.12");
        let InstallerError::DependentsEnabled { name, dependents } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(name, "C");
        assert_eq!(dependents, &vec!["B".to_string()]);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml untouched"),
            vec!["C".to_string(), "B".to_string(), "A".to_string()]
        );

        let report = uninstall_subplugin(&game, "C", true, true).expect("forced cascade");
        assert_eq!(report.name, "C");
        assert_eq!(report.cascaded, vec!["A".to_string(), "B".to_string()]);
        for name in ["A", "B", "C"] {
            assert_absent(&plugin_dir(&game, name));
        }
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
        // `remove_config` also applies to the cascaded dependents.
        assert_absent(&config_dir(&game, "C"));
        assert_absent(&config_dir(&game, "A"));
    }

    // TC-UN-005 (CP-A-11): a three-level cascade uninstalls farthest
    // dependents first (Gamma, Beta, Alpha).
    #[test]
    fn rext_installer_uninstall_three_level_cascade_orders_dependents_first() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Gamma",
            "1.0.0",
            &[("Beta".to_string(), ">=1.0.0".to_string())],
        );
        enable_subplugin(&game, "Alpha").expect("enable Alpha");
        enable_subplugin(&game, "Beta").expect("enable Beta");
        enable_subplugin(&game, "Gamma").expect("enable Gamma");

        let report = uninstall_subplugin(&game, "Alpha", false, true).expect("forced cascade");
        assert_eq!(report.name, "Alpha");
        assert_eq!(
            report.cascaded,
            vec!["Gamma".to_string(), "Beta".to_string()]
        );
        for name in ["Alpha", "Beta", "Gamma"] {
            assert_absent(&plugin_dir(&game, name));
        }
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
    }

    // TC-UN-006 (CP-A-14): `remove_config` also deletes the cascaded
    // dependents' configuration directories.
    #[test]
    fn rext_installer_uninstall_force_remove_config_cascades_to_dependents() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Gamma",
            "1.0.0",
            &[("Beta".to_string(), ">=1.0.0".to_string())],
        );
        enable_subplugin(&game, "Alpha").expect("enable Alpha");
        enable_subplugin(&game, "Beta").expect("enable Beta");
        enable_subplugin(&game, "Gamma").expect("enable Gamma");
        for name in ["Alpha", "Beta", "Gamma"] {
            write(&config_dir(&game, name).join("user.yaml"), USER_CONFIG);
        }

        let report = uninstall_subplugin(&game, "Alpha", true, true).expect("forced cascade");
        assert_eq!(
            report.cascaded,
            vec!["Gamma".to_string(), "Beta".to_string()]
        );
        for name in ["Alpha", "Beta", "Gamma"] {
            assert_absent(&plugin_dir(&game, name));
            assert_absent(&config_dir(&game, name));
        }
    }

    // TC-UN-004: installed but disabled dependents stay in place (the scan
    // reports them); they neither block the uninstall nor get removed.
    #[test]
    fn rext_installer_uninstall_leaves_disabled_dependent_in_place() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "B", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );

        let report = uninstall_subplugin(&game, "B", false, false).expect("uninstall B");
        assert!(report.cascaded.is_empty());
        assert_absent(&plugin_dir(&game, "B"));
        assert!(plugin_dir(&game, "A").is_dir(), "A is left installed");

        let error = enable_subplugin(&game, "A").expect_err("A lost its dependency");
        assert_eq!(error.code(), "installer.dependency_missing");
        let InstallerError::DependencyMissing { dependency, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(dependency, "B");
    }

    // TC-UN-007: an enabled plugin with an unreadable manifest has unknown
    // dependency edges; a forced uninstall removes it instead of leaving a
    // dangling enabled entry behind.
    #[test]
    fn rext_installer_uninstall_force_cascades_broken_enabled_dependent() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write(
            &plugin_dir(&game, "Beta").join("manifest.yaml"),
            b"- not a manifest\n",
        );
        write_plugins_yaml(
            &game.join(PLUGINS_YAML_REL),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");
        let view = read_installed_view(&game).expect("view");
        let beta = view.plugin("Beta").expect("Beta");
        assert_eq!(beta.status, PluginStatus::Broken);
        assert!(beta.manifest.is_none(), "the manifest must be unreadable");

        let error = uninstall_subplugin(&game, "Alpha", false, false)
            .expect_err("the unknown dependent blocks the uninstall");
        assert_eq!(error.code(), "installer.dependents_enabled");

        let report = uninstall_subplugin(&game, "Alpha", false, true).expect("forced cascade");
        assert_eq!(report.name, "Alpha");
        assert_eq!(report.cascaded, vec!["Beta".to_string()]);
        for name in ["Alpha", "Beta"] {
            assert_absent(&plugin_dir(&game, name));
        }
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
    }

    #[test]
    fn rext_installer_install_preconditions_are_structured() {
        let (dir, game) = game_sandbox();
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("core missing");
        assert_eq!(error.code(), "installer.core_not_installed");
        assert_eq!(error.spec_ref(), "§9.8");
        assert_absent(&game.join(MANAGER_REL));

        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        fs::remove_file(game.join("RExtPlugins/RExtCore/RExtCore.dll")).expect("remove core dll");
        let error = install_subplugin(&game, &path).expect_err("core broken");
        assert_eq!(error.code(), "installer.core_unavailable");
        assert_absent(&game.join(MANAGER_REL));
    }

    #[test]
    fn rext_installer_install_rejects_incompatible_core() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").compat("1.1.0");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("incompatible");
        assert_eq!(error.code(), "compat.core_mismatch");
        assert_eq!(error.spec_ref(), "§7.3");
        let InstallerError::Compat(source) = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(source.required, StrictVersion::new(1, 1, 0));
        assert_eq!(source.current, StrictVersion::new(1, 0, 0));
        assert_eq!(
            error.to_string(),
            "RExtCore compatibility mismatch: UTF8Ext, required=1.1.0, current=1.0.0"
        );
        assert_absent(&plugin_dir(&game, "UTF8Ext"));
        assert_absent(&game.join(MANAGER_REL));
    }

    #[test]
    fn rext_installer_enable_checks_core_compatibility() {
        let (dir, game) = game_sandbox();
        prepare_installed_chain(&game, dir.path());
        // Downgrade the core compatibility baseline after the install.
        write(
            &game.join("RExtPlugins/RExtCore/manifest.yaml"),
            core_manifest("1.2.2", "2.0.0", SHA_EXE).as_bytes(),
        );

        let error = enable_subplugin(&game, "UTF8Ext").expect_err("incompatible core");
        assert_eq!(error.code(), "compat.core_mismatch");
        let InstallerError::Compat(source) = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(source.required, StrictVersion::new(1, 0, 0));
        assert_eq!(source.current, StrictVersion::new(2, 0, 0));
        assert_absent(&game.join(PLUGINS_YAML_REL));
    }

    #[test]
    fn rext_installer_install_rejects_patch_level_core_mismatch() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.0.1", "1.0.1", SHA_EXE);
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").compat("1.0.2");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("patch baseline too high");
        let InstallerError::Compat(source) = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(source.required, StrictVersion::new(1, 0, 2));
        assert_eq!(source.current, StrictVersion::new(1, 0, 1));
        assert_eq!(error.spec_ref(), "§7.3");
    }

    #[test]
    fn rext_installer_install_rejects_original_exe_mismatch() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").original_sha(SHA_EXE_OTHER);
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("original exe mismatch");
        assert_eq!(error.code(), "installer.original_exe_mismatch");
        assert_eq!(error.spec_ref(), "§7.5");
        let InstallerError::OriginalExeMismatch {
            expected, declared, ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(expected.to_string(), SHA_EXE);
        assert_eq!(declared.to_string(), SHA_EXE_OTHER);
    }

    #[test]
    fn rext_installer_install_checks_dependencies_and_names() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

        let missing = PackageSpec::plugin("IMExt", "1.2.2").dependency("UTF8Ext", ">=1.2.2");
        let path = package_path(dir.path(), &missing);
        let error = install_subplugin(&game, &path).expect_err("dependency missing");
        assert_eq!(error.code(), "installer.dependency_missing");

        install_fixture_plugin(&game, "UTF8Ext", "1.0.0", &[]);
        let error = install_subplugin(&game, &path).expect_err("version unsatisfied");
        assert_eq!(error.code(), "installer.dependency_version");
        let InstallerError::DependencyVersionUnsatisfied { installed, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(*installed, StrictVersion::new(1, 0, 0));

        install_fixture_plugin(&game, "Case", "1.0.0", &[]);
        let conflicting = PackageSpec::plugin("case", "1.0.0");
        let path = package_path(dir.path(), &conflicting);
        let error = install_subplugin(&game, &path).expect_err("name conflict");
        assert_eq!(error.code(), "installer.name_conflict");
        assert_eq!(error.spec_ref(), "§6.6");
        let InstallerError::NameConflict { installed, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(installed, "Case");
        let view = read_installed_view(&game).expect("installed view");
        assert!(view.plugins.iter().all(|plugin| plugin.name != "case"));
    }

    #[test]
    fn rext_installer_install_checks_conflicts() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Other", "2.0.0", &[]);

        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").conflict("Other", ">=2.0.0");
        let path = package_path(dir.path(), &spec);
        let error = install_subplugin(&game, &path).expect_err("conflict");
        assert_eq!(error.code(), "installer.conflict");
        assert_eq!(error.spec_ref(), "§7.4");
        let InstallerError::Conflict { source, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(*source, ConflictSource::PackageDeclares);
        assert_absent(&plugin_dir(&game, "UTF8Ext"));
    }

    #[test]
    fn rext_installer_install_checks_dependent_ranges() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0 <2.0.0".to_string())],
        );

        let outside_version = PackageSpec::plugin("B", "2.0.0");
        let outside_path = package_path(dir.path(), &outside_version);
        let error = install_subplugin(&game, &outside_path).expect_err("dependent range broken");
        assert_eq!(error.code(), "installer.dependent_version");
        assert_eq!(error.spec_ref(), "§9.8");
        let InstallerError::DependentVersionUnsatisfied {
            dependent,
            required,
            version,
            ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(dependent, "A");
        assert_eq!(required, ">=1.0.0 <2.0.0");
        assert_eq!(*version, StrictVersion::new(2, 0, 0));
        assert_absent(&plugin_dir(&game, "B"));

        let allowed = PackageSpec::plugin("B", "1.5.0");
        install_subplugin(&game, &package_path(dir.path(), &allowed)).expect("range satisfied");
        assert!(plugin_dir(&game, "B").join("B.dll").is_file());

        // A reinstall of the same package is checked the same way and must not
        // replace the compatible installed version.
        let error = install_subplugin(&game, &outside_path).expect_err("reinstall out of range");
        assert_eq!(error.code(), "installer.dependent_version");
        let installed = parse_manifest_bytes(
            &fs::read(plugin_dir(&game, "B").join("manifest.yaml")).expect("manifest"),
        )
        .expect("installed manifest");
        assert_eq!(installed.version, StrictVersion::new(1, 5, 0));
    }

    #[test]
    fn rext_installer_installs_game_files_and_backs_up_originals() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let target = "media/packages/vanilla/fonts/test.ttf";
        write(&game.join(target), USER_CONFIG);

        let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file(target, DLL_OTHER);
        let report = install_subplugin(&game, &package_path(dir.path(), &spec))
            .expect("gameFiles must install");

        assert_file(&game.join(target), DLL_OTHER);
        let installed = report
            .game_files
            .iter()
            .find(|file| file.target == target)
            .expect("game file report");
        let backup = installed.backup.as_ref().expect("original backed up");
        assert_file(backup, USER_CONFIG);

        // Uninstall restores the pre-install original (spec §9.12 step 3).
        let uninstall = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");
        assert_file(&game.join(target), USER_CONFIG);
        assert!(uninstall.game_files.iter().any(|outcome| {
            matches!(outcome, GameFileOutcome::Restored { target: restored, .. } if restored == target)
        }));
    }

    #[test]
    fn rext_installer_rejects_reserved_game_files_target() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file("rwr_game.exe", DLL_OTHER);
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("reserved target rejected");
        assert_eq!(error.code(), "manifest.invalid_target");
        assert_eq!(error.spec_ref(), "§6.5");
        assert_absent(&game.join(MANAGER_REL));
    }

    #[test]
    fn rext_installer_rejects_file_at_plugin_directory() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let occupied = plugin_dir(&game, "UTF8Ext");
        write(&occupied, b"user owned file");
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("file is not a directory target");
        assert_eq!(error.code(), "installer.target_conflict");
        assert_eq!(error.spec_ref(), "§9.3");
        assert_file(&occupied, b"user owned file");
        assert_absent(&game.join(MANAGER_REL));
    }

    #[test]
    fn rext_installer_reinstall_backs_up_old_plugin_directory() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL)
            .config("utf8ext_config.yaml", CONFIG);
        install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

        let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL_OTHER)
            .config("utf8ext_config.yaml", DLL_OTHER);
        let report =
            install_subplugin(&game, &package_path(dir.path(), &second)).expect("reinstall");
        assert_eq!(report.status, PluginStatus::Installed);
        let backup_dir = report.backup_dir.expect("plugin directory backed up");
        assert_file(
            &backup_dir.join("RExtPlugins/SubPlugins/UTF8Ext/UTF8Ext.dll"),
            DLL,
        );
        assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL_OTHER);
        // The user configuration from the first install is preserved.
        assert_file(
            &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
            CONFIG,
        );
        assert_file(
            &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
            DLL_OTHER,
        );
        assert_eq!(read_installed_view(&game).expect("view").plugins.len(), 1);
        assert_eq!(staging_entries(&game), 0);
    }

    #[test]
    fn rext_installer_restore_backup_directory_is_exact_sync() {
        let dir = sandbox();
        let backup = dir.path().join("backup/Plugin");
        let target = dir.path().join("target/Plugin");
        write(&backup.join("keep.txt"), b"keep");
        write(&backup.join("nested/kept.bin"), b"kept");
        write(&target.join("keep.txt"), b"stale");
        write(&target.join("nested/kept.bin"), b"kept");
        write(&target.join("extra.txt"), b"extra");
        write(&target.join("nested/extra.bin"), b"extra");

        restore_backup(&backup, &target).expect("restore directory");

        assert_file(&target.join("keep.txt"), b"keep");
        assert_file(&target.join("nested/kept.bin"), b"kept");
        assert_absent(&target.join("extra.txt"));
        assert_absent(&target.join("nested/extra.bin"));
    }

    #[test]
    fn rext_installer_backup_failure_cleans_orphan_backups() {
        let dir = sandbox();
        let game = dir.path().join("game");
        fs::create_dir_all(&game).expect("game dir");
        write(&game.join("keep.txt"), b"keep");
        fs::create_dir_all(game.join("old_dir")).expect("old dir");
        write(&game.join("old_dir/file.txt"), b"old");
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).expect("outside dir");
        if !try_symlink_dir(&outside, &game.join("old_dir/link")) {
            eprintln!("skipping backup failure test: cannot create directory link");
            return;
        }

        let mut transaction = Transaction::begin(&game).expect("begin");
        let staged = transaction
            .stage_bytes("payload.bin", b"new")
            .expect("stage");
        transaction
            .replace_file(
                "new.txt",
                &staged,
                Sha256Hex::parse(&sha_hex(b"new")).expect("sha"),
            )
            .expect("replace");
        transaction.delete_path("keep.txt").expect("delete keep");
        transaction.delete_path("old_dir").expect("delete old_dir");

        let error = transaction.commit().expect_err("backup must fail");
        assert_eq!(error.code(), "installer.io");
        assert_file(&game.join("keep.txt"), b"keep");
        assert_file(&game.join("old_dir/file.txt"), b"old");
        assert_absent(&game.join("new.txt"));
        assert_eq!(staging_entries(&game), 0);
        let backups = fs::read_dir(manager_dir(&game).join("backups"))
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(backups, 0, "orphan backup root must be removed");
    }

    #[test]
    fn rext_installer_rollback_failure_keeps_journal() {
        let dir = sandbox();
        let game = dir.path().join("game");
        fs::create_dir_all(&game).expect("game dir");
        let transaction = Transaction::begin(&game).expect("begin");
        let journal = Journal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            txid: transaction.txid().to_string(),
            status: JournalStatus::Prepared,
            created_dirs: Vec::new(),
            operations: vec![JournalOperation {
                target: "payload.txt".to_string(),
                kind: JournalKind::Replace,
                backup: Some("RExtPlugins/missing-backup.bin".to_string()),
                expected_sha256: None,
            }],
        };
        let journal_path = manager_dir(&game)
            .join("journal")
            .join(format!("{}.json", transaction.txid()));
        write(
            &journal_path,
            &serde_json::to_vec_pretty(&journal).expect("serialize journal"),
        );

        let cause = InstallerError::Io {
            context: "injected rollback failure".to_string(),
            message: "injected".to_string(),
        };
        let error = transaction.rollback_after_commit(cause);
        assert_eq!(error.code(), "installer.rollback");
        assert!(matches!(error, InstallerError::TransactionRollback { .. }));
        assert!(
            journal_path.is_file(),
            "failed rollback journal must be kept"
        );
        let journal: Journal =
            serde_json::from_slice(&fs::read(&journal_path).expect("journal")).expect("parse");
        assert_eq!(journal.status, JournalStatus::RollbackFailed);
    }

    #[test]
    fn rext_installer_failed_commit_rolls_back_via_journal() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

        let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
        write(&defaults_target, b"old native template\n");
        write(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
        make_unwritable(&defaults_target);
        let before = snapshot_payload_tree(&game);

        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);
        let error = install_subplugin(&game, &path).expect_err("injected failure");
        restore_writable(&defaults_target);
        assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "failed install must not change the payload tree"
        );
        assert_absent(&plugin_dir(&game, "UTF8Ext"));
        assert_absent(&config_dir(&game, "UTF8Ext"));
        assert_absent(&game.join("RExtPlugins/Logs/UTF8Ext"));
        assert_file(&defaults_target, b"old native template\n");
        assert_file(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
        assert_eq!(staging_entries(&game), 0);

        let journals = journal_entries(&game);
        assert!(
            journals.is_empty(),
            "successfully rolled back journal must be removed"
        );
        let backups: Vec<PathBuf> = fs::read_dir(manager_dir(&game).join("backups"))
            .expect("backups dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        assert_eq!(backups.len(), 1, "backups must be kept for inspection");
        let backup_root = &backups[0];
        assert!(
            backup_root.is_dir(),
            "backups must be kept for inspection: {}",
            backup_root.display()
        );
        assert_file(
            &backup_root
                .join("RExtPlugins/.rext-manager/defaults/UTF8Ext/1.2.2/utf8ext_config.yaml"),
            b"old native template\n",
        );

        // The game tree is usable afterwards: a retry succeeds.
        let report = install_subplugin(&game, &path).expect("retry after rollback");
        assert_eq!(report.status, PluginStatus::Installed);
        assert_file(&defaults_target, CONFIG);
    }

    #[test]
    fn rext_installer_failed_reinstall_restores_previous_plugin() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL)
            .config("utf8ext_config.yaml", CONFIG);
        install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

        let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
        make_unwritable(&defaults_target);
        let before = snapshot_payload_tree(&game);

        let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL_OTHER)
            .config("utf8ext_config.yaml", DLL_OTHER);
        let error = install_subplugin(&game, &package_path(dir.path(), &second))
            .expect_err("injected failure");
        restore_writable(&defaults_target);
        assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "failed reinstall must restore the previous payload tree"
        );
        assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
        assert_file(&defaults_target, CONFIG);
        let view = read_installed_view(&game).expect("view");
        assert_eq!(view.plugins.len(), 1);
        assert_eq!(
            view.plugin("UTF8Ext").expect("plugin").status,
            PluginStatus::Installed
        );
        assert_eq!(staging_entries(&game), 0);
        let journals = journal_entries(&game);
        assert_eq!(journals.len(), 1, "only the first install journal remains");
        assert_eq!(journals[0].status, JournalStatus::Committed);
        let backups: Vec<PathBuf> = fs::read_dir(manager_dir(&game).join("backups"))
            .expect("backups dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        assert_eq!(backups.len(), 1, "failed reinstall backup must be kept");
        assert_file(
            &backups[0].join("RExtPlugins/SubPlugins/UTF8Ext/UTF8Ext.dll"),
            DLL,
        );
        assert_file(
            &backups[0]
                .join("RExtPlugins/.rext-manager/defaults/UTF8Ext/1.2.2/utf8ext_config.yaml"),
            CONFIG,
        );
    }

    #[test]
    fn rext_installer_failed_reinstall_removes_new_subdirectories() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL)
            .config("utf8ext_config.yaml", CONFIG);
        install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

        let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
        make_unwritable(&defaults_target);
        let before = snapshot_payload_tree(&game);

        // A private payload may install into a nested target; the new
        // subdirectory must disappear on rollback.
        let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
            .dll(DLL_OTHER)
            .private_target("nested.dll", "sub/foo.dll", DLL_OTHER)
            .config("utf8ext_config.yaml", DLL_OTHER);
        let error = install_subplugin(&game, &package_path(dir.path(), &second))
            .expect_err("injected failure");
        restore_writable(&defaults_target);
        assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

        assert_absent(&plugin_dir(&game, "UTF8Ext").join("sub"));
        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "rollback must remove directories created by the failed reinstall"
        );
    }

    #[test]
    fn rext_installer_install_and_enable_runs_enable_after_commit() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);

        let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
        assert_eq!(report.install.status, PluginStatus::Installed);
        assert!(report.enable_error.is_none());
        let enable = report.enable.expect("enable step");
        assert_eq!(enable.status, PluginStatus::Enabled);
        assert_eq!(enable.enabled, vec!["UTF8Ext".to_string()]);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string()]
        );
        assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
    }

    // TC-IE-002: "install and enable" enables the installed dependency chain
    // first, so a disabled dependency no longer blocks the enable step.
    #[test]
    fn rext_installer_install_and_enable_cascades_disabled_dependency() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
        let spec = PackageSpec::plugin("IMExt", "1.2.2")
            .dependency("UTF8Ext", ">=1.2.2")
            .config("imext_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);

        let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
        assert!(report.enable_error.is_none());
        let enable = report.enable.expect("enable step");
        assert_eq!(enable.name, "IMExt");
        assert_eq!(enable.status, PluginStatus::Enabled);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string(), "IMExt".to_string()],
            "the dependency loads before its dependent"
        );
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("UTF8Ext").expect("UTF8Ext").status,
            PluginStatus::Enabled
        );
        assert_eq!(
            view.plugin("IMExt").expect("IMExt").status,
            PluginStatus::Enabled
        );
    }

    // TC-IE-003: a dependency chain that cannot be enabled is reported as a
    // partial success: the install stays, the target stays disabled.
    #[test]
    fn rext_installer_install_and_enable_reports_broken_dependency_partially() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Base", "1.2.2", &[]);
        install_fixture_plugin(
            &game,
            "Mid",
            "1.2.2",
            &[("Base".to_string(), ">=1.2.2".to_string())],
        );
        fs::remove_file(plugin_dir(&game, "Base").join("Base.dll")).expect("break Base");
        let spec = PackageSpec::plugin("Top", "1.2.2")
            .dependency("Mid", ">=1.2.2")
            .config("top_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);

        let report = install_and_enable_subplugin(&game, &path).expect("install succeeds");
        assert_eq!(report.install.status, PluginStatus::Installed);
        assert!(report.enable.is_none(), "the target must not be enabled");
        let error = report.enable_error.expect("structured enable failure");
        assert_eq!(error.code(), "installer.dependency_unreadable");
        assert_eq!(error.spec_ref(), "§9.8");
        let InstallerError::DependencyUnreadable {
            plugin, dependency, ..
        } = &error
        else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(plugin, "Mid");
        assert_eq!(dependency, "Base");

        // The install transaction committed before the enable step; only the
        // enable step failed, so the files stay installed.
        assert_file(&plugin_dir(&game, "Top").join("Top.dll"), DLL);
        assert_file(&config_dir(&game, "Top").join("top_config.yaml"), CONFIG);
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("Top").expect("Top").status,
            PluginStatus::Installed
        );
        assert!(!view.enabled.iter().any(|name| names_conflict(name, "Top")));
    }

    // TC-IE-004 (CP-A-21): a three-level chain is enabled dependency-first.
    #[test]
    fn rext_installer_install_and_enable_cascades_three_level_chain() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Gamma",
            "1.0.0",
            &[("Beta".to_string(), ">=1.0.0".to_string())],
        );
        let spec = PackageSpec::plugin("Gamma", "1.0.0").dependency("Beta", ">=1.0.0");
        let path = package_path(dir.path(), &spec);

        let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
        assert!(report.enable_error.is_none());
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()]
        );
    }

    // TC-IE-005 (CP-A-22): a diamond chain ends in a valid topological order
    // (Alpha first, Delta last, every dependency before its dependent).
    #[test]
    fn rext_installer_install_and_enable_cascades_diamond_chain() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Gamma",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        install_fixture_plugin(
            &game,
            "Delta",
            "1.0.0",
            &[
                ("Beta".to_string(), ">=1.0.0".to_string()),
                ("Gamma".to_string(), ">=1.0.0".to_string()),
            ],
        );
        let spec = PackageSpec::plugin("Delta", "1.0.0")
            .dependency("Beta", ">=1.0.0")
            .dependency("Gamma", ">=1.0.0");
        let path = package_path(dir.path(), &spec);

        let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
        assert!(report.enable_error.is_none());
        let enabled = read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml");
        assert_eq!(enabled.len(), 4, "all four plugins enabled: {enabled:?}");
        assert_eq!(enabled.first().map(String::as_str), Some("Alpha"));
        assert_eq!(enabled.last().map(String::as_str), Some("Delta"));
        let position = |name: &str| {
            enabled
                .iter()
                .position(|entry| entry == name)
                .unwrap_or_else(|| panic!("{name} missing from {enabled:?}"))
        };
        assert!(position("Alpha") < position("Beta"));
        assert!(position("Alpha") < position("Gamma"));
        assert!(position("Beta") < position("Delta"));
        assert!(position("Gamma") < position("Delta"));
    }

    #[test]
    fn rext_installer_plugins_yaml_write_failure_keeps_install() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
        install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install UTF8Ext");

        let plugins_yaml = game.join(PLUGINS_YAML_REL);
        write(&plugins_yaml, b"enabled: []\n");
        make_unwritable(&plugins_yaml);
        let error = enable_subplugin(&game, "UTF8Ext").expect_err("plugins.yaml locked");
        restore_writable(&plugins_yaml);

        assert_eq!(error.code(), "plugins_yaml.io");
        assert_eq!(error.spec_ref(), "§5.2");
        assert_eq!(
            fs::read(&plugins_yaml).expect("plugins.yaml"),
            b"enabled: []\n"
        );
        assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
    }

    #[test]
    fn rext_installer_rejects_symlinked_plugin_directory_when_supported() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let outside = game.parent().expect("sandbox").join("outside-plugin");
        fs::create_dir_all(&outside).expect("outside dir");
        let subplugins = game.join(SUBPLUGINS_REL);
        fs::create_dir_all(&subplugins).expect("subplugins dir");
        let plugin_dir = plugin_dir(&game, "UTF8Ext");
        if !try_symlink_dir(&outside, &plugin_dir) {
            eprintln!("skipping symlinked plugin directory test: cannot create directory link");
            return;
        }
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("symlink rejected");
        assert_eq!(error.code(), "installer.symlink_target");
        assert_absent(&outside.join("UTF8Ext.dll"));
        assert_absent(&outside.join("manifest.yaml"));
    }

    #[test]
    fn rext_installer_rejects_symlinked_subplugins_when_supported() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let outside = game.parent().expect("sandbox").join("outside-subplugins");
        fs::create_dir_all(&outside).expect("outside dir");
        let subplugins = game.join(SUBPLUGINS_REL);
        if !try_symlink_dir(&outside, &subplugins) {
            eprintln!("skipping symlinked SubPlugins test: cannot create directory link");
            return;
        }
        let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("symlink rejected");
        assert_eq!(error.code(), "installer.symlink_target");
        assert_absent(&outside.join("UTF8Ext"));
        assert_absent(&game.join(MANAGER_REL));
    }

    /// Directory symlinks need extra privileges on Windows; junctions are used
    /// as an unprivileged fallback.
    fn try_symlink_dir(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            if std::os::windows::fs::symlink_dir(target, link).is_ok() {
                return true;
            }
            std::process::Command::new("cmd")
                .arg("/C")
                .arg("mklink")
                .arg("/J")
                .arg(link.display().to_string().replace('/', "\\"))
                .arg(target.display().to_string().replace('/', "\\"))
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    // -----------------------------------------------------------------------
    // CP4c fixtures: a synthetic original EXE and a synthetic RExtCore package
    // (spec §8 / §9.4). Expected hashes are computed with independent SHA-256
    // and a §8.3 encoder written from the spec text — never derived from the
    // identify / fingerprint code under test.
    // -----------------------------------------------------------------------

    const CORE_DLL: &[u8] = b"MZ\x90\x00 synthetic RExtCore payload";
    const CORE_DLL_V2: &[u8] = b"MZ\x90\x00 synthetic RExtCore payload v2";
    const CORE_CONFIG: &[u8] = b"# RExtCore config\nkey: default\n";
    const GAME_VERSION_LABEL: &str = "1.98.1";
    /// Safe-to-patch area inside the fixture `.text` (raw 0x200..0x400).
    const PATCH_FOA_FIRST: u64 = 0x280;
    const PATCH_FOA_SECOND: u64 = 0x300;
    /// `.rsrc` raw range of the fixture; the version write may relocate it.
    const RSRC_RAW_START: usize = 0x800;
    const RSRC_RAW_END: usize = 0xC00;

    fn patch_writes_a() -> Vec<(u64, Vec<u8>)> {
        vec![
            (PATCH_FOA_FIRST, vec![0xDE, 0xAD, 0xBE, 0xEF]),
            (PATCH_FOA_SECOND, vec![0x11, 0x22, 0x33, 0x44, 0x55]),
        ]
    }

    fn patch_writes_b() -> Vec<(u64, Vec<u8>)> {
        vec![
            (PATCH_FOA_FIRST, vec![0x01, 0x02, 0x03, 0x04]),
            (PATCH_FOA_SECOND, vec![0xA5; 8]),
        ]
    }

    /// Three section synthetic PE (`.text`, `.rsrc`, `.reloc`).
    fn original_exe_sections() -> Vec<TestSection> {
        let mut rsrc = resource_blob(0x2000, &icon_resources());
        assert!(rsrc.len() <= 0x400);
        rsrc.resize(0x400, 0);
        vec![
            TestSection {
                name: ".text",
                virtual_address: 0x1000,
                virtual_size: 0x200,
                raw_address: 0x200,
                raw_size: 0x200,
                data: vec![0x90; 0x200],
            },
            TestSection {
                name: ".rsrc",
                virtual_address: 0x2000,
                virtual_size: 0x400,
                raw_address: RSRC_RAW_START as u32,
                raw_size: 0x400,
                data: rsrc,
            },
            TestSection {
                name: ".reloc",
                virtual_address: 0x3000,
                virtual_size: 0x100,
                raw_address: 0x600,
                raw_size: 0x200,
                data: reloc_section_bytes(),
            },
        ]
    }

    fn patch_u32(target: &mut [u8], offset: usize, value: u32) {
        target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// The synthetic pristine `rwr_game.exe`.
    fn original_exe() -> Vec<u8> {
        let mut bytes = build_pe(&original_exe_sections(), false);
        // `build_pe` leaves the alignment fields zero; the §8.4 writer needs
        // them on the relocation path.
        patch_u32(&mut bytes, 0x58 + 32, 0x1000); // SectionAlignment
        patch_u32(&mut bytes, 0x58 + 36, 0x200); // FileAlignment
        patch_u32(&mut bytes, 0x58 + 56, 0x3fff); // SizeOfImage
        bytes
    }

    /// §8.3 fingerprint encoded straight from the spec text over the
    /// non-`.rsrc` fixture sections.
    fn reference_fingerprint(sections: &[TestSection]) -> String {
        let mut hasher = Sha256::new();
        hasher.update(b"RWR-PATCHED-SECTIONS-v1\0");
        for section in sections {
            if section.name == ".rsrc" {
                continue;
            }
            let name = section.name.as_bytes();
            hasher.update((name.len() as u32).to_le_bytes());
            hasher.update(name);
            hasher.update(section.virtual_address.to_le_bytes());
            hasher.update(section.virtual_size.to_le_bytes());
            hasher.update(section.raw_address.to_le_bytes());
            hasher.update(section.raw_size.to_le_bytes());
            hasher.update(&section.data);
        }
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Fixture sections with `writes` applied (the expected post-patch state).
    fn patched_sections(writes: &[(u64, Vec<u8>)]) -> Vec<TestSection> {
        let mut sections = original_exe_sections();
        let raw_address = sections[0].raw_address as usize;
        for (foa, bytes) in writes {
            let start = *foa as usize - raw_address;
            sections[0].data[start..start + bytes.len()].copy_from_slice(bytes);
        }
        sections
    }

    fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) {
        let file = fs::File::create(path).expect("create package");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(name.as_str(), options).expect("zip entry");
            zip.write_all(bytes).expect("write zip entry");
        }
        zip.finish().expect("finish zip");
    }

    /// One `patchInfo.replacements` entry for `exe` (spec §8.2).
    fn replacement_yaml(exe: &str, writes: &[(u64, Vec<u8>)]) -> String {
        let mut yaml =
            format!("    {exe}:\n      patchedSectionFingerprint: null\n      writes:\n");
        for (foa, bytes) in writes {
            yaml.push_str(&format!(
                "      - foa: {foa}\n        bytes: {}\n",
                base64::engine::general_purpose::STANDARD.encode(bytes)
            ));
        }
        yaml
    }

    /// Synthetic `kind: core` package targeting the fixture EXE.
    fn core_package(
        sandbox: &Path,
        label: &str,
        original_sha: &str,
        writes: &[(u64, Vec<u8>)],
    ) -> PathBuf {
        core_package_ex(
            sandbox,
            label,
            &CoreManifestSpec::core(original_sha, replacement_yaml("rwr_game.exe", writes)),
        )
    }

    /// Knobs of the synthetic `kind: core` package (spec §6.3).
    struct CoreManifestSpec {
        name: String,
        entry_dll: String,
        version: String,
        compat: String,
        original_sha: String,
        /// Raw body under `patchInfo.replacements`.
        replacements_yaml: String,
        /// Declared `patchedSectionFingerprint` of the `rwr_game.exe` entry.
        prefill_fingerprint: String,
        /// `originalInfo.rwr_game.exe.gameVersionLabel`.
        game_version_label: String,
        /// Core payload DLL bytes.
        dll: Vec<u8>,
        /// Core native configuration bytes.
        config: Vec<u8>,
    }

    impl CoreManifestSpec {
        /// The RExtCore baseline the edge-case tests vary.
        fn core(original_sha: &str, replacements_yaml: String) -> Self {
            Self {
                name: "RExtCore".to_string(),
                entry_dll: "RExtCore.dll".to_string(),
                version: "1.2.2".to_string(),
                compat: "1.0.0".to_string(),
                original_sha: original_sha.to_string(),
                replacements_yaml,
                prefill_fingerprint: "null".to_string(),
                game_version_label: GAME_VERSION_LABEL.to_string(),
                dll: CORE_DLL.to_vec(),
                config: CORE_CONFIG.to_vec(),
            }
        }
    }

    /// Synthetic `kind: core` package with the identity / `patchInfo` knobs
    /// the edge-case tests need (spec §6.3).
    fn core_package_ex(sandbox: &Path, label: &str, spec: &CoreManifestSpec) -> PathBuf {
        let CoreManifestSpec {
            name,
            entry_dll,
            version,
            compat,
            original_sha,
            replacements_yaml,
            prefill_fingerprint,
            game_version_label,
            dll,
            config,
        } = spec;
        let manifest = format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: {compat}\n\
             entryDll: {entry_dll}\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {original_sha}\n\
             \x20   gameVersionLabel: {game_version_label}\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             {replacements_yaml}\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{entry_dll}\n\
             \x20   target: RExtPlugins/RExtCore/{entry_dll}\n\
             \x20   sha256: {}\n\
             \x20 gameFiles: []\n\
             \x20 config:\n\
             \x20 - path: payload/config/rextcore_config.yaml\n\
             \x20   target: RExtPlugins/Configs/{name}/rextcore_config.yaml\n\
             \x20   sha256: {}\n",
            sha_hex(dll),
            sha_hex(config),
        );
        let manifest = manifest.replace(
            "patchedSectionFingerprint: null",
            &format!("patchedSectionFingerprint: {prefill_fingerprint}"),
        );
        let path = sandbox.join(format!("RExtCore-{label}.rextpkg"));
        write_zip(
            &path,
            &[
                ("manifest.yaml".to_string(), manifest.into_bytes()),
                (format!("payload/plugin/{entry_dll}"), dll.clone()),
                (
                    "payload/config/rextcore_config.yaml".to_string(),
                    config.clone(),
                ),
            ],
        );
        path
    }

    /// Sandbox with a synthetic pristine `rwr_game.exe`; returns the EXE bytes
    /// and its independently computed SHA-256.
    fn game_with_original_exe() -> (TempDir, PathBuf, Vec<u8>, String) {
        let (dir, game) = game_sandbox();
        let exe = original_exe();
        write(&game.join(GAME_EXE_REL), &exe);
        let original_sha = sha_hex(&exe);
        (dir, game, exe, original_sha)
    }

    fn install_core_package(
        game: &Path,
        sandbox: &Path,
        label: &str,
        original_sha: &str,
        writes: &[(u64, Vec<u8>)],
    ) -> CoreInstallReport {
        let package = core_package(sandbox, label, original_sha, writes);
        install_rext_core(game, &package).expect("install RExtCore")
    }

    /// Byte-exact patch assertion: every write lands verbatim and no byte
    /// outside a write changes — except the documented §8.4 version-write
    /// surface (resource data directory, `.rsrc` section row and raw range),
    /// which `add_version_resource` is allowed to update.
    fn assert_patched_exe(exe: &[u8], original: &[u8], writes: &[(u64, Vec<u8>)]) {
        for (foa, bytes) in writes {
            let start = *foa as usize;
            assert_eq!(
                &exe[start..start + bytes.len()],
                bytes.as_slice(),
                "patch write at {foa:#x}"
            );
        }
        // Section table row of `.rsrc` (2nd row) and the resource data
        // directory of the optional header.
        const OPTIONAL_START: usize = 0x58;
        const RSRC_ROW_START: usize = OPTIONAL_START + 224 + 40;
        let resource_directory = OPTIONAL_START + 96 + 2 * 8;
        for (index, (before, after)) in original.iter().zip(exe).enumerate() {
            let version_write_surface = (RSRC_RAW_START..RSRC_RAW_END).contains(&index)
                || (resource_directory..resource_directory + 8).contains(&index)
                || (RSRC_ROW_START..RSRC_ROW_START + 40).contains(&index)
                || (OPTIONAL_START + 56..OPTIONAL_START + 60).contains(&index);
            if version_write_surface {
                continue;
            }
            let in_write = writes.iter().any(|(foa, bytes)| {
                (index as u64) >= *foa && (index as u64) < *foa + bytes.len() as u64
            });
            if in_write {
                continue;
            }
            assert_eq!(
                before, after,
                "byte {index:#x} outside a write must not change"
            );
        }
    }

    fn installed_core_manifest(game: &Path) -> Manifest {
        let bytes = fs::read(game.join(format!("{CORE_REL}/manifest.yaml"))).expect("manifest");
        parse_manifest_bytes(&bytes).expect("parse installed manifest")
    }

    fn backfilled_fingerprint(manifest: &Manifest) -> Option<String> {
        manifest
            .patch_info
            .as_ref()?
            .replacements
            .iter()
            .find(|(exe, _)| exe == GAME_EXE_REL)?
            .1
            .patched_section_fingerprint
            .map(|fingerprint| fingerprint.to_string())
    }

    /// Shipped-test-tree shape (RExt plugin test package 2.0.0): the EXE
    /// digest differs from the declared `originalExeSha256`, but its §8.3
    /// fingerprint equals the declared `patchedSectionFingerprint`. The whole
    /// core lifecycle must work on that fingerprint basis.
    #[test]
    fn rext_core_lifecycle_accepts_declared_fingerprint_with_foreign_digest() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        // Writes inside the excluded `.rsrc` raw data (the fingerprint skips
        // that section entirely): like the real sample patch table, these
        // writes preserve the fingerprint, so the declared
        // `patchedSectionFingerprint` is valid for pristine and patched
        // alike.
        let fixture = PeImage::parse(&original).expect("parse fixture exe");
        let rsrc = fixture
            .sections()
            .iter()
            .find(|section| section.name == EXCLUDED_SECTION)
            .expect("fixture .rsrc");
        let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
        let writes = vec![(mid as u64, b"RE".to_vec())];
        let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
        assert_eq!(
            section_fingerprint(&apply_patch(&original, &writes).expect("apply fixture patch"))
                .expect("patched fingerprint"),
            declared_fingerprint,
            "fixture writes must preserve the fingerprint"
        );
        let spec = CoreManifestSpec {
            prefill_fingerprint: declared_fingerprint.to_string(),
            ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
        };
        let package = core_package_ex(dir.path(), "fp", &spec);

        let report = install_rext_core(&game, &package).expect("fingerprint-basis install");
        assert_eq!(report.status, CoreStatus::Active);
        // The backup keeps the actual build, not the declared digest.
        assert_eq!(
            sha_hex(&fs::read(&report.original_backup).expect("backup")),
            original_sha
        );
        // The written tags carry the declared original digest.
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("patched exe");
        let tags = PeImage::parse(&exe)
            .expect("parse patched exe")
            .read_version_info()
            .expect("tags");
        assert_eq!(tags.original_sha256.as_deref(), Some(SHA_EXE_OTHER));

        // Disable needs no enabled plugins (none exist here) and restores the
        // actual build despite the digest mismatch.
        disable_rext_core(&game).expect("disable");
        let restored = fs::read(game.join(GAME_EXE_REL)).expect("restored exe");
        assert_eq!(sha_hex(&restored), original_sha);

        // Re-enable patches from the fingerprint-verified backup.
        let enabled = enable_rext_core(&game).expect("enable");
        assert!(enabled.changed);

        // Uninstall restores the shipped build again and keeps the backup.
        let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
        assert!(uninstalled.exe_restored);
        assert_eq!(
            uninstalled.exe_sha256.to_string(),
            original_sha,
            "restored EXE is the shipped build"
        );
        assert!(game.join(ORIGINAL_EXE_BACKUP_REL).exists(), "backup kept");
    }

    /// Full toolbox lifecycle over the shipped tree of the RExt plugin test
    /// package 2.0.0 (`REXT_SAMPLE_ZIP` = the 261212 zip): core install on
    /// the fingerprint basis, scan status, sub-plugin disable, core
    /// disable/enable and uninstall, with the shipped EXE round-tripping
    /// byte-exactly.
    #[test]
    #[ignore = "requires REXT_SAMPLE_ZIP pointing at the RExt 2.0.0 test package zip"]
    fn rext_sample_shipped_tree_core_lifecycle() {
        let Some(raw) = std::env::var_os("REXT_SAMPLE_ZIP") else {
            eprintln!("REXT_SAMPLE_ZIP not set; shipped-tree lifecycle skipped");
            return;
        };
        let bytes = fs::read(&raw).expect("read test package zip");
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("open test package zip");
        let (dir, game) = game_sandbox();
        let mut core_package_path = None;
        for index in 0..archive.len() {
            let mut file = archive.by_index(index).expect("zip entry");
            let name = file.name().to_string();
            let shipped = name == "installed/rwr_game.exe"
                || name.starts_with("installed/RExtPlugins/")
                || name == "RExtCore-2.0.0.rextpkg"
                || name == "RExtCore-1.2.2.rextpkg";
            if !shipped || name.ends_with('/') {
                continue;
            }
            let mut contents = Vec::new();
            file.read_to_end(&mut contents).expect("read entry");
            drop(file);
            if name.starts_with("RExtCore-") && name.ends_with(".rextpkg") {
                let path = dir.path().join(&name);
                write(&path, &contents);
                core_package_path = Some(path);
            } else {
                let rel = name.strip_prefix("installed/").expect("installed prefix");
                write(&game.join(rel), &contents);
            }
        }
        let Some(core_package) = core_package_path else {
            eprintln!("no RExtCore package in zip; shipped-tree lifecycle skipped");
            return;
        };
        let shipped_sha = sha_hex(&fs::read(game.join(GAME_EXE_REL)).expect("shipped exe"));

        // Core install on the fingerprint basis: the shipped EXE has no
        // VERSIONINFO and its digest differs from the declared original.
        let report = install_rext_core(&game, &core_package).expect("core install");
        assert_eq!(report.status, CoreStatus::Active);
        assert_eq!(
            sha_hex(&fs::read(&report.original_backup).expect("backup")),
            shipped_sha,
            "backup keeps the shipped build"
        );
        assert_eq!(
            backfilled_fingerprint(&installed_core_manifest(&game)).as_deref(),
            Some(report.section_fingerprint.to_string()).as_deref()
        );

        // Scan: core Active; the three shipped sub-plugins enabled.
        let view = read_installed_view(&game).expect("scan");
        let core_view = view.core.as_ref().expect("core view");
        assert_eq!(core_view.status, CoreStatus::Active);
        assert_eq!(view.enabled.len(), 3, "shipped plugins.yaml enabled list");

        // The disable cascades the enabled sub-plugins, dependents first.
        disable_rext_core(&game).expect("core disable");
        assert!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
                .expect("plugins.yaml")
                .is_empty(),
            "the core disable cascades every enabled sub-plugin"
        );
        assert_eq!(
            sha_hex(&fs::read(game.join(GAME_EXE_REL)).expect("restored exe")),
            shipped_sha,
            "disable restores the shipped build byte-exactly"
        );
        enable_rext_core(&game).expect("core enable");

        let uninstalled = uninstall_rext_core(&game, false).expect("core uninstall");
        assert!(uninstalled.exe_restored);
        assert_eq!(uninstalled.exe_sha256.to_string(), shipped_sha);
        assert!(game.join(ORIGINAL_EXE_BACKUP_REL).exists(), "backup kept");
    }

    // TC-IC-001 / TC-IC-003 / TC-IC-004 / TC-TX-002
    #[test]
    fn rext_core_install_patches_exe_writes_tags_and_backfills_manifest() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let writes = patch_writes_a();
        let report = install_core_package(&game, dir.path(), "a", &original_sha, &writes);

        // TC-IC-001: byte-exact patch, nothing else touched.
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("read patched exe");
        assert_patched_exe(&exe, &original, &writes);
        assert_ne!(exe, original);

        // TC-IC-003: identify == Managed and the four tags read back.
        let tags = PeImage::parse(&exe)
            .expect("parse patched exe")
            .read_version_info()
            .expect("read tags");
        assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
        let fingerprint = tags.section_fingerprint.clone().expect("fingerprint tag");
        assert_eq!(report.section_fingerprint.to_string(), fingerprint);
        assert_eq!(tags.game_version.as_deref(), Some(GAME_VERSION_LABEL));
        let timestamp = tags.patched_timestamp.as_deref().expect("timestamp tag");
        assert_eq!(timestamp.len(), 20, "ISO8601 shape: {timestamp}");
        assert!(timestamp.ends_with('Z'), "ISO8601 UTC: {timestamp}");
        let original_hash = Sha256Hex::parse(&original_sha).expect("original hash");
        assert_eq!(
            identify_exe(&exe, &[original_hash]).expect("identify"),
            ExeIdentity::Managed(tags)
        );

        // TC-IC-004: backfilled manifest fingerprint == recomputed fingerprint.
        let expected_fingerprint = reference_fingerprint(&patched_sections(&writes));
        assert_eq!(fingerprint, expected_fingerprint);
        assert_eq!(
            backfilled_fingerprint(&installed_core_manifest(&game)),
            Some(fingerprint)
        );

        // §8.5 step 3: pristine backup exists and hashes to originalExeSha256.
        let backup = fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("original backup");
        assert_eq!(backup, original);
        assert_eq!(sha_hex(&backup), original_sha);

        // §5.1: ogre_init.cfg is byte exact (54 bytes, CRLF).
        assert_eq!(OGRE_INIT_CFG_CONTENT.len(), 54);
        assert_eq!(
            OGRE_INIT_CFG_CONTENT,
            b"PluginFolder=.\\RExtPlugins\\RExtCore\r\nPlugin=RExtCore\r\n"
        );
        assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);

        // §9.4 step 12: empty plugins.yaml on first install.
        assert!(game.join(PLUGINS_YAML_REL).is_file());
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            Vec::<String>::new()
        );
        assert!(report.plugins_yaml_created);

        // §9.4 steps 8-10: core DLL, config, Logs.
        assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL);
        assert_file(
            &game.join("RExtPlugins/Configs/RExtCore/rextcore_config.yaml"),
            CORE_CONFIG,
        );
        assert!(game.join("RExtPlugins/Logs/RExtCore").is_dir());
        assert_eq!(report.status, CoreStatus::Active);

        // TC-TX-002: staging is cleaned up and no journal is left in flight —
        // committed journals are deliberately kept as evidence (spec §9.3).
        assert_eq!(staging_entries(&game), 0);
        let journals = journal_entries(&game);
        assert!(
            journals
                .iter()
                .all(|journal| journal.status == JournalStatus::Committed),
            "no journal may stay prepared after a successful install: {journals:?}"
        );
    }

    // TC-DC-001 / TC-DC-003 / TC-EC-001 / TC-UC-001 / TC-UC-003
    #[test]
    fn rext_core_disable_enable_uninstall_round_trip() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        // A disabled sub-plugin must survive the core uninstall (spec §9.7).
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        let writes = patch_writes_a();
        let install = install_core_package(&game, dir.path(), "a", &original_sha, &writes);

        // TC-DC-001: disable restores the pristine EXE byte for byte.
        let disabled = disable_rext_core(&game).expect("disable");
        assert!(disabled.changed);
        assert_eq!(disabled.status, CoreStatus::Disabled);
        assert_file(&game.join(GAME_EXE_REL), &original);
        // Core files and plugins.yaml are kept (spec §9.5 step 3).
        assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL);
        assert!(game.join(PLUGINS_YAML_REL).is_file());

        // TC-EC-001 / TC-DC-003: enable re-patches; disable restores again.
        let enabled = enable_rext_core(&game).expect("enable");
        assert!(enabled.changed);
        assert_eq!(enabled.status, CoreStatus::Active);
        assert_eq!(enabled.section_fingerprint, install.section_fingerprint);
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("read re-patched exe");
        assert_patched_exe(&exe, &original, &writes);
        let tags = PeImage::parse(&exe)
            .expect("parse re-patched exe")
            .read_version_info()
            .expect("read tags");
        assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
        assert_eq!(
            tags.section_fingerprint,
            Some(install.section_fingerprint.to_string())
        );
        // The manifest backfill stays correct after the re-patch.
        assert_eq!(
            backfilled_fingerprint(&installed_core_manifest(&game)),
            Some(install.section_fingerprint.to_string())
        );

        let disabled_again = disable_rext_core(&game).expect("disable again");
        assert!(disabled_again.changed);
        assert_file(&game.join(GAME_EXE_REL), &original);

        // TC-UC-001 / TC-UC-003: uninstall with an empty enabled list.
        let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
        assert!(!uninstalled.exe_restored, "EXE was already pristine");
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_absent(&game.join(CORE_REL));
        assert_absent(&game.join(OGRE_INIT_CFG_REL));
        assert_absent(&game.join(PLUGINS_YAML_REL));
        // Disabled sub-plugin directories are retained.
        assert!(plugin_dir(&game, "Alpha").is_dir());
        assert_file(&plugin_dir(&game, "Alpha").join("Alpha.dll"), b"MZ");
        // Configs and Logs are kept by default (spec §9.7 step 4).
        assert_file(
            &game.join("RExtPlugins/Configs/RExtCore/rextcore_config.yaml"),
            CORE_CONFIG,
        );
        assert!(game.join("RExtPlugins/Logs/RExtCore").is_dir());
        // The pristine backup survives for a future reinstall.
        assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
        assert_eq!(
            sha_hex(&fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).unwrap()),
            original_sha
        );
        let view = read_installed_view(&game).expect("view");
        assert!(view.core.is_none());
    }

    // TC-UC-004 (plus the managed-EXE restore of §9.7 step 2)
    #[test]
    fn rext_core_uninstall_remove_config_deletes_user_files() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let writes = patch_writes_a();
        install_core_package(&game, dir.path(), "a", &original_sha, &writes);

        // Uninstall while managed: the pristine EXE comes back (spec §9.7 step 2).
        let report = uninstall_rext_core(&game, true).expect("uninstall with remove_config");
        assert!(report.exe_restored);
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_absent(&game.join("RExtPlugins/Configs/RExtCore"));
        assert_absent(&game.join("RExtPlugins/Logs/RExtCore"));
        assert_absent(&game.join("RExtPlugins/.rext-manager/defaults/RExtCore"));
        assert!(report.removed_config_dir.is_some());
        assert!(report.removed_logs_dir.is_some());
        assert!(report.removed_defaults_dir.is_some());
        assert!(report.retained_config_dir.is_none());
        assert!(report.retained_logs_dir.is_none());
    }

    // TC-IC-002: reinstall over a managed EXE with new writes.
    #[test]
    fn rext_core_reinstall_over_managed_exe_uses_backup_baseline() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()])
            .expect("plugins.yaml");

        let first = install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        assert!(
            !first.plugins_yaml_created,
            "an existing plugins.yaml must be preserved"
        );

        let writes_b = patch_writes_b();
        // Whole-directory replacement: a stale file and a corrupted loader
        // config inside the core dir must both be gone/rewritten (spec §9.4
        // step 13 / §5.1).
        write(
            &game.join(CORE_REL).join("stale.dll"),
            b"stale private file",
        );
        write(&game.join(OGRE_INIT_CFG_REL), b"stale ogre config");
        let second = install_core_package(&game, dir.path(), "b", &original_sha, &writes_b);

        // The new writes win; the old ones are gone.
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("read reinstalled exe");
        assert_patched_exe(&exe, &original, &writes_b);
        assert_ne!(
            &exe[PATCH_FOA_FIRST as usize..PATCH_FOA_FIRST as usize + 4],
            &[0xDE, 0xAD, 0xBE, 0xEF]
        );
        // Fresh tags and a fresh fingerprint, both consistent.
        let tags = PeImage::parse(&exe)
            .expect("parse exe")
            .read_version_info()
            .expect("read tags");
        assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
        assert_ne!(second.section_fingerprint, first.section_fingerprint);
        assert_eq!(
            tags.section_fingerprint,
            Some(second.section_fingerprint.to_string())
        );
        assert_eq!(
            backfilled_fingerprint(&installed_core_manifest(&game)),
            Some(second.section_fingerprint.to_string())
        );
        // The core directory is a new file set and ogre_init.cfg is rewritten.
        assert_absent(&game.join(CORE_REL).join("stale.dll"));
        assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);
        // The pristine backup stays the pre-RExt original: not overwritten,
        // not duplicated.
        assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
        let originals: Vec<PathBuf> = fs::read_dir(game.join(MANAGER_REL).join("backups/original"))
            .expect("originals dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .collect();
        assert_eq!(originals.len(), 1, "exactly one pristine backup");
        // The enabled list survives the reinstall (spec §9.4 step 12).
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["Alpha".to_string()]
        );
    }

    // TC-IC-005: unknown modification blocks the install (spec §8.5).
    #[test]
    fn rext_core_install_rejects_unknown_exe() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        // A valid PE without tags whose hash matches no known original.
        let mut unknown = original_exe();
        unknown[0x250] ^= 0xFF;
        write(&game.join(GAME_EXE_REL), &unknown);

        let package = core_package(dir.path(), "a", &original_sha, &patch_writes_a());
        let error = install_rext_core(&game, &package).expect_err("unknown EXE");
        assert_eq!(error.code(), "installer.exe_unknown");
        assert_eq!(error.spec_ref(), "§8.5");
        assert_file(&game.join(GAME_EXE_REL), &unknown);
        assert_absent(&game.join(MANAGER_REL));
        assert_absent(&game.join(CORE_REL));
    }

    // TC-IC-006: managed EXE with a mismatched pristine backup (spec §8.5 step 4).
    #[test]
    fn rext_core_install_rejects_managed_exe_with_mismatched_backup() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");
        write(&game.join(ORIGINAL_EXE_BACKUP_REL), b"not the original");

        let package = core_package(dir.path(), "b", &original_sha, &patch_writes_b());
        let error = install_rext_core(&game, &package).expect_err("backup mismatch");
        assert_eq!(error.code(), "installer.original_backup_mismatch");
        assert_eq!(error.spec_ref(), "§8.5");
        // The managed EXE is untouched.
        assert_file(&game.join(GAME_EXE_REL), &managed_before);
    }

    // TC-EC-003 / TC-EC-004 (and the uninstall of a missing backup).
    #[test]
    fn rext_core_lifecycle_rejects_missing_original_backup() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
        let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");

        // Enable on the already active EXE is a no-op: the backup is never
        // consulted, so a missing one cannot fail it (spec §9.5).
        let report = enable_rext_core(&game).expect("enable no-op on active EXE");
        assert!(!report.changed);

        for (label, attempt) in [
            ("disable", disable_rext_core(&game).map(|_| ())),
            ("uninstall", uninstall_rext_core(&game, false).map(|_| ())),
        ] {
            let error = attempt.expect_err(&format!("{label} must reject a missing backup"));
            assert_eq!(error.code(), "installer.original_backup_missing", "{label}");
            assert_eq!(error.spec_ref(), "§8.5", "{label}");
        }
        // Nothing was written without the verified backup.
        assert_file(&game.join(GAME_EXE_REL), &managed_before);
        assert!(game.join(CORE_REL).is_dir());
    }

    /// Disabling must comment the `Plugin=RExtCore` line in the game-root
    /// `ogre_init.cfg` — the pristine executable reads that file
    /// independently of the patch, so a surviving line keeps loading the
    /// core after a disable (spec §9.5).
    #[test]
    fn rext_disable_comments_external_core_load_line() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let root_ogre = game.join("ogre_init.cfg");
        write(
            &root_ogre,
            b"PluginFolder=.\\plugins\r\nPlugin=RExtCore\r\nPlugin=OtherMod\r\n",
        );

        let report = disable_rext_core(&game).expect("disable");
        assert!(report.changed);
        assert_file(
            &root_ogre,
            b"PluginFolder=.\\plugins\r\n# Plugin=RExtCore\r\nPlugin=OtherMod\r\n",
        );

        // Uninstall clears the same line (§9.7). The EXE already is the
        // pristine original after the disable, so uninstall needs no restore.
        let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
        assert!(!uninstalled.exe_restored);
        assert!(
            !fs::read_to_string(&root_ogre)
                .expect("root ogre")
                .lines()
                .any(|line| line.trim().eq_ignore_ascii_case("Plugin=RExtCore")),
            "uninstall must leave the line commented"
        );
    }

    /// A no-op disable (pristine EXE, no backup — shipped-tree shape) must
    /// still clear the external load line: the user-visible state stays
    /// `changed = false` while the load source is removed.
    #[test]
    fn rext_disable_noop_still_comments_external_core_load_line() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        // Shipped-tree shape: pristine EXE, no backup, external line present.
        write(&game.join(GAME_EXE_REL), &original);
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
        let root_ogre = game.join("ogre_init.cfg");
        write(&root_ogre, b"Plugin=RExtCore\r\n");

        let report = disable_rext_core(&game).expect("no-op disable");
        assert!(!report.changed, "the EXE already is in the disabled state");
        assert!(report.txid.is_some(), "the ogre edit runs in a transaction");
        assert_file(&root_ogre, b"# Plugin=RExtCore\r\n");

        // A second disable is a full no-op (no line left to comment).
        let again = disable_rext_core(&game).expect("second disable");
        assert!(!again.changed);
        assert!(again.txid.is_none());
    }

    /// Shipped-tree shape without any backup: enabling must patch the
    /// pristine declared build in place and backfill the missing backup
    /// (spec §9.5 step 2, fingerprint-basis form) instead of failing with
    /// `installer.original_backup_missing`.
    #[test]
    fn rext_core_enable_backfills_backup_on_pristine_declared_build() {
        let (dir, game, original, _original_sha) = game_with_original_exe();
        let fixture = PeImage::parse(&original).expect("parse fixture exe");
        let rsrc = fixture
            .sections()
            .iter()
            .find(|section| section.name == EXCLUDED_SECTION)
            .expect("fixture .rsrc");
        let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
        let writes = vec![(mid as u64, b"RE".to_vec())];
        let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
        let spec = CoreManifestSpec {
            prefill_fingerprint: declared_fingerprint.to_string(),
            ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
        };
        let package = core_package_ex(dir.path(), "fp", &spec);
        install_rext_core(&game, &package).expect("fingerprint-basis install");
        // Revert to the exact shipped-tree shape: pristine EXE, no backup.
        write(&game.join(GAME_EXE_REL), &original);
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

        let report = enable_rext_core(&game).expect("enable without a backup");
        assert!(report.changed, "the pristine EXE must be patched");
        assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.core.map(|core| core.status),
            Some(CoreStatus::Active),
            "the core must read back as active"
        );
    }

    /// Disabling a pristine declared build needs no backup at all: the EXE
    /// already is in the disabled state, so the toggle is a no-op instead of
    /// failing with `installer.original_backup_missing`.
    #[test]
    fn rext_core_disable_noop_on_pristine_declared_build_without_backup() {
        let (dir, game, original, _original_sha) = game_with_original_exe();
        let fixture = PeImage::parse(&original).expect("parse fixture exe");
        let rsrc = fixture
            .sections()
            .iter()
            .find(|section| section.name == EXCLUDED_SECTION)
            .expect("fixture .rsrc");
        let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
        let writes = vec![(mid as u64, b"RE".to_vec())];
        let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
        let spec = CoreManifestSpec {
            prefill_fingerprint: declared_fingerprint.to_string(),
            ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
        };
        let package = core_package_ex(dir.path(), "fp", &spec);
        install_rext_core(&game, &package).expect("fingerprint-basis install");
        write(&game.join(GAME_EXE_REL), &original);
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
        let pristine_before = fs::read(game.join(GAME_EXE_REL)).expect("pristine exe");

        let report = disable_rext_core(&game).expect("disable without a backup");
        assert!(!report.changed, "the EXE already is in the disabled state");
        assert_file(&game.join(GAME_EXE_REL), &pristine_before);
        assert!(
            !game.join(ORIGINAL_EXE_BACKUP_REL).exists(),
            "a no-op disable must not create a backup"
        );
    }

    // TC-DC-002 / TC-UC-002: core uninstall still requires disabled
    // sub-plugins; core disable cascades them instead of erroring.
    #[test]
    fn rext_core_disable_cascades_subplugins_and_uninstall_still_requires_disabled() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()])
            .expect("plugins.yaml");
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");

        // TC-UC-002: uninstall still refuses while a sub-plugin is enabled.
        let error =
            uninstall_rext_core(&game, true).expect_err("enabled sub-plugin blocks uninstall");
        assert_eq!(error.code(), "installer.core_uninstall_has_plugins");
        assert_eq!(error.spec_ref(), "§9.7");
        assert_file(&game.join(GAME_EXE_REL), &managed_before);
        assert!(game.join(CORE_REL).is_dir());

        // TC-DC-002: one disable action cascades the sub-plugins and the core.
        let report = disable_rext_core(&game).expect("disable cascades");
        assert_eq!(report.status, CoreStatus::Disabled);
        assert!(report.changed);
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("Alpha").expect("Alpha").status,
            PluginStatus::Installed,
            "the sub-plugin is disabled but kept"
        );
        assert_ne!(
            fs::read(game.join(GAME_EXE_REL)).expect("restored exe"),
            managed_before,
            "the core disable still restores the pristine EXE"
        );
    }

    // TC-DC-003: the cascade disables dependents before their dependencies, so
    // disabling a dependency never stops at `installer.required_by_enabled`.
    #[test]
    fn rext_core_disable_cascades_dependency_chain() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_fixture_plugin(&game, "Base", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Top",
            "1.0.0",
            &[("Base".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &game.join(PLUGINS_YAML_REL),
            &["Base".to_string(), "Top".to_string()],
        )
        .expect("plugins.yaml");
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

        let report = disable_rext_core(&game).expect("disable cascades the chain");
        assert_eq!(report.status, CoreStatus::Disabled);
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
        let view = read_installed_view(&game).expect("view");
        for name in ["Base", "Top"] {
            assert_eq!(
                view.plugin(name).expect(name).status,
                PluginStatus::Installed,
                "{name} must be disabled but kept"
            );
        }
    }

    // TC-DC-004 (CP-A-18): a second disable is a no-op even though the first
    // one disabled sub-plugins on its way.
    #[test]
    fn rext_core_disable_is_idempotent_after_plugin_cascade() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()])
            .expect("plugins.yaml");
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

        let first = disable_rext_core(&game).expect("first disable");
        assert!(first.changed);

        let second = disable_rext_core(&game).expect("second disable");
        assert!(!second.changed, "the core already is in the disabled state");
        assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty());
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("Alpha").expect("Alpha").status,
            PluginStatus::Installed
        );
        assert_eq!(
            view.core.map(|core| core.status),
            Some(CoreStatus::Disabled)
        );
    }

    // TC-EC-002: incomplete core files block enable/disable (spec §9.1).
    #[test]
    fn rext_core_lifecycle_rejects_incomplete_core() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        fs::remove_file(game.join(format!("{CORE_REL}/RExtCore.dll"))).expect("remove entry dll");

        for (label, attempt) in [
            ("enable", enable_rext_core(&game).map(|_| ())),
            ("disable", disable_rext_core(&game).map(|_| ())),
        ] {
            let error = attempt.expect_err(&format!("{label} must reject an incomplete core"));
            assert_eq!(error.code(), "installer.core_unavailable", "{label}");
        }

        // A core directory without any manifest is just as unusable.
        fs::remove_file(game.join(format!("{CORE_REL}/manifest.yaml"))).expect("remove manifest");
        let error = enable_rext_core(&game).expect_err("manifest missing");
        assert_eq!(error.code(), "installer.core_unavailable");
        let InstallerError::CoreUnavailable { reasons, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert!(reasons
            .iter()
            .any(|reason| matches!(reason, BrokenReason::ManifestMissing)));
    }

    // TC-IC-009: a game EXE whose SHA does not match the manifest value is
    // unknown and blocks the install (spec §8.5 step 2).
    #[test]
    fn rext_core_install_rejects_original_exe_sha_mismatch() {
        let (dir, game, _original, _original_sha) = game_with_original_exe();
        let claimed_sha = "1".repeat(63) + "0";

        let package = core_package(dir.path(), "a", &claimed_sha, &patch_writes_a());
        let error = install_rext_core(&game, &package).expect_err("original sha mismatch");
        assert_eq!(error.code(), "installer.exe_unknown");
        assert_eq!(error.spec_ref(), "§8.5");
        assert_absent(&game.join(CORE_REL));
    }

    // TC-IC-010: illegal patchInfo is rejected, not silently applied.
    #[test]
    fn rext_core_install_rejects_overlapping_patch_writes() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let overlapping = vec![
            (PATCH_FOA_FIRST, vec![0x01, 0x02, 0x03, 0x04]),
            (PATCH_FOA_FIRST + 2, vec![0x05, 0x06, 0x07, 0x08]),
        ];

        let package = core_package(dir.path(), "a", &original_sha, &overlapping);
        let error = install_rext_core(&game, &package).expect_err("overlapping writes");
        assert_eq!(error.code(), "patch.overlap");
        assert_eq!(error.spec_ref(), "§8.2");
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_absent(&game.join(MANAGER_REL));
    }

    // TC-GF-002 / TC-GF-003 / TC-GF-004: the three uninstall branches.
    #[test]
    fn rext_game_files_uninstall_restores_keeps_conflicts_and_records_missing() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let keep = "media/fonts/keep.ttf";
        let modified = "media/fonts/modified.ttf";
        let deleted = "media/fonts/deleted.ttf";
        let created = "media/fonts/created.ttf";
        write(&game.join(keep), USER_CONFIG);
        write(&game.join(modified), USER_CONFIG);

        let spec = PackageSpec::plugin("IMExt", "1.2.2")
            .game_file(keep, DLL)
            .game_file(modified, DLL)
            .game_file(deleted, DLL)
            .game_file(created, DLL);
        let report = install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install");
        assert_file(&game.join(keep), DLL);
        assert_file(&game.join(modified), DLL);
        // The pre-install originals are recorded (spec §9.8 step 8); targets
        // created by the install have no backup at all.
        let backup_root = game.join(MANAGER_REL).join("backups/game-files/IMExt");
        assert_file(&backup_root.join(keep), USER_CONFIG);
        assert_file(&backup_root.join(modified), USER_CONFIG);
        let backup_for = |target: &str| {
            report
                .game_files
                .iter()
                .find(|file| file.target == target)
                .unwrap_or_else(|| panic!("no install report for {target}"))
                .backup
                .clone()
        };
        assert_eq!(backup_for(keep), Some(backup_root.join(keep)));
        assert_eq!(backup_for(modified), Some(backup_root.join(modified)));
        assert_eq!(backup_for(created), None, "created targets have no backup");
        assert_eq!(backup_for(deleted), None, "created targets have no backup");

        // TC-GF-003 setup: modify one target after install.
        write(&game.join(modified), CONFIG);
        // TC-GF-004 setup: delete one target after install.
        fs::remove_file(game.join(deleted)).expect("delete game file");

        let report = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");

        // TC-GF-002: unchanged → original restored; install-created → removed.
        assert_file(&game.join(keep), USER_CONFIG);
        assert_absent(&game.join(created));
        // TC-GF-003: modified → kept in place.
        assert_file(&game.join(modified), CONFIG);
        // TC-GF-004: deleted → nothing resurrected.
        assert_absent(&game.join(deleted));

        let outcome_for = |target: &str| {
            report
                .game_files
                .iter()
                .find(|outcome| outcome.target() == target)
                .unwrap_or_else(|| panic!("no outcome for {target}"))
        };
        assert!(
            matches!(outcome_for(keep), GameFileOutcome::Restored { restored_sha256, .. }
                if restored_sha256.to_string() == sha_hex(USER_CONFIG)),
            "keep must be restored: {:?}",
            outcome_for(keep)
        );
        assert!(matches!(
            outcome_for(created),
            GameFileOutcome::Removed { .. }
        ));
        assert!(matches!(
            outcome_for(deleted),
            GameFileOutcome::Missing { .. }
        ));
        let GameFileOutcome::Conflict {
            expected_sha256,
            actual_sha256,
            ..
        } = outcome_for(modified)
        else {
            panic!("modified must conflict: {:?}", outcome_for(modified));
        };
        assert_eq!(expected_sha256.to_string(), sha_hex(DLL));
        assert_eq!(actual_sha256.to_string(), sha_hex(CONFIG));
        // Conflicts keep the recorded originals for manual recovery.
        assert!(report.game_files_backup_retained.is_some());
    }

    // Fix 7: a missing target (the file was deleted after install) keeps the
    // recorded original too — the deleted payload can no longer be recovered
    // from anywhere else.
    #[test]
    fn rext_game_files_missing_target_keeps_original_backup() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let deleted = "media/fonts/deleted.ttf";
        write(&game.join(deleted), USER_CONFIG);

        let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file(deleted, DLL);
        install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install");
        fs::remove_file(game.join(deleted)).expect("delete game file");

        let report = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");
        assert!(matches!(
            report.game_files.first(),
            Some(GameFileOutcome::Missing { .. })
        ));
        assert!(
            report.game_files_backup_retained.is_some(),
            "missing keeps backup"
        );
    }

    // TC-TX-001: a mid-commit failure rolls everything back (spec §9.3 step 8).
    #[test]
    fn rext_core_install_rolls_back_on_injected_failure() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        // Fault injection in the core install's configuration write stage: the
        // native template is always replaced (spec §9.13), and the target is
        // made unwritable so the commit fails after the EXE was written.
        let defaults_target = game
            .join(MANAGER_REL)
            .join("defaults/RExtCore/1.2.2/rextcore_config.yaml");
        write(&defaults_target, b"old native template\n");
        write(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
        let plugins_before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml");
        make_unwritable(&defaults_target);
        let before = snapshot_payload_tree(&game);

        let package = core_package(dir.path(), "a", &original_sha, &patch_writes_a());
        let error = install_rext_core(&game, &package).expect_err("injected failure");
        restore_writable(&defaults_target);
        assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

        // No half commit: EXE, tree and plugins.yaml are exactly as before.
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "failed install must not change the payload tree"
        );
        assert_eq!(
            fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            plugins_before
        );
        assert_absent(&game.join(CORE_REL));
        assert_absent(&game.join(OGRE_INIT_CFG_REL));
        // Fix 1: the pristine EXE backup is written outside the transaction,
        // so a rollback must never delete it (spec §8.5 step 3).
        assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
        assert_eq!(
            sha_hex(&fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("original backup")),
            original_sha
        );
        assert_absent(&game.join("RExtPlugins/Logs/RExtCore"));
        assert_eq!(staging_entries(&game), 0);
        assert!(
            journal_entries(&game).is_empty(),
            "successfully rolled back journal must be removed"
        );

        // TC-TX-001 mid-evidence: the journal's EXE replacement record — the
        // pre-transaction `rwr_game.exe` kept under `backups/<txid>/` — proves
        // the failing commit rolled back an already queued EXE replacement
        // (spec §9.3 step 5).
        let exe_backup = fs::read_dir(game.join(MANAGER_REL).join("backups"))
            .expect("backups dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path().join(GAME_EXE_REL))
            .find(|path| path.is_file())
            .expect("EXE backup record of the rolled back transaction");
        assert_file(&exe_backup, &original);

        // The tree is usable afterwards: a retry succeeds.
        let report =
            install_core_package(&game, dir.path(), "retry", &original_sha, &patch_writes_a());
        assert_eq!(report.status, CoreStatus::Active);
        assert_file(&defaults_target, CORE_CONFIG);
    }

    // Edge 11a: a plugin package cannot be installed as RExtCore (spec §9.4.1).
    #[test]
    fn rext_core_install_rejects_plugin_package() {
        let (dir, game, _original, _original_sha) = game_with_original_exe();
        let spec = PackageSpec::plugin("IMExt", "1.2.2");
        let error =
            install_rext_core(&game, &package_path(dir.path(), &spec)).expect_err("plugin package");
        assert_eq!(error.code(), "installer.package_not_core");
        assert_eq!(error.spec_ref(), "§9.4.1");
    }

    // Edge 11b: a core package must identify as RExtCore (spec §9.4.1).
    #[test]
    fn rext_core_install_rejects_wrong_core_identity() {
        let (dir, game, _original, original_sha) = game_with_original_exe();

        let writes = replacement_yaml("rwr_game.exe", &patch_writes_a());
        let other_name = core_package_ex(
            dir.path(),
            "other-name",
            &CoreManifestSpec {
                name: "OtherCore".to_string(),
                ..CoreManifestSpec::core(&original_sha, writes.clone())
            },
        );
        let error = install_rext_core(&game, &other_name).expect_err("wrong core name");
        assert_eq!(error.code(), "installer.core_identity");
        assert_eq!(error.spec_ref(), "§9.4.1");

        let other_dll = core_package_ex(
            dir.path(),
            "other-dll",
            &CoreManifestSpec {
                entry_dll: "Other.dll".to_string(),
                ..CoreManifestSpec::core(&original_sha, writes)
            },
        );
        let error = install_rext_core(&game, &other_dll).expect_err("wrong entry dll");
        assert_eq!(error.code(), "installer.core_identity");
        assert_absent(&game.join(CORE_REL));
    }

    // Edge 11c: there is no game EXE to patch (spec §8.5).
    #[test]
    fn rext_core_install_rejects_missing_game_exe() {
        let (dir, game) = game_sandbox();
        let package = core_package(dir.path(), "a", &"0".repeat(64), &patch_writes_a());
        let error = install_rext_core(&game, &package).expect_err("missing exe");
        assert_eq!(error.code(), "installer.game_exe_missing");
        assert_eq!(error.spec_ref(), "§8.5");
    }

    // Edge 11d: the manifest must patch the game EXE itself (spec §9.4 step 5).
    #[test]
    fn rext_core_install_rejects_missing_exe_replacement() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        let package = core_package_ex(
            dir.path(),
            "no-patch",
            &CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("other.exe", &patch_writes_a()),
            ),
        );
        let error = install_rext_core(&game, &package).expect_err("no exe replacement");
        assert_eq!(error.code(), "installer.core_patch_missing");
        assert_eq!(error.spec_ref(), "§9.4");
    }

    // Edge 11e: a declared fingerprint that contradicts the patched EXE is
    // rejected before anything is written (spec §8.2 rule 6).
    #[test]
    fn rext_core_install_rejects_fingerprint_mismatch() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let package = core_package_ex(
            dir.path(),
            "wrong-fp",
            &CoreManifestSpec {
                prefill_fingerprint: "1".repeat(64),
                ..CoreManifestSpec::core(
                    &original_sha,
                    replacement_yaml("rwr_game.exe", &patch_writes_a()),
                )
            },
        );
        let error = install_rext_core(&game, &package).expect_err("wrong fingerprint");
        assert_eq!(error.code(), "installer.fingerprint_mismatch");
        assert_eq!(error.spec_ref(), "§8.3");
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_absent(&game.join(ORIGINAL_EXE_BACKUP_REL));
    }

    // Edge 11f: repeat enable / disable are zero-write no-ops.
    #[test]
    fn rext_core_enable_disable_are_idempotent() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let exe_active = fs::read(game.join(GAME_EXE_REL)).expect("patched exe");

        let before = snapshot_payload_tree(&game);
        let journals = journal_entries(&game).len();
        let report = enable_rext_core(&game).expect("enable on active core");
        assert_eq!(report.status, CoreStatus::Active);
        assert!(!report.changed);
        assert!(report.txid.is_none());
        assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe_active));
        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "repeat enable must not write"
        );
        assert_eq!(fs::read(game.join(GAME_EXE_REL)).expect("exe"), exe_active);
        assert_eq!(staging_entries(&game), 0);
        assert_eq!(journal_entries(&game).len(), journals);

        let disabled = disable_rext_core(&game).expect("disable");
        assert_eq!(disabled.status, CoreStatus::Disabled);
        assert!(disabled.changed);
        assert_file(&game.join(GAME_EXE_REL), &original);

        let before = snapshot_payload_tree(&game);
        let journals = journal_entries(&game).len();
        let report = disable_rext_core(&game).expect("disable on original exe");
        assert_eq!(report.status, CoreStatus::Disabled);
        assert!(!report.changed);
        assert!(report.txid.is_none());
        assert_eq!(
            snapshot_payload_tree(&game),
            before,
            "repeat disable must not write"
        );
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_eq!(staging_entries(&game), 0);
        assert_eq!(journal_entries(&game).len(), journals);
    }

    // Edge 11g: enabling the core must not touch the EXE while an enabled
    // sub-plugin requires a newer core (spec §9.5 step 4).
    #[test]
    fn rext_core_enable_blocks_incompatible_enabled_subplugin() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

        let manifest = installed_plugin_manifest("NeedsCore2", "1.0.0", &[])
            .replace(
                "rextcoreCompatVersion: 1.0.0",
                "rextcoreCompatVersion: 2.0.0",
            )
            .replace(SHA_EXE, &original_sha);
        let plugin_dir = game.join("RExtPlugins/SubPlugins/NeedsCore2");
        write(&plugin_dir.join("manifest.yaml"), manifest.as_bytes());
        write(&plugin_dir.join("NeedsCore2.dll"), b"MZ");
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["NeedsCore2".to_string()])
            .expect("plugins.yaml");

        let error = enable_rext_core(&game).expect_err("incompatible enabled sub-plugin");
        assert_eq!(error.code(), "compat.core_mismatch");
        assert_eq!(error.spec_ref(), "§7.3");
    }

    // Fix 3: uninstall with a pristine EXE needs no restore and therefore no
    // backup (spec §9.7 step 2).
    #[test]
    fn rext_core_uninstall_pristine_exe_needs_no_backup() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        disable_rext_core(&game).expect("disable");
        assert_file(&game.join(GAME_EXE_REL), &original);
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

        let report = uninstall_rext_core(&game, false).expect("uninstall without backup");
        assert!(!report.exe_restored);
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert_absent(&game.join(CORE_REL));
        assert_absent(&game.join(OGRE_INIT_CFG_REL));
    }

    // Fix 6: a different core version is an update (spec §9.6), deliberately
    // not implemented in this checkpoint.
    #[test]
    fn rext_core_install_rejects_version_update() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

        let update = core_package_ex(
            dir.path(),
            "update",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                ..CoreManifestSpec::core(
                    &original_sha,
                    replacement_yaml("rwr_game.exe", &patch_writes_b()),
                )
            },
        );
        let error = install_rext_core(&game, &update).expect_err("version update");
        assert_eq!(error.code(), "installer.unsupported_feature");
        assert_eq!(error.spec_ref(), "§9.8");
    }

    // -----------------------------------------------------------------
    // RExtCore update (spec §9.6)
    // -----------------------------------------------------------------

    /// Same-baseline core update package with a new version and patch table.
    fn core_update_package(
        sandbox: &Path,
        label: &str,
        version: &str,
        original_sha: &str,
        writes: &[(u64, Vec<u8>)],
    ) -> PathBuf {
        core_package_ex(
            sandbox,
            label,
            &CoreManifestSpec {
                version: version.to_string(),
                ..CoreManifestSpec::core(original_sha, replacement_yaml("rwr_game.exe", writes))
            },
        )
    }

    /// Assert an update is rejected with `code` before any managed write.
    fn assert_update_rejected_without_writes(
        game: &Path,
        package: &Path,
        code: &str,
        spec_ref: &str,
    ) -> InstallerError {
        let before = snapshot_payload_tree(game);
        let error = update_rext_core(game, package).expect_err("update must be rejected");
        assert_eq!(error.code(), code);
        assert_eq!(error.spec_ref(), spec_ref);
        assert_eq!(
            snapshot_payload_tree(game),
            before,
            "{code} changed the game tree"
        );
        error
    }

    // TC-CU-001 / TC-CU-012 / TC-CU-013 / TC-CU-014 / TC-CU-015
    #[test]
    fn rext_core_update_active_repatchs_exe_and_replaces_core() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let install =
            install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        for name in ["Alpha", "Beta"] {
            install_fixture_plugin(&game, name, "1.0.0", &[]);
            // Align the fixture plugin's declared baseline with the core's
            // dynamic original digest (real installs always share it).
            let manifest = installed_plugin_manifest(name, "1.0.0", &[]).replace(
                &format!("originalExeSha256: {SHA_EXE}"),
                &format!("originalExeSha256: {original_sha}"),
            );
            write(
                &game
                    .join(format!("RExtPlugins/SubPlugins/{name}"))
                    .join("manifest.yaml"),
                manifest.as_bytes(),
            );
        }
        let order = vec!["Beta".to_string(), "Alpha".to_string()];
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &order).expect("plugins.yaml");
        let order_yaml_bytes =
            fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml bytes before update");
        let user_config = b"# user config\nkey: user\n";
        write(
            &config_dir(&game, "RExtCore").join("rextcore_config.yaml"),
            user_config,
        );
        write(&game.join("RExtPlugins/Logs/RExtCore/old.log"), b"old log");
        write(
            &game.join(CORE_REL).join("user_note.txt"),
            b"keep me in backup",
        );
        // A stale loader file must be rewritten for the active state.
        write(&game.join(OGRE_INIT_CFG_REL), b"stale loader\n");

        let writes = patch_writes_b();
        let package = core_package_ex(
            dir.path(),
            "b",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                dll: CORE_DLL_V2.to_vec(),
                ..CoreManifestSpec::core(&original_sha, replacement_yaml("rwr_game.exe", &writes))
            },
        );
        let report = update_rext_core(&game, &package).expect("update core");

        assert_eq!(report.from_version, install.version);
        assert_eq!(report.to_version, StrictVersion::new(1, 2, 3));
        assert_eq!(report.status, CoreStatus::Active);
        assert!(report.exe_changed);

        // The new patch is applied to the pristine build and the new tags are
        // written; nothing of the old managed build survives.
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("updated exe");
        assert_patched_exe(&exe, &original, &writes);
        assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe));
        let tags = PeImage::parse(&exe)
            .expect("parse updated exe")
            .read_version_info()
            .expect("read tags");
        assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
        assert_eq!(
            tags.section_fingerprint,
            Some(report.section_fingerprint.to_string())
        );
        assert_eq!(tags.game_version.as_deref(), Some(GAME_VERSION_LABEL));
        assert_eq!(
            report.section_fingerprint.to_string(),
            reference_fingerprint(&patched_sections(&writes))
        );

        // New manifest version plus the backfilled patched fingerprint.
        let manifest = installed_core_manifest(&game);
        assert_eq!(manifest.version, StrictVersion::new(1, 2, 3));
        assert_eq!(
            backfilled_fingerprint(&manifest),
            Some(report.section_fingerprint.to_string())
        );
        assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL_V2);

        // §9.6 steps 10–12: canonical loader, user files and plugins.yaml.
        assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);
        assert_file(
            &config_dir(&game, "RExtCore").join("rextcore_config.yaml"),
            user_config,
        );
        assert_file(&game.join("RExtPlugins/Logs/RExtCore/old.log"), b"old log");
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            order
        );
        // The order preservation holds at the byte level, not just after
        // parsing (TASK acceptance: no normalization drift).
        assert_eq!(
            fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml bytes"),
            order_yaml_bytes.clone()
        );
        assert_eq!(staging_entries(&game), 0);
        assert!(journal_entries(&game)
            .iter()
            .all(|journal| journal.status == JournalStatus::Committed));

        // §9.6 step 7: the whole old core directory — extra user files
        // included — is backed up below the transaction id.
        let backup_dir = report.backup_dir.clone().expect("backup dir");
        let old_manifest = parse_manifest_bytes(
            &fs::read(backup_dir.join(CORE_REL).join("manifest.yaml")).expect("backup manifest"),
        )
        .expect("parse backup manifest");
        assert_eq!(old_manifest.version, install.version);
        assert_file(&backup_dir.join(CORE_REL).join("RExtCore.dll"), CORE_DLL);
        assert_file(
            &backup_dir.join(CORE_REL).join("user_note.txt"),
            b"keep me in backup",
        );
        // The backup carries the OLD loader content, not the canonical one.
        assert_file(&backup_dir.join(OGRE_INIT_CFG_REL), b"stale loader\n");
    }

    // TC-CU-002: the live EXE is only classified, never used as the baseline.
    #[test]
    fn rext_core_update_active_ignores_corrupted_live_exe() {
        // TC-CU-002 / TC-CU-011 (no enabled plugins beyond the fixture one)
        let (dir, game, original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let mut corrupted = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");
        corrupted[0x2C0] = 0x77;
        write(&game.join(GAME_EXE_REL), &corrupted);

        let writes = patch_writes_b();
        let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &writes);
        let report = update_rext_core(&game, &package).expect("update core");

        assert!(report.exe_changed);
        assert_patched_exe(
            &fs::read(game.join(GAME_EXE_REL)).expect("updated exe"),
            &original,
            &writes,
        );
    }

    // TC-CU-003 / TC-CU-015: a disabled core stays disabled and keeps its
    // loader configuration byte for byte.
    #[test]
    fn rext_core_update_disabled_keeps_exe_and_loader_config() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        disable_rext_core(&game).expect("disable");
        let exe_before = fs::read(game.join(GAME_EXE_REL)).expect("pristine exe");
        let ogre_before = fs::read(game.join(OGRE_INIT_CFG_REL)).expect("loader config");

        let writes = patch_writes_b();
        let package = core_package_ex(
            dir.path(),
            "b",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                dll: CORE_DLL_V2.to_vec(),
                ..CoreManifestSpec::core(&original_sha, replacement_yaml("rwr_game.exe", &writes))
            },
        );
        let report = update_rext_core(&game, &package).expect("update core");

        assert_eq!(report.status, CoreStatus::Disabled);
        assert!(!report.exe_changed);
        assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe_before));
        assert_file(&game.join(GAME_EXE_REL), &exe_before);
        assert_file(&game.join(OGRE_INIT_CFG_REL), &ogre_before);
        assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL_V2);

        // The manifest still carries the patched-build fingerprint, computed
        // in memory without writing the EXE.
        let manifest = installed_core_manifest(&game);
        assert_eq!(manifest.version, StrictVersion::new(1, 2, 3));
        assert_eq!(
            backfilled_fingerprint(&manifest),
            Some(report.section_fingerprint.to_string())
        );
        assert_eq!(
            report.section_fingerprint.to_string(),
            reference_fingerprint(&patched_sections(&writes))
        );
        assert!(game.join(PLUGINS_YAML_REL).is_file());
    }

    // TC-CU-004: the shipped-tree shape (foreign EXE digest, matching §8.3
    // fingerprint) is the disabled state; the update does not write the EXE.
    #[test]
    fn rext_core_update_fingerprint_basis_pristine_exe_stays_disabled() {
        let (dir, game, original, original_sha) = game_with_original_exe();
        let fixture = PeImage::parse(&original).expect("parse fixture exe");
        let rsrc = fixture
            .sections()
            .iter()
            .find(|section| section.name == EXCLUDED_SECTION)
            .expect("fixture .rsrc");
        let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
        let writes = vec![(mid as u64, b"RE".to_vec())];
        let declared = section_fingerprint(&original).expect("fixture fingerprint");
        let install_spec = CoreManifestSpec {
            prefill_fingerprint: declared.to_string(),
            ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
        };
        let package = core_package_ex(dir.path(), "fp1", &install_spec);
        install_rext_core(&game, &package).expect("fingerprint-basis install");
        disable_rext_core(&game).expect("disable");
        let exe_before = fs::read(game.join(GAME_EXE_REL)).expect("shipped exe");
        assert_eq!(sha_hex(&exe_before), original_sha);

        // The update package declares no fingerprint: the installed backfilled
        // value is the fallback identity basis.
        let update = core_package_ex(
            dir.path(),
            "fp2",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
            },
        );
        let report = update_rext_core(&game, &update).expect("update core");
        assert_eq!(report.status, CoreStatus::Disabled);
        assert!(!report.exe_changed);
        assert_file(&game.join(GAME_EXE_REL), &exe_before);
        assert_eq!(
            backfilled_fingerprint(&installed_core_manifest(&game)).as_deref(),
            Some(report.section_fingerprint.to_string()).as_deref()
        );
    }

    // TC-CU-005
    #[test]
    fn rext_core_update_rejects_cross_baseline_package() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let package = core_package_ex(
            dir.path(),
            "cross",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                ..CoreManifestSpec::core(
                    SHA_EXE_OTHER,
                    replacement_yaml("rwr_game.exe", &patch_writes_b()),
                )
            },
        );
        assert_update_rejected_without_writes(
            &game,
            &package,
            "installer.exe_baseline_changed",
            "§9.6",
        );
        assert_eq!(
            installed_core_manifest(&game).version,
            StrictVersion::new(1, 2, 2)
        );
    }

    // TC-CU-006
    /// A same-version package is a repair reinstall (user feedback: the
    /// install path already accepted it): the full update flow reruns and
    /// stays idempotent for user data.
    #[test]
    fn rext_core_update_same_version_is_repair_reinstall() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let package = core_update_package(
            dir.path(),
            "same",
            "1.2.2",
            &original_sha,
            &patch_writes_a(),
        );
        write(&game.join(format!("{CORE_REL}/user_note.txt")), b"keep me");
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()])
            .expect("plugins.yaml");
        // §9.6 step 11: user data outside the core directory.
        write(
            &game.join("Configs/RExtCore/ogre_init.cfg"),
            b"user config\n",
        );

        let report = update_rext_core(&game, &package).expect("repair update");

        assert_eq!(report.status, CoreStatus::Active);
        assert!(report.exe_changed);
        // §9.6 step 11: user data lives OUTSIDE the core directory and
        // survives the replacement untouched.
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["Alpha".to_string()]
        );
        assert_eq!(
            fs::read(game.join("Configs/RExtCore/ogre_init.cfg")).expect("user config"),
            b"user config\n"
        );
        assert_eq!(staging_entries(&game), 0);
    }

    // TC-CU-007: a lower package version is an explicit downgrade.
    #[test]
    fn rext_core_update_allows_downgrade_with_new_game_label() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        let install = core_package_ex(
            dir.path(),
            "v2",
            &CoreManifestSpec {
                version: "2.0.0".to_string(),
                ..CoreManifestSpec::core(
                    &original_sha,
                    replacement_yaml("rwr_game.exe", &patch_writes_a()),
                )
            },
        );
        install_rext_core(&game, &install).expect("install 2.0.0");
        let package = core_package_ex(
            dir.path(),
            "v1",
            &CoreManifestSpec {
                version: "1.2.2".to_string(),
                game_version_label: "1.98.0".to_string(),
                ..CoreManifestSpec::core(
                    &original_sha,
                    replacement_yaml("rwr_game.exe", &patch_writes_b()),
                )
            },
        );
        let report = update_rext_core(&game, &package).expect("downgrade");

        assert_eq!(report.from_version, StrictVersion::new(2, 0, 0));
        assert_eq!(report.to_version, StrictVersion::new(1, 2, 2));
        let exe = fs::read(game.join(GAME_EXE_REL)).expect("updated exe");
        let tags = PeImage::parse(&exe)
            .expect("parse updated exe")
            .read_version_info()
            .expect("read tags");
        assert_eq!(tags.game_version.as_deref(), Some("1.98.0"));
    }

    // TC-CU-008 / TC-CU-009: every incompatible enabled sub-plugin is named, and nothing
    // is written.
    #[test]
    fn rext_core_update_blocks_incompatible_enabled_plugins() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        // Alpha must stay compatible with the new core: align its declared
        // baseline with the core's dynamic original digest.
        let alpha_manifest = installed_plugin_manifest("Alpha", "1.0.0", &[]).replace(
            &format!("originalExeSha256: {SHA_EXE}"),
            &format!("originalExeSha256: {original_sha}"),
        );
        write(
            &plugin_dir(&game, "Alpha").join("manifest.yaml"),
            alpha_manifest.as_bytes(),
        );
        for (name, compat) in [("Needs2", "2.0.0"), ("Needs3", "3.0.0")] {
            let manifest = installed_plugin_manifest(name, "1.0.0", &[]).replace(
                "rextcoreCompatVersion: 1.0.0",
                &format!("rextcoreCompatVersion: {compat}"),
            );
            write(
                &plugin_dir(&game, name).join("manifest.yaml"),
                manifest.as_bytes(),
            );
            write(&plugin_dir(&game, name).join(format!("{name}.dll")), b"MZ");
        }
        let order = vec![
            "Alpha".to_string(),
            "Needs2".to_string(),
            "Needs3".to_string(),
        ];
        write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &order).expect("plugins.yaml");

        let package =
            core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
        let error = assert_update_rejected_without_writes(
            &game,
            &package,
            "installer.core_update_incompatible_plugins",
            "§9.6",
        );
        let InstallerError::CoreUpdateIncompatiblePlugins { plugins } = error else {
            panic!("unexpected error: {error:?}");
        };
        assert_eq!(plugins, vec!["Needs2".to_string(), "Needs3".to_string()]);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            order
        );
    }

    // TC-CU-010: an incompatible plugin that is not enabled does not block.
    #[test]
    fn rext_core_update_ignores_disabled_incompatible_plugin() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let manifest = installed_plugin_manifest("Needs2", "1.0.0", &[]).replace(
            "rextcoreCompatVersion: 1.0.0",
            "rextcoreCompatVersion: 2.0.0",
        );
        write(
            &plugin_dir(&game, "Needs2").join("manifest.yaml"),
            manifest.as_bytes(),
        );
        write(&plugin_dir(&game, "Needs2").join("Needs2.dll"), b"MZ");

        let package =
            core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
        let report = update_rext_core(&game, &package).expect("update core");
        assert_eq!(report.to_version, StrictVersion::new(1, 2, 3));
    }

    // TC-CU-016
    #[test]
    fn rext_core_update_rejects_unknown_exe() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let mut foreign = original_exe();
        foreign[0x280] ^= 0xFF;
        write(&game.join(GAME_EXE_REL), &foreign);

        let package =
            core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
        assert_update_rejected_without_writes(&game, &package, "installer.exe_unknown", "§8.5");
    }

    // TC-CU-017
    #[test]
    fn rext_core_update_rejects_missing_pristine_backup() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

        let package =
            core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
        assert_update_rejected_without_writes(
            &game,
            &package,
            "installer.original_backup_missing",
            "§8.5",
        );
    }

    // TC-CU-018
    #[test]
    fn rext_core_update_requires_installed_core() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        let package =
            core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
        assert_update_rejected_without_writes(
            &game,
            &package,
            "installer.core_not_installed",
            "§9.8",
        );
    }

    // TC-CU-019
    #[test]
    fn rext_core_update_rejects_plugin_package() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));
        assert_update_rejected_without_writes(
            &game,
            &package,
            "installer.package_not_core",
            "§9.4.1",
        );
    }

    // TC-CU-S02: the core's own configuration is backfilled from the new
    // package defaults while every user value wins (§9.13).
    #[test]
    fn rext_core_update_backfills_core_config_keys() {
        let (dir, game, _original, original_sha) = game_with_original_exe();
        install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
        let target = config_dir(&game, "RExtCore").join("rextcore_config.yaml");
        write(&target, b"# user config\nkey: user\n");

        let package = core_package_ex(
            dir.path(),
            "b",
            &CoreManifestSpec {
                version: "1.2.3".to_string(),
                config: b"# v2 defaults\nkey: default\nkey2: new\n".to_vec(),
                ..CoreManifestSpec::core(
                    &original_sha,
                    replacement_yaml("rwr_game.exe", &patch_writes_b()),
                )
            },
        );
        update_rext_core(&game, &package).expect("update core");

        let text = fs::read_to_string(&target).expect("read merged config");
        let document = parse_single_yaml_document(&text);
        assert_eq!(document["key"], Yaml::String("user".to_string()));
        assert_eq!(document["key2"], Yaml::String("new".to_string()));
    }

    // TC-TX-001 mid-evidence at the transaction level: the in-flight journal
    // and staging record the EXE replacement, and the failure hits after the
    // executable is already replaced. `install_rext_core` erases both records
    // on a successful rollback, so the phases are driven directly here.
    #[test]
    fn rext_core_transaction_records_exe_replace_before_late_failure() {
        let (_dir, game, original, _original_sha) = game_with_original_exe();
        let exe_out = b"managed replacement".to_vec();
        let defaults_rel = "RExtPlugins/.rext-manager/defaults/RExtCore/1.2.2/rextcore_config.yaml";
        let defaults_target = game.join(defaults_rel);
        write(&defaults_target, b"old native template\n");
        make_unwritable(&defaults_target);

        let mut transaction = Transaction::begin(&game).expect("begin");
        let exe_staged = transaction
            .stage_bytes("installed/rwr_game.exe", &exe_out)
            .expect("stage exe");
        transaction
            .replace_file(
                GAME_EXE_REL,
                &exe_staged,
                Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
            )
            .expect("queue exe replace");
        let config_staged = transaction
            .stage_bytes("installed/rextcore_config.yaml", CORE_CONFIG)
            .expect("stage config");
        transaction
            .replace_file(
                defaults_rel,
                &config_staged,
                Sha256Hex::from_bytes(sha256_bytes(CORE_CONFIG)),
            )
            .expect("queue config replace");
        transaction.prepare_backups().expect("backups");
        transaction
            .write_journal(JournalStatus::Prepared)
            .expect("journal");
        let error = transaction.apply_operations().expect_err("late failure");
        restore_writable(&defaults_target);

        // The journal records the EXE replacement with its backup reference...
        let journals = journal_entries(&game);
        assert_eq!(journals.len(), 1);
        assert!(
            journals[0].operations.iter().any(|operation| {
                operation.target == GAME_EXE_REL
                    && operation.kind == JournalKind::Replace
                    && operation.backup.as_deref() == Some(GAME_EXE_REL)
            }),
            "journal must record the EXE replacement: {:?}",
            journals[0].operations
        );
        // ...staging still holds the replacement payload...
        assert!(transaction
            .staging_dir()
            .join("installed/rwr_game.exe")
            .is_file());
        // ...and the failure hit after the EXE was already replaced.
        assert_file(&game.join(GAME_EXE_REL), &exe_out);

        // The standard rollback path restores the original executable.
        let cause = transaction.rollback_after_commit(error);
        assert_eq!(cause.code(), "installer.io");
        assert_file(&game.join(GAME_EXE_REL), &original);
        assert!(journal_entries(&game).is_empty());
    }
}
