use crate::rext::compat::{CoreCompatError, StrictVersion};
use crate::rext::manifest::{
    BackfillError, ManifestKind, NameErrorReason, PathErrorReason, Sha256Hex,
};
use crate::rext::package::PackageError;
use crate::rext::patch::PatchError;
use crate::rext::pe::PeError;
use crate::rext::state::{BrokenReason, CoreStatus, PluginsConfigError, StateError};
use crate::rext::versioninfo::VersionInfoError;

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
