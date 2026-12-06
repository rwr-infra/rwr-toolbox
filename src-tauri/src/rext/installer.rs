//! Sub-plugin install / enable / disable / uninstall transactions
//! (spec §9.3, §9.8–§9.13).
//!
//! ## CP3 boundary
//!
//! Only sub-plugin lifecycle actions are implemented here. RExtCore
//! install/update/disable/uninstall (EXE patch flows, §9.4–§9.7), `gameFiles`
//! installation, Workshop download, `.rextpkg` packing and Tauri command
//! wiring are later checkpoints (CP4+). A package that declares `gameFiles`
//! entries is rejected with [`InstallerError::UnsupportedFeature`] instead of
//! silently skipping declared payload, so an install can never leave a
//! half-applied package.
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
use zip::ZipArchive;

use super::compat::{ensure_core_compatible, CoreCompatError, StrictVersion};
use super::manifest::{
    names_conflict, parse_manifest_bytes, validate_name, validate_relative_path, FileSection,
    Manifest, ManifestKind, NameErrorReason, PathErrorReason, Sha256Hex,
};
use super::package::{validate_package, PackageError};
use super::state::{
    read_installed_view, write_plugins_yaml, BrokenReason, CoreStatus, InstalledPlugin,
    InstalledView, PluginStatus, PluginsConfigError, StateError,
};

/// Game relative directory holding all RExt runtime files (spec §4).
pub const REXT_ROOT_REL: &str = "RExtPlugins";
/// Game relative manager directory (spec §4).
pub const MANAGER_REL: &str = "RExtPlugins/.rext-manager";
/// Sub-plugin code root (spec §4).
pub const SUBPLUGINS_REL: &str = "RExtPlugins/SubPlugins";
/// Plugin configuration root (spec §4).
pub const CONFIGS_REL: &str = "RExtPlugins/Configs";
/// Plugin log root (spec §4).
pub const LOGS_REL: &str = "RExtPlugins/Logs";
/// Native configuration templates (spec §9.13).
pub const DEFAULTS_REL: &str = "RExtPlugins/.rext-manager/defaults";
/// Loader configuration (spec §5.2).
pub const PLUGINS_YAML_REL: &str = "RExtPlugins/plugins.yaml";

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
    /// Other installed plugins depend on the plugin (spec §9.12).
    RequiredByInstalled {
        /// Plugin that cannot be uninstalled.
        name: String,
        /// Installed dependents.
        dependents: Vec<String>,
    },
    /// The plugin is still listed in `plugins.yaml` (spec §9.12).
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
            Self::RequiredByInstalled { .. } => "installer.required_by_installed",
            Self::StillEnabled { .. } => "installer.still_enabled",
            Self::UnsupportedFeature { .. } => "installer.unsupported_feature",
            Self::SymlinkTarget { .. } => "installer.symlink_target",
            Self::TargetConflict { .. } => "installer.target_conflict",
            Self::InvalidTargetPath { .. } => "installer.invalid_target_path",
            Self::VerificationFailed { .. } => "installer.verification",
            Self::PackageChanged => "installer.package_changed",
            Self::TransactionRollback { .. } => "installer.rollback",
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
            Self::OriginalExeMismatch { .. } => "§7.5",
            Self::NameConflict { .. } | Self::InvalidName { .. } => "§6.6",
            Self::DependencyVersionUnsatisfied { .. } | Self::Conflict { .. } => "§7.4",
            Self::DependentVersionUnsatisfied { .. } => "§9.8",
            Self::DependencyNotEnabled { .. }
            | Self::DependencyCycle { .. }
            | Self::PluginNotInstalled { .. } => "§9.9",
            Self::PluginBroken { .. } => "§9.1",
            Self::RequiredByEnabled { .. } => "§9.10",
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
    /// Game relative configuration targets preserved because they existed.
    pub config_preserved: Vec<String>,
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
    /// Transaction id.
    pub txid: String,
    /// Backup directory when anything was backed up.
    pub backup_dir: Option<PathBuf>,
}

/// Combined install + enable result (spec §9.8 last paragraph).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallAndEnableReport {
    /// Completed install transaction.
    pub install: InstallReport,
    /// Completed enable step.
    pub enable: EnableReport,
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
    if !manifest.files.game_files.is_empty() {
        // CP4+: gameFiles ownership and uninstall hash restoration are not part
        // of this checkpoint. Reject instead of silently skipping declarations.
        return Err(InstallerError::UnsupportedFeature {
            feature: "gameFiles",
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

    let mut config_installed = Vec::new();
    let mut config_preserved = Vec::new();
    for file in &staged.files {
        if file.section != FileSection::Config {
            continue;
        }
        let config_root = format!("{CONFIGS_REL}/{}", manifest.name);
        let rest = file
            .target
            .strip_prefix(&format!("{config_root}/"))
            .ok_or_else(|| InstallerError::TargetConflict {
                path: file.target.clone(),
                detail: format!("configuration target is outside {config_root}"),
            })?;
        let defaults_target = format!("{defaults_dir_rel}/{rest}");
        ensure_ancestors_are_directories(game_dir, &defaults_target, true)?;
        // §9.13: the native template is always recorded for this version.
        transaction.replace_file(&defaults_target, &file.staged, file.sha256)?;

        let config_target = game_dir.join(&file.target);
        ensure_ancestors_are_directories(game_dir, &file.target, true)?;
        if path_exists(&config_target)? {
            // §9.13: first install only copies when the target does not exist.
            config_preserved.push(file.target.clone());
        } else {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
            config_installed.push(file.target.clone());
        }
    }

    // §9.8 step 7: create Logs/<name>/, keeping an existing directory as-is.
    transaction.create_dir(&logs_dir_rel)?;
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
        config_preserved,
        backup_dir: transaction.backup_dir(),
    })
}

/// Install then enable as two sequential transactions (spec §9.8 last
/// paragraph).
///
/// The enable step only starts after the install transaction committed. If the
/// enable step fails, the installed files are kept (state `installed`) and only
/// `plugins.yaml` is left unchanged; the enable error is returned as-is.
pub fn install_and_enable_subplugin(
    game_dir: &Path,
    package_path: &Path,
) -> Result<InstallAndEnableReport, InstallerError> {
    let install = install_subplugin(game_dir, package_path)?;
    let enable = enable_subplugin(game_dir, &install.name)?;
    Ok(InstallAndEnableReport { install, enable })
}

/// Enable one installed sub-plugin (spec §9.9).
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

/// Uninstall one disabled sub-plugin (spec §9.12 subset).
///
/// `plugins.yaml` must not list the plugin and no other installed plugin may
/// declare a dependency on it. `Configs/<name>/` is kept unless
/// `remove_config` is `true`; `Logs/<name>/` and
/// `.rext-manager/defaults/<name>/` are always kept.
pub fn uninstall_subplugin(
    game_dir: &Path,
    name: &str,
    remove_config: bool,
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
    if view
        .enabled
        .iter()
        .any(|entry| names_conflict(entry, &canonical))
    {
        return Err(InstallerError::StillEnabled { name: canonical });
    }
    let dependents = installed_dependents(&view, &canonical);
    if !dependents.is_empty() {
        return Err(InstallerError::RequiredByInstalled {
            name: canonical,
            dependents,
        });
    }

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
        name: canonical,
        removed_plugin_dir: plugin_dir,
        removed_config_dir: config_removed.then_some(config_dir),
        retained_config_dir: (!config_removed && config_exists)
            .then_some(game_dir.join(config_dir_rel)),
        removed_defaults_dir: defaults_exists.then_some(defaults_dir),
        txid: transaction.txid().to_string(),
        backup_dir: transaction.backup_dir(),
    })
}

// ---------------------------------------------------------------------------
// Precondition helpers
// ---------------------------------------------------------------------------

fn require_installed_core(view: &InstalledView) -> Result<&Manifest, InstallerError> {
    let Some(core) = view.core.as_ref() else {
        return Err(InstallerError::CoreNotInstalled);
    };
    if core.status != CoreStatus::Installed {
        return Err(InstallerError::CoreUnavailable {
            status: core.status,
            reasons: core.broken_reasons.clone(),
        });
    }
    core.manifest
        .as_ref()
        .ok_or(InstallerError::CoreManifestMissing)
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

fn direct_enabled_dependents(view: &InstalledView, name: &str) -> Vec<String> {
    view.enabled
        .iter()
        .filter(|enabled| !names_conflict(enabled, name))
        .filter(|enabled| {
            view.plugin(enabled)
                .and_then(|plugin| plugin.manifest.as_ref())
                .is_some_and(|manifest| {
                    manifest
                        .dependencies
                        .iter()
                        .any(|(dependency, _)| names_conflict(dependency, name))
                })
        })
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
            let Some(manifest) = view
                .plugin(enabled)
                .and_then(|plugin| plugin.manifest.as_ref())
            else {
                continue;
            };
            if manifest.dependencies.iter().any(|(dependency, _)| {
                removed
                    .iter()
                    .any(|removed_name| names_conflict(dependency, removed_name))
            }) {
                added.push(enabled.clone());
            }
        }
        if added.is_empty() {
            return removed;
        }
        removed.extend(added);
    }
}

fn installed_dependents(view: &InstalledView, name: &str) -> Vec<String> {
    view.plugins
        .iter()
        .filter(|plugin| !names_conflict(&plugin.name, name))
        .filter(|plugin| {
            plugin.manifest.as_ref().is_some_and(|manifest| {
                manifest
                    .dependencies
                    .iter()
                    .any(|(dependency, _)| names_conflict(dependency, name))
            })
        })
        .map(|plugin| plugin.name.clone())
        .collect()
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
        if section == FileSection::GameFiles {
            // Rejected before the transaction starts; kept as a guard.
            continue;
        }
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
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::copy(source, destination)?;
        Ok(())
    }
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
    use crate::rext::state::read_plugins_yaml;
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
    fn rext_installer_enable_blocks_unenabled_dependency() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
        install_fixture_plugin(
            &game,
            "IMExt",
            "1.2.2",
            &[("UTF8Ext".to_string(), ">=1.2.2".to_string())],
        );

        let error = enable_subplugin(&game, "IMExt").expect_err("dependency not enabled");
        assert_eq!(error.code(), "installer.dependency_not_enabled");
        assert_eq!(error.spec_ref(), "§9.9");
        assert_absent(&game.join(PLUGINS_YAML_REL));

        enable_subplugin(&game, "UTF8Ext").expect("enable UTF8Ext");
        let report = enable_subplugin(&game, "IMExt").expect("enable IMExt");
        assert_eq!(
            report.enabled,
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );
    }

    #[test]
    fn rext_installer_uninstall_requires_disabled_and_keeps_config() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "B", "1.0.0", &[]);
        write(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
        write(
            &defaults_dir(&game, "B", "1.0.0").join("default.yaml"),
            CONFIG,
        );
        enable_subplugin(&game, "B").expect("enable B");

        let error = uninstall_subplugin(&game, "B", false).expect_err("enabled blocks");
        assert_eq!(error.code(), "installer.still_enabled");
        assert_eq!(error.spec_ref(), "§9.12");
        assert!(plugin_dir(&game, "B").is_dir());
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["B".to_string()]
        );

        disable_subplugin(&game, "B", false).expect("disable B");
        let report = uninstall_subplugin(&game, "B", false).expect("uninstall B");
        assert_eq!(report.name, "B");
        assert_absent(&plugin_dir(&game, "B"));
        assert_file(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
        let defaults_root = game.join(DEFAULTS_REL).join("B");
        assert_absent(&defaults_root);
        assert_eq!(report.removed_defaults_dir, Some(defaults_root));
        assert_eq!(report.removed_config_dir, None);
        assert_eq!(report.retained_config_dir, Some(config_dir(&game, "B")));
        assert_eq!(staging_entries(&game), 0);

        let error = uninstall_subplugin(&game, "B", false).expect_err("already removed");
        assert_eq!(error.code(), "installer.plugin_not_installed");
    }

    #[test]
    fn rext_installer_uninstall_dependents_block_and_remove_config_option() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "B", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "A",
            "1.0.0",
            &[("B".to_string(), ">=1.0.0".to_string())],
        );
        let error = uninstall_subplugin(&game, "B", false).expect_err("dependent blocks");
        assert_eq!(error.code(), "installer.required_by_installed");
        assert_eq!(error.spec_ref(), "§9.12");
        let InstallerError::RequiredByInstalled { dependents, .. } = &error else {
            panic!("unexpected error {error:?}");
        };
        assert_eq!(dependents, &vec!["A".to_string()]);
        assert!(plugin_dir(&game, "B").is_dir());

        // A depends on B, so remove A first; no plugin depends on A.
        uninstall_subplugin(&game, "A", false).expect("uninstall dependent A");

        write(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
        let report = uninstall_subplugin(&game, "B", true).expect("uninstall B with config");
        assert_absent(&plugin_dir(&game, "B"));
        assert_absent(&config_dir(&game, "B"));
        assert_eq!(report.removed_config_dir, Some(config_dir(&game, "B")));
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
    fn rext_installer_rejects_game_files_until_cp4() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        let spec = PackageSpec::plugin("IMExt", "1.2.2")
            .game_file("media/packages/vanilla/fonts/test.ttf", DLL_OTHER);
        let path = package_path(dir.path(), &spec);

        let error = install_subplugin(&game, &path).expect_err("gameFiles unsupported");
        assert_eq!(error.code(), "installer.unsupported_feature");
        assert_absent(&game.join(MANAGER_REL));
        assert_absent(&plugin_dir(&game, "IMExt"));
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
        assert_eq!(report.enable.status, PluginStatus::Enabled);
        assert_eq!(report.enable.enabled, vec!["UTF8Ext".to_string()]);
        assert_eq!(
            read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
            vec!["UTF8Ext".to_string()]
        );
        assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
    }

    #[test]
    fn rext_installer_enable_failure_keeps_installed_files() {
        let (dir, game) = game_sandbox();
        install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
        install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
        let spec = PackageSpec::plugin("IMExt", "1.2.2")
            .dependency("UTF8Ext", ">=1.2.2")
            .config("imext_config.yaml", CONFIG);
        let path = package_path(dir.path(), &spec);

        let error = install_and_enable_subplugin(&game, &path).expect_err("enable blocked");
        assert_eq!(error.code(), "installer.dependency_not_enabled");
        assert_eq!(error.spec_ref(), "§9.9");

        // The install transaction committed before the enable step; only the
        // enable step failed, so the files stay installed.
        assert_file(&plugin_dir(&game, "IMExt").join("IMExt.dll"), DLL);
        assert_file(
            &config_dir(&game, "IMExt").join("imext_config.yaml"),
            CONFIG,
        );
        assert_absent(&game.join(PLUGINS_YAML_REL));
        let view = read_installed_view(&game).expect("view");
        assert_eq!(
            view.plugin("IMExt").expect("IMExt").status,
            PluginStatus::Installed
        );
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
}
