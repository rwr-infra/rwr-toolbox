//! Tauri command layer for RExt sub-plugin management (spec §5.2 / §9.1 /
//! §9.2 step 7 / §9.8–§9.12).
//!
//! This module is intentionally thin: it validates no protocol rules and
//! mutates no files on its own. The read-only scan delegates to
//! [`super::scanner::scan`], which derives installed state through
//! [`super::state::read_installed_view`]. Every mutating command first checks
//! that `rwr_game.exe` is not running (spec §9.2 step 7) and then delegates to
//! [`super::installer`], whose transactions use
//! `<game>/RExtPlugins/.rext-manager` as the management root.
//!
//! Errors cross the Tauri boundary as [`SerializedError`]: every backend error
//! keeps its `code`, `specRef` and a human readable `message` instead of being
//! flattened into a string.

use std::fs::{self, File};
use std::io::Read;
#[cfg(all(windows, not(test)))]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

#[cfg(test)]
use std::sync::atomic::{AtomicBool, Ordering};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use tauri::{AppHandle, Emitter};
use tauri_plugin_opener::OpenerExt;
use zip::ZipArchive;

use super::compat::{is_core_compatible, CoreCompatError, StrictVersion};
use super::installer::{
    disable_rext_core, disable_subplugin, enable_rext_core, enable_subplugin,
    install_and_enable_subplugin, install_rext_core, install_subplugin, uninstall_rext_core,
    uninstall_subplugin, update_rext_core, ConflictSource, CoreInstallReport, CoreToggleReport,
    CoreUninstallReport, CoreUpdateReport, DisableReport, EnableReport, GameFileOutcome,
    InstallAndEnableReport, InstallReport, InstallerError, UninstallReport, BACKUPS_REL,
    PLUGINS_YAML_REL,
};
use super::manifest::{
    names_conflict, parse_manifest_bytes, Manifest, ManifestError, ManifestKind,
};
use super::pack::{pack_plugin, PackError, PackReport};
use super::package::{validate_package, PackageError, ValidatedPackage};
use super::scanner::{
    derive_workshop_dirs, scan, scan_derived_workshops, scan_workshops_tolerant, ScanError,
    ScanReport, WorkshopPackage,
};
use super::state::{
    read_installed_view, write_plugins_yaml, BrokenReason, CoreStatus, CoreView, InstalledPlugin,
    InstalledView, PluginStatus, PluginsConfigError, ScanWarning, StateError,
};

/// Canonical serializable shape for every RExt error crossing the Tauri
/// boundary.
///
/// `code` is the machine readable reason code (`rext.game_running`,
/// `installer.*`, `state.*`, `package.*`, ...), `spec_ref` the spec chapter the
/// rule comes from and `message` a human readable diagnostic. No command turns
/// a structured backend error into a plain string. `details` only carries
/// structured payloads the UI renders (dependents, dependency names, required
/// versions, ...); internal error types and source chains never leak.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SerializedError {
    /// Machine readable reason code.
    pub code: String,
    /// Spec chapter this rule comes from.
    pub spec_ref: String,
    /// Human readable diagnostic.
    pub message: String,
    /// Structured payload for UI display.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<Map<String, Value>>,
}

impl SerializedError {
    /// Build one structured error.
    pub fn new(
        code: impl Into<String>,
        spec_ref: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            code: code.into(),
            spec_ref: spec_ref.into(),
            message: message.into(),
            details: None,
        }
    }

    /// Attach the structured payload rendered by the UI.
    fn with_details(mut self, details: Option<Value>) -> Self {
        self.details = details.and_then(|value| value.as_object().cloned());
        self
    }

    /// The game is running; every mutating command is blocked (spec §9.2
    /// step 7).
    pub fn game_running() -> Self {
        Self::new(
            "rext.game_running",
            "§9.2",
            "Running With Rifles (rwr_game.exe) is running; close the game before changing RExt plugins",
        )
    }
}

impl From<InstallerError> for SerializedError {
    fn from(error: InstallerError) -> Self {
        installer_error(&error)
    }
}

impl From<ScanError> for SerializedError {
    fn from(error: ScanError) -> Self {
        scan_error(&error)
    }
}

impl From<StateError> for SerializedError {
    fn from(error: StateError) -> Self {
        state_error(&error)
    }
}

impl From<PluginsConfigError> for SerializedError {
    fn from(error: PluginsConfigError) -> Self {
        plugins_config_error(&error)
    }
}

impl From<PackageError> for SerializedError {
    fn from(error: PackageError) -> Self {
        package_error(&error)
    }
}

impl From<ManifestError> for SerializedError {
    fn from(error: ManifestError) -> Self {
        manifest_error(&error)
    }
}

impl From<CoreCompatError> for SerializedError {
    fn from(error: CoreCompatError) -> Self {
        core_compat_error(&error)
    }
}

impl From<PackError> for SerializedError {
    fn from(error: PackError) -> Self {
        SerializedError::new(error.code(), error.spec_ref(), error.to_string())
    }
}

fn conflict_source_label(source: ConflictSource) -> &'static str {
    match source {
        ConflictSource::PackageDeclares => "package",
        ConflictSource::InstalledDeclares => "installed",
    }
}

fn core_compat_error(error: &CoreCompatError) -> SerializedError {
    SerializedError::new(
        error.code(),
        error.spec_ref(),
        format!(
            "Plugin `{}` requires RExtCore {} but the installed core is {}",
            error.name, error.required, error.current
        ),
    )
    .with_details(Some(json!({
        "name": error.name,
        "required": error.required.to_string(),
        "current": error.current.to_string(),
    })))
}

fn manifest_error(error: &ManifestError) -> SerializedError {
    SerializedError::new(
        error.code(),
        error.spec_ref(),
        format!("RExt manifest is invalid ({})", error.code()),
    )
    .with_details(Some(json!({ "reason": error.code() })))
}

fn package_error(error: &PackageError) -> SerializedError {
    let (message, details) = match error {
        PackageError::Io { context, message } => (
            format!("Could not read the package while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        PackageError::Zip { message } => (
            format!("Package is not a readable ZIP archive: {message}"),
            None,
        ),
        PackageError::Manifest { source } => return manifest_error(source),
        PackageError::MissingManifest => ("Package has no manifest.yaml".to_string(), None),
        PackageError::EntryNameEncoding { name } => (
            format!("Package entry name is not valid UTF-8: {name}"),
            Some(json!({ "name": name })),
        ),
        PackageError::InvalidEntryPath { name, reason } => (
            format!("Package entry path `{name}` is invalid ({})", reason.code()),
            Some(json!({ "name": name, "reason": reason.code() })),
        ),
        PackageError::DuplicateEntry { name } => (
            format!("Package entry is duplicated case-insensitively: {name}"),
            Some(json!({ "name": name })),
        ),
        PackageError::UnexpectedRootEntry { name } => (
            format!("Unexpected package root entry: {name}"),
            Some(json!({ "name": name })),
        ),
        PackageError::UnexpectedPayloadDirectory { name } => (
            format!("Unexpected payload directory: {name}"),
            Some(json!({ "name": name })),
        ),
        PackageError::PreviewMissing { name } => (
            format!("Declared preview file is missing: {name}"),
            Some(json!({ "name": name })),
        ),
        PackageError::MissingPayloadFile { path } => (
            format!("Manifest file has no payload entry: {path}"),
            Some(json!({ "path": path })),
        ),
        PackageError::UnlistedPayloadFile { path } => (
            format!("Payload file is not listed in the manifest: {path}"),
            Some(json!({ "path": path })),
        ),
        PackageError::CaseMismatch {
            manifest_path,
            zip_path,
        } => (
            format!(
                "Manifest path `{manifest_path}` and package entry `{zip_path}` differ in case"
            ),
            Some(json!({ "manifestPath": manifest_path, "zipPath": zip_path })),
        ),
        PackageError::HashMismatch {
            path,
            expected,
            actual,
        } => (
            format!("Payload hash mismatch at {path}"),
            Some(json!({ "path": path, "expected": expected, "actual": actual })),
        ),
        PackageError::EntryCountLimit { count, limit } => (
            format!("Package has {count} entries, the limit is {limit}"),
            Some(json!({ "count": count, "limit": limit })),
        ),
        PackageError::EntrySizeLimit { name, size, limit } => (
            format!("Package entry `{name}` declares {size} bytes, the limit is {limit}"),
            Some(json!({ "name": name, "size": size, "limit": limit })),
        ),
        PackageError::TotalSizeLimit { total, limit } => (
            format!("Package declares {total} uncompressed bytes, the limit is {limit}"),
            Some(json!({ "total": total, "limit": limit })),
        ),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}

fn plugins_config_error(error: &PluginsConfigError) -> SerializedError {
    let (message, details) = match error {
        PluginsConfigError::Io { context, message } => (
            format!("plugins.yaml could not be accessed while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        PluginsConfigError::Bom => ("plugins.yaml starts with a UTF-8 BOM".to_string(), None),
        PluginsConfigError::SymlinkedConfig { path } => (
            format!("plugins.yaml is a symbolic link: {path}"),
            Some(json!({ "path": path })),
        ),
        PluginsConfigError::InvalidUtf8 => ("plugins.yaml is not valid UTF-8".to_string(), None),
        PluginsConfigError::YamlSyntax { message } => (
            format!("plugins.yaml has a YAML syntax error: {message}"),
            None,
        ),
        PluginsConfigError::AliasNotAllowed => {
            ("plugins.yaml must not use YAML aliases".to_string(), None)
        }
        PluginsConfigError::AnchorNotAllowed => {
            ("plugins.yaml must not use YAML anchors".to_string(), None)
        }
        PluginsConfigError::MultipleDocuments { count } => (
            format!("plugins.yaml has {count} YAML documents, expected one"),
            Some(json!({ "count": count })),
        ),
        PluginsConfigError::RootNotMapping => {
            ("plugins.yaml root must be a mapping".to_string(), None)
        }
        PluginsConfigError::MissingEnabled => {
            ("plugins.yaml has no `enabled` key".to_string(), None)
        }
        PluginsConfigError::UnknownKey { key } => (
            format!("plugins.yaml has an unknown key: {key}"),
            Some(json!({ "key": key })),
        ),
        PluginsConfigError::InvalidType { index } => match index {
            Some(index) => (
                format!("plugins.yaml enabled[{index}] is not a string"),
                Some(json!({ "index": index })),
            ),
            None => (
                "plugins.yaml `enabled` is not a list of strings".to_string(),
                None,
            ),
        },
        PluginsConfigError::InvalidName { name, reason } => (
            format!(
                "plugins.yaml entry `{name}` is not a valid plugin name ({})",
                reason.code()
            ),
            Some(json!({ "name": name, "reason": reason.code() })),
        ),
        PluginsConfigError::DuplicateEntry { name } => (
            format!("plugins.yaml lists `{name}` more than once"),
            Some(json!({ "name": name })),
        ),
        PluginsConfigError::VerificationMismatch { expected, actual } => (
            "plugins.yaml did not match after the atomic replace".to_string(),
            Some(json!({ "expected": expected, "actual": actual })),
        ),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}

fn state_error(error: &StateError) -> SerializedError {
    let (message, details) = match error {
        StateError::GameDirectoryMissing { path } => (
            format!("Game directory does not exist: {path}"),
            Some(json!({ "path": path })),
        ),
        StateError::GameDirectoryNotDirectory { path } => (
            format!("Game directory path is not a directory: {path}"),
            Some(json!({ "path": path })),
        ),
        StateError::Io { context, message } => (
            format!("File system error while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        StateError::PluginsConfig(source) => return plugins_config_error(source),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}

fn scan_error(error: &ScanError) -> SerializedError {
    let (message, details) = match error {
        ScanError::GameDirectoryMissing { path } => (
            format!("Game directory does not exist: {path}"),
            Some(json!({ "path": path })),
        ),
        ScanError::GameDirectoryNotDirectory { path } => (
            format!("Game directory path is not a directory: {path}"),
            Some(json!({ "path": path })),
        ),
        ScanError::WorkshopNotDirectory { path } => (
            format!("Workshop path is not a directory: {path}"),
            Some(json!({ "path": path })),
        ),
        ScanError::Io { context, message } => (
            format!("File system error while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        ScanError::PluginsConfig(source) => return plugins_config_error(source),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}

fn installer_error(error: &InstallerError) -> SerializedError {
    let (message, details) = match error {
        InstallerError::Io { context, message } => (
            format!("File system error while {context}: {message}"),
            Some(json!({ "context": context })),
        ),
        InstallerError::Package(source) => return package_error(source),
        InstallerError::State(source) => return state_error(source),
        InstallerError::PluginsConfig(source) => return plugins_config_error(source),
        InstallerError::CoreNotInstalled => (
            "RExtCore is not installed in the game directory".to_string(),
            None,
        ),
        InstallerError::CoreUnavailable { status, reasons } => (
            "RExtCore files are present but need repair".to_string(),
            Some(json!({
                "status": core_status_label(*status),
                "reasons": reasons.iter().map(BrokenReason::code).collect::<Vec<_>>(),
            })),
        ),
        InstallerError::CoreManifestMissing => {
            ("RExtCore has no readable manifest".to_string(), None)
        }
        InstallerError::Compat(source) => return core_compat_error(source),
        InstallerError::PackageNotPlugin { kind } => (
            format!(
                "Package kind must be `plugin`, got `{}`",
                kind.as_str()
            ),
            Some(json!({ "kind": kind.as_str() })),
        ),
        InstallerError::OriginalExeMismatch {
            plugin,
            expected,
            declared,
        } => (
            format!("Plugin `{plugin}` targets a different original rwr_game.exe"),
            Some(json!({
                "plugin": plugin,
                "expected": expected.to_string(),
                "declared": declared.to_string(),
            })),
        ),
        InstallerError::NameConflict { name, installed } => (
            format!("Plugin `{name}` conflicts with installed plugin `{installed}`"),
            Some(json!({ "name": name, "installed": installed })),
        ),
        InstallerError::InvalidName { name, reason } => (
            format!("Plugin name `{name}` is invalid ({})", reason.code()),
            Some(json!({ "name": name, "reason": reason.code() })),
        ),
        InstallerError::DependencyMissing { plugin, dependency } => (
            format!("Plugin `{plugin}` requires missing dependency `{dependency}`"),
            Some(json!({ "plugin": plugin, "dependency": dependency })),
        ),
        InstallerError::DependencyUnreadable {
            plugin,
            dependency,
            detail,
        } => (
            format!("Plugin `{plugin}` cannot use dependency `{dependency}`: {detail}"),
            Some(json!({
                "plugin": plugin,
                "dependency": dependency,
                "detail": detail,
            })),
        ),
        InstallerError::DependencyVersionUnsatisfied {
            plugin,
            dependency,
            required,
            installed,
        } => (
            format!(
                "Plugin `{plugin}` requires `{dependency}` {required}, installed version is {installed}"
            ),
            Some(json!({
                "plugin": plugin,
                "dependency": dependency,
                "required": required,
                "installed": installed.to_string(),
            })),
        ),
        InstallerError::DependentVersionUnsatisfied {
            plugin,
            dependent,
            required,
            version,
        } => (
            format!(
                "Installed plugin `{dependent}` requires `{plugin}` {required}, but {version} would be installed"
            ),
            Some(json!({
                "plugin": plugin,
                "dependent": dependent,
                "required": required,
                "version": version.to_string(),
            })),
        ),
        InstallerError::DependencyNotEnabled { plugin, dependency } => (
            format!("Plugin `{plugin}` requires `{dependency}` to be enabled"),
            Some(json!({ "plugin": plugin, "dependency": dependency })),
        ),
        InstallerError::DependencyCycle { plugins } => (
            format!("Dependency cycle between: {}", plugins.join(", ")),
            Some(json!({ "plugins": plugins })),
        ),
        InstallerError::Conflict {
            plugin,
            conflicting,
            source,
            range,
        } => (
            format!("Plugin `{plugin}` conflicts with installed plugin `{conflicting}` ({range})"),
            Some(json!({
                "plugin": plugin,
                "conflicting": conflicting,
                "source": conflict_source_label(*source),
                "range": range,
            })),
        ),
        InstallerError::PluginNotInstalled { name } => (
            format!("Plugin `{name}` is not installed"),
            Some(json!({ "name": name })),
        ),
        InstallerError::PluginBroken { name, reasons } => (
            format!("Plugin `{name}` needs repair before this action"),
            Some(json!({
                "name": name,
                "reasons": reasons.iter().map(BrokenReason::code).collect::<Vec<_>>(),
            })),
        ),
        InstallerError::RequiredByEnabled { name, dependents } => (
            format!("Plugin `{name}` is required by enabled plugins"),
            Some(json!({ "name": name, "dependents": dependents })),
        ),
        InstallerError::DependentsEnabled { name, dependents } => (
            format!(
                "Plugin `{name}` is required by enabled plugins: {}; uninstall them first or retry with force to remove them together",
                dependents.join(", ")
            ),
            Some(json!({ "name": name, "dependents": dependents })),
        ),
        InstallerError::RequiredByInstalled { name, dependents } => (
            format!("Plugin `{name}` is required by installed plugins"),
            Some(json!({ "name": name, "dependents": dependents })),
        ),
        InstallerError::StillEnabled { name } => (
            format!("Plugin `{name}` is still enabled"),
            Some(json!({ "name": name })),
        ),
        InstallerError::PackageNotCore { kind } => (
            format!("Package kind must be `core`, got `{}`", kind.as_str()),
            Some(json!({ "kind": kind.as_str() })),
        ),
        InstallerError::CoreIdentityInvalid { name, entry_dll } => (
            format!("RExtCore package identity is invalid: `{name}` / `{entry_dll}`"),
            Some(json!({ "name": name, "entryDll": entry_dll })),
        ),
        InstallerError::GameExeMissing { path } => (
            format!("Game executable `{path}` is missing"),
            Some(json!({ "path": path })),
        ),
        InstallerError::ExeUnknown { path, detail } => (
            format!("Game executable `{path}` is an unknown modification: {detail}"),
            Some(json!({ "path": path, "detail": detail })),
        ),
        InstallerError::OriginalBackupMissing { path } => (
            format!("Pristine EXE backup `{path}` is missing; verify the game with Steam first"),
            Some(json!({ "path": path })),
        ),
        InstallerError::OriginalBackupMismatch {
            path,
            expected,
            actual,
        } => (
            format!("Pristine EXE backup `{path}` does not match originalExeSha256"),
            Some(json!({
                "path": path,
                "expected": expected.to_string(),
                "actual": actual.to_string(),
            })),
        ),
        InstallerError::ExeBaselineChanged {
            installed,
            declared,
            backup,
        } => (
            format!(
                "RExtCore package targets a different rwr_game.exe build (installed \
                 {installed}, package {declared})"
            ),
            Some(json!({
                "installed": installed.to_string(),
                "declared": declared.to_string(),
                "backup": backup.as_ref().map(|hash| hash.to_string()),
            })),
        ),
        InstallerError::CoreUpdateSameVersion { version } => (
            format!("RExtCore {version} is already installed; reinstall or repair it instead"),
            Some(json!({ "version": version.to_string() })),
        ),
        InstallerError::CoreUpdateIncompatiblePlugins { plugins } => (
            format!(
                "RExtCore update is blocked by incompatible enabled sub-plugins: {}",
                plugins.join(", ")
            ),
            Some(json!({ "plugins": plugins })),
        ),
        InstallerError::CoreHasEnabledPlugins { plugins } => (
            format!(
                "RExtCore cannot be disabled while sub-plugins are enabled: {}",
                plugins.join(", ")
            ),
            Some(json!({ "plugins": plugins })),
        ),
        InstallerError::CoreUninstallHasEnabledPlugins { plugins } => (
            format!(
                "RExtCore cannot be uninstalled while sub-plugins are enabled: {}",
                plugins.join(", ")
            ),
            Some(json!({ "plugins": plugins })),
        ),
        InstallerError::CorePatchMissing { exe } => (
            format!("RExtCore manifest has no patchInfo replacement for `{exe}`"),
            Some(json!({ "exe": exe })),
        ),
        InstallerError::FingerprintMismatch { expected, actual } => (
            "Patched section fingerprint does not match the manifest declaration".to_string(),
            Some(json!({
                "expected": expected.to_string(),
                "actual": actual.to_string(),
            })),
        ),
        InstallerError::Patch(source) => (
            format!("EXE patch failed ({})", source.code()),
            Some(json!({ "reason": source.code() })),
        ),
        InstallerError::VersionInfo(source) => (
            format!("VERSIONINFO write failed ({})", source.code()),
            Some(json!({ "reason": source.code() })),
        ),
        InstallerError::Pe(source) => (
            format!("PE read failed ({})", source.code()),
            Some(json!({ "reason": source.code() })),
        ),
        InstallerError::Backfill(source) => (
            format!("manifest backfill failed ({})", source.code()),
            Some(json!({ "reason": source.code() })),
        ),
        InstallerError::UnsupportedFeature { feature } => (
            format!("Package feature `{feature}` is not supported yet"),
            Some(json!({ "feature": feature })),
        ),
        InstallerError::SymlinkTarget { path } => (
            format!("Path `{path}` is a symbolic link"),
            Some(json!({ "path": path })),
        ),
        InstallerError::TargetConflict { path, detail } => (
            format!("Target `{path}` conflicts with the expected file shape: {detail}"),
            Some(json!({ "path": path, "detail": detail })),
        ),
        InstallerError::InvalidTargetPath { path, reason } => (
            format!("Target path `{path}` is invalid ({})", reason.code()),
            Some(json!({ "path": path, "reason": reason.code() })),
        ),
        InstallerError::VerificationFailed {
            path,
            expected,
            actual,
        } => (
            format!("Target `{path}` did not match after commit"),
            Some(json!({
                "path": path,
                "expected": expected,
                "actual": actual,
            })),
        ),
        InstallerError::PackageChanged => {
            ("Package file changed between validation and staging".to_string(), None)
        }
        InstallerError::TransactionRollback {
            txid,
            source,
            errors,
        } => (
            format!("Transaction {txid} failed and rollback was incomplete"),
            Some(json!({
                "txid": txid,
                "sourceCode": source.code(),
                "errors": errors,
            })),
        ),
    };
    SerializedError::new(error.code(), error.spec_ref(), message).with_details(details)
}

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

impl From<GameFileOutcome> for GameFileOutcomeView {
    fn from(outcome: GameFileOutcome) -> Self {
        match outcome {
            GameFileOutcome::Restored {
                target,
                restored_sha256,
            } => Self {
                outcome: "restored".to_string(),
                target,
                expected_sha256: None,
                actual_sha256: None,
                restored_sha256: Some(restored_sha256.to_string()),
            },
            GameFileOutcome::Removed { target } => Self {
                outcome: "removed".to_string(),
                target,
                expected_sha256: None,
                actual_sha256: None,
                restored_sha256: None,
            },
            GameFileOutcome::Missing { target } => Self {
                outcome: "missing".to_string(),
                target,
                expected_sha256: None,
                actual_sha256: None,
                restored_sha256: None,
            },
            GameFileOutcome::Conflict {
                target,
                expected_sha256,
                actual_sha256,
            } => Self {
                outcome: "conflict".to_string(),
                target,
                expected_sha256: Some(expected_sha256.to_string()),
                actual_sha256: Some(actual_sha256.to_string()),
                restored_sha256: None,
            },
        }
    }
}

impl From<CoreInstallReport> for CoreInstallView {
    fn from(report: CoreInstallReport) -> Self {
        Self {
            name: report.name,
            version: report.version.to_string(),
            status: core_status_label(report.status).to_string(),
            txid: report.txid,
            core_dir: report.core_dir.display().to_string(),
            exe_sha256: report.exe_sha256.to_string(),
            section_fingerprint: report.section_fingerprint.to_string(),
            original_backup: report.original_backup.display().to_string(),
            ogre_init_path: report.ogre_init_path.display().to_string(),
            plugins_yaml_created: report.plugins_yaml_created,
            config_installed: report.config_installed,
            config_merged: report.config_merged,
            config_preserved: report.config_preserved,
            game_files: report
                .game_files
                .into_iter()
                .map(|file| file.target)
                .collect(),
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

impl From<CoreUpdateReport> for CoreUpdateView {
    fn from(report: CoreUpdateReport) -> Self {
        Self {
            from_version: report.from_version.to_string(),
            to_version: report.to_version.to_string(),
            status: core_status_label(report.status).to_string(),
            exe_changed: report.exe_changed,
            exe_sha256: report.exe_sha256.to_string(),
            section_fingerprint: report.section_fingerprint.to_string(),
            txid: report.txid,
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

impl From<CoreToggleReport> for CoreToggleView {
    fn from(report: CoreToggleReport) -> Self {
        Self {
            status: core_status_label(report.status).to_string(),
            changed: report.changed,
            exe_sha256: report.exe_sha256.to_string(),
            section_fingerprint: report.section_fingerprint.to_string(),
            txid: report.txid,
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

impl From<CoreUninstallReport> for CoreUninstallView {
    fn from(report: CoreUninstallReport) -> Self {
        Self {
            txid: report.txid,
            exe_restored: report.exe_restored,
            exe_sha256: report.exe_sha256.to_string(),
            removed_core_dir: report.removed_core_dir.display().to_string(),
            removed_ogre_init: report.removed_ogre_init,
            removed_plugins_yaml: report.removed_plugins_yaml,
            removed_config_dir: report
                .removed_config_dir
                .map(|path| path.display().to_string()),
            removed_logs_dir: report
                .removed_logs_dir
                .map(|path| path.display().to_string()),
            removed_defaults_dir: report
                .removed_defaults_dir
                .map(|path| path.display().to_string()),
            game_files: report.game_files.into_iter().map(Into::into).collect(),
            original_backup: report.original_backup.display().to_string(),
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

impl From<InstallReport> for InstallReportView {
    fn from(report: InstallReport) -> Self {
        Self {
            name: report.name,
            version: report.version.to_string(),
            status: plugin_status_label(report.status).to_string(),
            txid: report.txid,
            installed_dir: report.installed_dir.display().to_string(),
            defaults_dir: report.defaults_dir.display().to_string(),
            logs_dir: report.logs_dir.display().to_string(),
            config_installed: report.config_installed,
            config_merged: report.config_merged,
            config_preserved: report.config_preserved,
            game_files: report
                .game_files
                .into_iter()
                .map(|file| file.target)
                .collect(),
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

impl From<EnableReport> for EnableReportView {
    fn from(report: EnableReport) -> Self {
        Self {
            name: report.name,
            status: plugin_status_label(report.status).to_string(),
            enabled: report.enabled,
            changed: report.changed,
        }
    }
}

impl From<DisableReport> for DisableReportView {
    fn from(report: DisableReport) -> Self {
        Self {
            name: report.name,
            status: plugin_status_label(report.status).to_string(),
            enabled: report.enabled,
            cascaded: report.cascaded,
            removed: report.removed,
            changed: report.changed,
        }
    }
}

impl From<UninstallReport> for UninstallReportView {
    fn from(report: UninstallReport) -> Self {
        Self {
            name: report.name,
            removed_plugin_dir: report.removed_plugin_dir.display().to_string(),
            removed_config_dir: report
                .removed_config_dir
                .map(|path| path.display().to_string()),
            retained_config_dir: report
                .retained_config_dir
                .map(|path| path.display().to_string()),
            removed_defaults_dir: report
                .removed_defaults_dir
                .map(|path| path.display().to_string()),
            cascaded: report.cascaded,
            game_files: report.game_files.into_iter().map(Into::into).collect(),
            txid: report.txid,
            backup_dir: report.backup_dir.map(|path| path.display().to_string()),
        }
    }
}

/// Per-attempt deadline for the `tasklist` game process probe (spec §9.2
/// step 7); a probe that does not finish in time is fail-closed, blocking
/// the mutation command. Real machines under load (antivirus scans, spinning
/// disks) regularly exceed a 3 s budget, which turned every mutating command
/// into `rext.game_check_failed`; 8 s plus a second attempt keeps the
/// fail-closed contract usable.
#[cfg(not(test))]
const GAME_CHECK_TIMEOUT: Duration = Duration::from_secs(8);
/// Detection attempts before the fail-closed error is surfaced.
#[cfg(not(test))]
const GAME_CHECK_ATTEMPTS: usize = 2;
/// Poll interval for `Child::try_wait`.
const PROCESS_POLL_INTERVAL: Duration = Duration::from_millis(20);
/// How long one game-process probe result remains valid (feedback #9).
///
/// Every mutating command probes for `rwr_game.exe`; a real `tasklist` run
/// costs 1–3 s (worst case 16 s with the retry), which made each action feel
/// slow. A 3 s TTL collapses bursts (`reorder` then `enable` then `disable`,
/// ...) into a single probe.
#[cfg(not(test))]
const GAME_PROBE_TTL: Duration = Duration::from_secs(3);

/// Last real probe result and the instant it was taken.
///
/// Only [`probe_game_running_cached`] touches this at runtime; tests drive the
/// same lookup/store helpers with an explicit clock instead of sleeping.
static GAME_PROBE_CACHE: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// Test override for the real process probe.
#[cfg(test)]
static TEST_GAME_RUNNING: AtomicBool = AtomicBool::new(false);
/// Serializes tests that flip [`TEST_GAME_RUNNING`].
#[cfg(test)]
static TEST_GAME_STATE_LOCK: Mutex<()> = Mutex::new(());

/// Whether a platform can probe for the game process (spec §9.2 step 7).
///
/// Kept independent of `cfg` so the platform decision is testable on every
/// host; only Windows can run `tasklist` against `rwr_game.exe`.
fn platform_supports_game_process_detection(platform: &str) -> bool {
    platform.eq_ignore_ascii_case("windows")
}

/// Whether `rwr_game.exe` is currently running (spec §9.2 step 7).
///
/// Only the Tauri command wrappers call this. The command cores take the flag
/// as an argument so tests can inject the state; unit tests also override the
/// detection itself here to regression-test the public wrappers.
#[cfg(test)]
fn detect_game_running() -> Result<bool, SerializedError> {
    Ok(TEST_GAME_RUNNING.load(Ordering::SeqCst))
}

/// Borrow the probe cache, recovering from a poisoned mutex.
///
/// The cache holds no invariant beyond "the last probe result", so a panic in
/// an unrelated critical section must not take every mutating command down.
fn game_probe_cache() -> MutexGuard<'static, Option<(Instant, bool)>> {
    GAME_PROBE_CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Return the cached probe result when it is younger than `ttl`.
///
/// `now` is a parameter so the TTL policy is testable without sleeping; an
/// entry exactly `ttl` old is stale.
fn probe_cache_lookup(now: Instant, ttl: Duration) -> Option<bool> {
    let cached = *game_probe_cache();
    cached
        .filter(|(taken_at, _)| now.saturating_duration_since(*taken_at) < ttl)
        .map(|(_, running)| running)
}

/// Store one probe result taken at `now`.
fn probe_cache_store(now: Instant, running: bool) {
    *game_probe_cache() = Some((now, running));
}

/// Probe the game process, reusing a result younger than `ttl`.
///
/// Both the clock and the probe are injected so the TTL policy can be
/// exercised without a real `tasklist` run and without sleeping. A failed
/// probe is never cached: a transient timeout must not be pinned for the whole
/// TTL.
fn probe_game_running_cached(
    now: Instant,
    ttl: Duration,
    probe: impl FnOnce() -> Result<bool, SerializedError>,
) -> Result<bool, SerializedError> {
    if let Some(running) = probe_cache_lookup(now, ttl) {
        return Ok(running);
    }
    let running = probe()?;
    probe_cache_store(now, running);
    Ok(running)
}

/// Whether `rwr_game.exe` is currently running (spec §9.2 step 7).
///
/// The result is cached for [`GAME_PROBE_TTL`], measured from the instant the
/// probe starts, so a slow probe shortens the window (it only ever expires
/// sooner, never later). A burst of mutating commands therefore triggers one
/// `tasklist` probe instead of one per command (#9).
///
/// Race window: the game can start after a cached "not running" answer.
/// Within that TTL window every write to `rwr_game.exe` fails on the OS file
/// lock, so the install/uninstall transactions roll back; `plugins.yaml`
/// writes in the same window are accepted, and because they commit inside the
/// same transaction they are rolled back with it — no half-applied state.
#[cfg(not(test))]
fn detect_game_running() -> Result<bool, SerializedError> {
    if !platform_supports_game_process_detection(std::env::consts::OS) {
        return Err(SerializedError::new(
            "rext.game_check_unsupported",
            "§9.2",
            format!(
                "game process detection is not supported on {}",
                std::env::consts::OS
            ),
        ));
    }
    probe_game_running_cached(Instant::now(), GAME_PROBE_TTL, probe_game_running)
}

/// Windows `CREATE_NO_WINDOW` process flag: console tools like `tasklist`
/// would otherwise flash a console window on every mutating command.
#[cfg(all(windows, not(test)))]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// One fail-closed `tasklist` probe, retried once before surfacing the error.
#[cfg(not(test))]
fn probe_game_running() -> Result<bool, SerializedError> {
    let mut last_error = None;
    for _ in 0..GAME_CHECK_ATTEMPTS {
        let mut command = Command::new("tasklist");
        command.args(["/FI", "IMAGENAME eq rwr_game.exe", "/FO", "CSV", "/NH"]);
        // Hide the console window this console tool would otherwise pop up
        // on every mutating command (user feedback #1). Windows-only API;
        // other platforms short-circuit before this fn is called.
        #[cfg(windows)]
        command.creation_flags(CREATE_NO_WINDOW);
        match run_process_with_timeout(&mut command, GAME_CHECK_TIMEOUT) {
            Ok(output) if output.status.success() => {
                return Ok(tasklist_reports_game(&String::from_utf8_lossy(
                    &output.stdout,
                )));
            }
            Ok(output) => {
                last_error = Some(game_check_failed(format!(
                    "tasklist exited with {}: {}",
                    output.status,
                    String::from_utf8_lossy(&output.stderr).trim()
                )));
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| game_check_failed("game process probe did not run")))
}

/// Run one process with a hard deadline.
///
/// Polls `try_wait` instead of blocking in `output()`, so a hung `tasklist`
/// cannot stall a mutation command. On timeout (or a wait failure) the child is
/// killed and reaped, and a fail-closed `rext.game_check_failed` is returned.
fn run_process_with_timeout(
    command: &mut Command,
    timeout: Duration,
) -> Result<Output, SerializedError> {
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| game_check_failed(format!("failed to start `{program}`: {error}")))?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => {
                return child.wait_with_output().map_err(|error| {
                    game_check_failed(format!("failed to read `{program}` output: {error}"))
                });
            }
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(game_check_failed(format!(
                        "`{program}` did not finish within {} ms",
                        timeout.as_millis()
                    )));
                }
                thread::sleep((deadline - now).min(PROCESS_POLL_INTERVAL));
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(game_check_failed(format!(
                    "failed to wait for `{program}`: {error}"
                )));
            }
        }
    }
}

fn game_check_failed(message: impl Into<String>) -> SerializedError {
    SerializedError::new("rext.game_check_failed", "§9.2", message)
}

/// Return the first field of one `tasklist` output line.
///
/// Handles quoted CSV fields (including embedded commas and doubled quotes),
/// unquoted CSV fields and the default table output. Unterminated quotes yield
/// `None` rather than a partial match.
fn first_process_field(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix('"') {
        let mut value = String::new();
        let mut characters = rest.chars();
        while let Some(character) = characters.next() {
            if character == '"' {
                if characters.as_str().starts_with('"') {
                    value.push('"');
                    characters.next();
                } else {
                    return Some(value);
                }
            } else {
                value.push(character);
            }
        }
        None
    } else {
        Some(
            trimmed
                .split(|character: char| character == ',' || character.is_whitespace())
                .next()
                .unwrap_or("")
                .to_string(),
        )
    }
}

/// Parse `tasklist` output for the game image name.
///
/// Only an exact first-column match of `rwr_game.exe` (case insensitive) counts,
/// so a comma inside another image name never produces a false positive.
fn tasklist_reports_game(output: &str) -> bool {
    output.lines().any(|line| {
        first_process_field(line).is_some_and(|field| field.eq_ignore_ascii_case("rwr_game.exe"))
    })
}

/// Block a mutating command while the game is running (spec §9.2 step 7).
fn ensure_game_not_running(game_running: bool) -> Result<(), SerializedError> {
    if game_running {
        Err(SerializedError::game_running())
    } else {
        Ok(())
    }
}

/// Validate and normalize the configured game directory (spec §9.2).
///
/// An empty value (after trimming) uses the shared `game_dir_missing`
/// semantics. A relative value is rejected instead of being resolved against
/// the process working directory; UNC paths are absolute and therefore
/// accepted.
fn ensure_game_dir_configured(
    game_dir: &Path,
    missing_code: &'static str,
) -> Result<PathBuf, SerializedError> {
    let raw = game_dir.to_string_lossy();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(SerializedError::new(
            missing_code,
            "§9.2",
            "game directory is not configured",
        ));
    }
    let normalized = PathBuf::from(trimmed);
    if !normalized.is_absolute() {
        return Err(SerializedError::new(
            "rext.game_dir_invalid",
            "§9.2",
            "game directory must be an absolute path",
        ));
    }
    Ok(normalized)
}

fn core_status_label(status: CoreStatus) -> &'static str {
    match status {
        CoreStatus::Active => "active",
        CoreStatus::Disabled => "disabled",
        CoreStatus::Installed => "installed",
        CoreStatus::Broken => "broken",
    }
}

fn plugin_status_label(status: PluginStatus) -> &'static str {
    match status {
        PluginStatus::Enabled => "enabled",
        PluginStatus::Installed => "installed",
        PluginStatus::Broken => "broken",
    }
}

fn broken_reason_view(reason: &BrokenReason) -> SerializedError {
    let (message, details) = match reason {
        BrokenReason::ManifestMissing => ("manifest.yaml is missing".to_string(), None),
        BrokenReason::ManifestUnreadable { message } => {
            (format!("manifest.yaml could not be read: {message}"), None)
        }
        BrokenReason::ManifestInvalid(source) => (
            format!("manifest.yaml is invalid ({})", source.code()),
            Some(json!({ "reason": source.code() })),
        ),
        BrokenReason::EntryDllMissing { entry_dll } => (
            format!("Entry DLL `{entry_dll}` is missing"),
            Some(json!({ "entryDll": entry_dll })),
        ),
        BrokenReason::NameMismatch {
            directory,
            manifest_name,
        } => (
            format!("Directory `{directory}` does not match manifest name `{manifest_name}`"),
            Some(json!({ "directory": directory, "manifestName": manifest_name })),
        ),
        BrokenReason::KindMismatch { expected, actual } => (
            format!(
                "Manifest kind `{}` does not match install location `{}`",
                actual.as_str(),
                expected.as_str()
            ),
            Some(json!({
                "expected": expected.as_str(),
                "actual": actual.as_str(),
            })),
        ),
        BrokenReason::CoreIdentityMismatch { name, entry_dll } => (
            format!("RExtCore manifest identity is invalid: `{name}` / `{entry_dll}`"),
            Some(json!({ "name": name, "entryDll": entry_dll })),
        ),
        BrokenReason::DirectoryExpected { path } => (
            format!("`{path}` is not a directory"),
            Some(json!({ "path": path })),
        ),
        BrokenReason::SymlinkedDirectory { path } => (
            format!("`{path}` is a symbolic link and was not followed"),
            Some(json!({ "path": path })),
        ),
        BrokenReason::InvalidDirectoryName { directory, reason } => (
            format!(
                "Directory name `{directory}` is invalid ({})",
                reason.code()
            ),
            Some(json!({ "directory": directory, "reason": reason.code() })),
        ),
        BrokenReason::GameExeMissing { path, message } => (
            format!("Game executable `{path}` is missing: {message}"),
            Some(json!({ "path": path })),
        ),
        BrokenReason::GameExeUnknown { path, detail } => (
            format!("Game executable `{path}` is an unknown modification: {detail}"),
            Some(json!({ "path": path, "detail": detail })),
        ),
    };
    SerializedError::new(reason.code(), reason.spec_ref(), message).with_details(details)
}

fn warning_view(warning: &ScanWarning) -> SerializedError {
    let (message, details) = match warning {
        ScanWarning::EnabledGhost { name } => (
            format!("plugins.yaml lists `{name}`, which is not installed"),
            Some(json!({ "name": name })),
        ),
        ScanWarning::SubPluginsNotDirectory { path } => (
            format!("`{path}` is not a directory; no plugins are installed"),
            Some(json!({ "path": path })),
        ),
        ScanWarning::SubPluginsSymlinked { path } => (
            format!("`{path}` is a symbolic link; no plugins are installed"),
            Some(json!({ "path": path })),
        ),
        ScanWarning::ExternalCoreLoadLine { path } => (
            format!(
                "`{path}` enables `Plugin=RExtCore` for the pristine executable; \
                 disabling the core cannot stop that load source"
            ),
            Some(json!({ "path": path })),
        ),
    };
    SerializedError::new(warning.code(), warning.spec_ref(), message).with_details(details)
}

fn installed_core_compat(installed: &InstalledView) -> Option<StrictVersion> {
    installed
        .core
        .as_ref()?
        .manifest
        .as_ref()
        .map(|manifest| manifest.rextcore_compat_version)
}

fn core_view(core: &CoreView) -> RextCoreView {
    RextCoreView {
        status: core_status_label(core.status).to_string(),
        name: core.manifest.as_ref().map(|manifest| manifest.name.clone()),
        version: core
            .manifest
            .as_ref()
            .map(|manifest| manifest.version.to_string()),
        rextcore_compat_version: core
            .manifest
            .as_ref()
            .map(|manifest| manifest.rextcore_compat_version.to_string()),
        broken_reasons: core.broken_reasons.iter().map(broken_reason_view).collect(),
    }
}

fn installed_plugin_view(plugin: &InstalledPlugin, enabled: &[String]) -> InstalledPluginView {
    let order = enabled
        .iter()
        .position(|entry| names_conflict(entry, &plugin.name))
        .map(|index| index + 1);
    InstalledPluginView {
        name: plugin.name.clone(),
        version: plugin.version().map(|version| version.to_string()),
        status: plugin_status_label(plugin.status).to_string(),
        order,
        broken_reasons: plugin
            .broken_reasons
            .iter()
            .map(broken_reason_view)
            .collect(),
    }
}

/// Steam Workshop item id owning `package_path`, when the package sits in
/// `<lib>/steamapps/workshop/content/<app_id>/<item>/...`.
///
/// A manually configured Workshop directory has no such shape and yields
/// `None`, so only real subscribed items can be removed as a unit.
fn workshop_item_id_of(package_path: &Path) -> Option<String> {
    // Walk up from the package file: the Workshop item directory is the one
    // whose grandparent is the `content` folder of a `steamapps` directory.
    for dir in package_path.ancestors().skip(1) {
        let Some(app_dir) = dir.parent() else {
            break;
        };
        let Some(content) = app_dir.parent() else {
            break;
        };
        if content
            .file_name()
            .is_some_and(|value| value.eq_ignore_ascii_case("content"))
            && content
                .parent()
                .and_then(Path::parent)
                .and_then(Path::file_name)
                .is_some_and(|value| value.eq_ignore_ascii_case("steamapps"))
        {
            return Some(dir.file_name()?.to_string_lossy().into_owned());
        }
    }
    None
}

fn scan_view(report: &ScanReport) -> ScanView {
    let core_compat = installed_core_compat(&report.installed);
    let mut available = Vec::new();
    let mut incompatible = Vec::new();
    for package in &report.workshop.packages {
        match package {
            WorkshopPackage::Available(package) if package.kind == ManifestKind::Plugin => {
                available.push(AvailablePackageView {
                    name: package.name.clone(),
                    kind: "plugin".to_string(),
                    version: package.version.to_string(),
                    rextcore_compat_version: package.rextcore_compat_version.to_string(),
                    compatible: core_compat.is_some_and(|core| {
                        is_core_compatible(core, package.rextcore_compat_version)
                    }),
                    needs_update: package.needs_update,
                    path: package.path.display().to_string(),
                    entry_dll: package.entry_dll.clone(),
                    modified_ms: package.modified_ms,
                    workshop_item_id: workshop_item_id_of(&package.path),
                });
            }
            // Core packages are installable through the dedicated core
            // lifecycle command (spec §9.4); the plugin-compat gate does not
            // apply.
            WorkshopPackage::Available(package) if package.kind == ManifestKind::Core => {
                available.push(AvailablePackageView {
                    name: package.name.clone(),
                    kind: "core".to_string(),
                    version: package.version.to_string(),
                    rextcore_compat_version: package.rextcore_compat_version.to_string(),
                    compatible: true,
                    needs_update: package.needs_update,
                    path: package.path.display().to_string(),
                    entry_dll: package.entry_dll.clone(),
                    modified_ms: package.modified_ms,
                    workshop_item_id: workshop_item_id_of(&package.path),
                });
            }
            // Neither `plugin` nor `core` (no other kind exists today).
            WorkshopPackage::Available(_) => {}
            WorkshopPackage::Incompatible(package) => {
                incompatible.push(IncompatiblePackageView {
                    name: package
                        .path
                        .file_name()
                        .map(|name| name.to_string_lossy().into_owned())
                        .unwrap_or_else(|| package.path.display().to_string()),
                    path: package.path.display().to_string(),
                    error: SerializedError::from(package.error.clone()),
                });
            }
        }
    }
    ScanView {
        core: report.installed.core.as_ref().map(core_view),
        plugins: report
            .installed
            .plugins
            .iter()
            .map(|plugin| installed_plugin_view(plugin, &report.installed.enabled))
            .collect(),
        enabled: report.installed.enabled.clone(),
        available,
        incompatible,
        warnings: report.installed.warnings.iter().map(warning_view).collect(),
    }
}

/// Read-only scan core (spec §9.1 / §9.2). No game-running lock applies.
///
/// An empty `game_dir` is "not configured". Empty Workshop entries are
/// ignored and duplicate paths are collapsed preserving the first occurrence.
/// A non-empty manual list scans only those directories (each at its first
/// level, highest version per plugin identity); a path that is not a
/// directory is downgraded to a `scanner.workshop_dir_not_directory` warning
/// and the remaining directories still scan (TASK decision D1/D2/D3: invalid
/// Workshop configuration must not fail the installed view). An empty list
/// falls back to the Steam `appmanifest` auto-derivation, which degrades to
/// the no-workshop scan when no Steam layout is detected.
#[cfg(test)]
fn scan_rext(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
    disabled_items: &[String],
) -> Result<ScanView, SerializedError> {
    scan_rext_with(game_dir, workshop_dirs, disabled_items, true)
}

/// [`scan_rext`] with an explicit workshop switch.
///
/// `scan_workshop == false` returns the installed view only (RExtCore and
/// installed sub-plugins) and never reads a Workshop directory, while still
/// requiring a configured game directory.
fn scan_rext_with(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
    disabled_items: &[String],
    scan_workshop: bool,
) -> Result<ScanView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "scanner.game_dir_missing")?;
    if !scan_workshop {
        let report = scan(&game_dir, None)?;
        return Ok(scan_view(&report));
    }
    let mut configured: Vec<PathBuf> = Vec::new();
    for dir in workshop_dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !configured.contains(dir) {
            configured.push(dir.clone());
        }
    }
    if configured.is_empty() {
        // The Workshop setting is not configured: derive the Steam Workshop
        // item directories from the game installation (spec §9.2). Without a
        // detectable Steam layout this degrades to the no-workshop scan.
        let derived = derive_workshop_dirs(&game_dir, disabled_items);
        let report = if derived.is_empty() {
            scan(&game_dir, None)?
        } else {
            scan_derived_workshops(&game_dir, &derived)?
        };
        return Ok(scan_view(&report));
    }
    let (report, warnings) = scan_workshops_tolerant(&game_dir, &configured)?;
    let mut view = scan_view(&report);
    // Manually configured scan directories have no Workshop item identity:
    // recording an item id from the path would offer a Remove action whose
    // disabled-item list is never consulted for configured sources, so every
    // available row from a manual directory reports `workshopItemId: null`.
    for package in &mut view.available {
        package.workshop_item_id = None;
    }
    view.warnings
        .extend(warnings.into_iter().map(SerializedError::from));
    Ok(view)
}

/// Reorder the `enabled` list of `plugins.yaml` (spec §5.2).
///
/// `names` must be a permutation of the current enabled list — same members,
/// matched with the name-conflict rule. The list defines the sub-plugin load
/// order, so it only ever permutes, never adds or removes. A dependency must
/// load before its dependent (spec §9.9 step 5); a submitted order that
/// violates this is rejected unless `force` is `true`.
fn set_plugins_order(
    game_dir: &Path,
    names: &[String],
    force: bool,
    game_running: bool,
) -> Result<EnabledOrderView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    let view = read_installed_view(&game_dir).map_err(SerializedError::from)?;
    if view.core.is_none() {
        return Err(SerializedError::new(
            "state.core_missing",
            "§5.2",
            "RExtCore is not installed; there is no plugin load order to reorder",
        ));
    }
    if names.len() != view.enabled.len() {
        return Err(SerializedError::new(
            "state.order_mismatch",
            "§5.2",
            format!(
                "the submitted order has {} entries, but {} plugins are enabled",
                names.len(),
                view.enabled.len()
            ),
        ));
    }
    let mut ordered = Vec::with_capacity(names.len());
    let mut remaining: Vec<String> = view.enabled.clone();
    for name in names {
        let position = remaining
            .iter()
            .position(|candidate| names_conflict(candidate, name))
            .ok_or_else(|| {
                SerializedError::new(
                    "state.order_unknown_plugin",
                    "§5.2",
                    format!("\"{name}\" is not part of the enabled plugin list"),
                )
            })?;
        ordered.push(remaining.remove(position));
    }
    let conflicts = order_dependency_conflicts(&view, &ordered);
    if !conflicts.is_empty() && !force {
        let pairs: Vec<Value> = conflicts
            .iter()
            .map(|(dependent, dependency)| {
                json!({ "dependent": dependent, "dependency": dependency })
            })
            .collect();
        return Err(SerializedError::new(
            "order.dependency_conflict",
            "§5.2",
            format!(
                "the submitted order loads plugins before their dependencies: {}",
                conflicts
                    .iter()
                    .map(|(dependent, dependency)| format!("{dependent} requires {dependency}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
        .with_details(Some(json!({ "pairs": pairs }))));
    }
    write_plugins_yaml(&game_dir.join(PLUGINS_YAML_REL), &ordered)
        .map_err(SerializedError::from)?;
    Ok(EnabledOrderView { enabled: ordered })
}

/// Pairs `(dependent, dependency)` whose dependency chain loads after the
/// dependent in `ordered` (dependencies must come first, spec §9.9 step 5).
///
/// The comparison uses the transitive dependency closure, so reversing a
/// chain reports both the direct and the inherited inversions.
fn order_dependency_conflicts(view: &InstalledView, ordered: &[String]) -> Vec<(String, String)> {
    let mut conflicts = Vec::new();
    for (index, name) in ordered.iter().enumerate() {
        let Some(manifest) = view
            .plugin(name)
            .and_then(|plugin| plugin.manifest.as_ref())
        else {
            continue;
        };
        let mut dependencies = Vec::new();
        collect_order_dependencies(view, manifest, &mut dependencies, &mut vec![name.clone()]);
        for dependency in &dependencies {
            let Some(dependency_index) = ordered
                .iter()
                .position(|candidate| names_conflict(candidate, dependency))
            else {
                continue;
            };
            if dependency_index > index {
                conflicts.push((name.clone(), dependency.clone()));
            }
        }
    }
    conflicts
}

/// Transitive dependency closure of `manifest` over the installed plugins.
fn collect_order_dependencies(
    view: &InstalledView,
    manifest: &Manifest,
    closure: &mut Vec<String>,
    visiting: &mut Vec<String>,
) {
    for (dependency, _) in &manifest.dependencies {
        if closure
            .iter()
            .chain(visiting.iter())
            .any(|known| names_conflict(known, dependency))
        {
            continue;
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            continue;
        };
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            continue;
        };
        visiting.push(dependency_plugin.name.clone());
        collect_order_dependencies(view, dependency_manifest, closure, visiting);
        visiting.pop();
        closure.push(dependency_plugin.name.clone());
    }
}

/// Serializable new `plugins.yaml` order (spec §5.2).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EnabledOrderView {
    /// Effective `plugins.yaml` order after the reorder.
    pub enabled: Vec<String>,
}

/// Event a mutating command emits so the page can label the current step
/// (feedback #4 / #9).
const REXT_PROGRESS_EVENT: &str = "rext://progress";
/// Step emitted before the game-process probe, the slow part of a mutation.
const PROGRESS_GAME_CHECK: &str = "game-check";
/// Step emitted once the probe cleared the mutation.
const PROGRESS_MUTATING: &str = "mutating";

/// Emit one `rext://progress` step to the page.
///
/// A dropped emit only costs the step label — the mutation itself is
/// unaffected — so the send error is deliberately ignored.
fn emit_progress(app: &AppHandle, step: &str) {
    let _ = app.emit(REXT_PROGRESS_EVENT, json!({ "step": step }));
}

/// Progress sink of one command, derived from its [`AppHandle`].
fn app_progress(app: &AppHandle) -> impl FnMut(&str) + '_ {
    move |step| emit_progress(app, step)
}

/// Validate the game directory, report progress, probe the game process and
/// hand the resolved directory plus the fail-closed probe result to `body`
/// (spec §9.2 step 7).
///
/// Every mutating command runs through here, so the page always sees
/// `game-check` while the probe runs and `mutating` once the transaction
/// starts. Order matters: an unset or relative game directory is reported
/// before the running lock.
fn run_mutation<R>(
    mut progress: impl FnMut(&str),
    game_dir: &str,
    body: impl FnOnce(&Path, bool) -> Result<R, SerializedError>,
) -> Result<R, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    progress(PROGRESS_GAME_CHECK);
    let game_running = detect_game_running()?;
    progress(PROGRESS_MUTATING);
    body(&game_dir, game_running)
}

/// Reorder the enabled sub-plugins (spec §5.2).
///
/// `async` on purpose: a synchronous command runs inline on the IPC thread and
/// would delay every `rext://progress` event until the probe returned, which is
/// exactly the "page feels stuck" symptom (#4).
#[tauri::command]
pub async fn rext_set_order(
    app: AppHandle,
    game_dir: String,
    names: Vec<String>,
    force: bool,
) -> Result<EnabledOrderView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        set_plugins_order(game_dir, &names, force, game_running)
    })
}

/// Install core (spec §9.8); the caller supplies the game-running flag.
fn install_rext(
    game_dir: &Path,
    package_path: &Path,
    enable: bool,
    game_running: bool,
) -> Result<InstallView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    if enable {
        let InstallAndEnableReport {
            install,
            enable,
            enable_error,
        } = install_and_enable_subplugin(&game_dir, package_path)?;
        Ok(InstallView {
            install: install.into(),
            enable: enable.map(Into::into),
            enable_error: enable_error.map(SerializedError::from),
        })
    } else {
        Ok(InstallView {
            install: install_subplugin(&game_dir, package_path)?.into(),
            enable: None,
            enable_error: None,
        })
    }
}

/// Enable core (spec §9.9); the caller supplies the game-running flag.
///
/// Enabling an already enabled plugin is an idempotent no-op: the command
/// returns `changed = false` without touching `plugins.yaml` (UI switches).
fn enable_rext(
    game_dir: &Path,
    name: &str,
    game_running: bool,
) -> Result<EnableReportView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    let view = read_installed_view(&game_dir)?;
    if let Some(plugin) = view.plugin(name) {
        if plugin.status == PluginStatus::Enabled {
            return Ok(EnableReportView {
                name: plugin.name.clone(),
                status: plugin_status_label(plugin.status).to_string(),
                enabled: view.enabled.clone(),
                changed: false,
            });
        }
    }
    Ok(enable_subplugin(&game_dir, name)?.into())
}

/// Disable core (spec §9.10); the caller supplies the game-running flag.
///
/// Disabling an already disabled plugin is an idempotent no-op for any
/// `cascade` value: `changed = false` and no file is touched.
fn disable_rext(
    game_dir: &Path,
    name: &str,
    cascade: bool,
    game_running: bool,
) -> Result<DisableReportView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    let view = read_installed_view(&game_dir)?;
    if let Some(plugin) = view.plugin(name) {
        let is_enabled = view
            .enabled
            .iter()
            .any(|entry| names_conflict(entry, &plugin.name));
        if !is_enabled {
            return Ok(DisableReportView {
                name: plugin.name.clone(),
                status: plugin_status_label(plugin.status).to_string(),
                enabled: view.enabled.clone(),
                cascaded: Vec::new(),
                removed: Vec::new(),
                changed: false,
            });
        }
    }
    Ok(disable_subplugin(&game_dir, name, cascade)?.into())
}

/// Uninstall core (spec §9.12); the caller supplies the game-running flag.
///
/// The plugin is removed from `plugins.yaml` automatically. Enabled dependents
/// block the uninstall with `installer.dependents_enabled` unless `force` is
/// `true`, in which case they are uninstalled first.
fn uninstall_rext(
    game_dir: &Path,
    name: &str,
    remove_config: bool,
    force: bool,
    game_running: bool,
) -> Result<UninstallReportView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(uninstall_subplugin(&game_dir, name, remove_config, force)?.into())
}

/// Install core (spec §9.4); the caller supplies the game-running flag.
fn install_core_rext(
    game_dir: &Path,
    package_path: &Path,
    game_running: bool,
) -> Result<CoreInstallView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(install_rext_core(&game_dir, package_path)?.into())
}

/// Enable core (spec §9.5); the caller supplies the game-running flag.
fn enable_core_rext(
    game_dir: &Path,
    game_running: bool,
) -> Result<CoreToggleView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(enable_rext_core(&game_dir)?.into())
}

/// Disable core (spec §9.5); the caller supplies the game-running flag.
fn disable_core_rext(
    game_dir: &Path,
    game_running: bool,
) -> Result<CoreToggleView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(disable_rext_core(&game_dir)?.into())
}

/// Uninstall core (spec §9.7); the caller supplies the game-running flag.
fn uninstall_core_rext(
    game_dir: &Path,
    remove_config: bool,
    game_running: bool,
) -> Result<CoreUninstallView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(uninstall_rext_core(&game_dir, remove_config)?.into())
}

/// Update core to a same-baseline package (spec §9.6); the caller supplies
/// the game-running flag.
fn update_core_rext(
    game_dir: &Path,
    package_path: &Path,
    game_running: bool,
) -> Result<CoreUpdateView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(update_rext_core(&game_dir, package_path)?.into())
}

/// Scan RExt state in one game directory (read only; spec §9.1 / §9.2).
///
/// Read-only command: it deliberately has no game-running check. When
/// `workshop_dirs` is absent or empty, Steam Workshop directories are derived
/// from the game installation; when non-empty, only those directories are
/// scanned and invalid entries are reported as warnings.
///
/// `async` on purpose: the scan hashes the game EXE, walks `RExtPlugins` and
/// validates every Workshop `.rextpkg` (full per-file SHA-256), which blocks
/// for hundreds of milliseconds on real trees. A synchronous command runs on
/// the main/UI thread and would freeze the webview on every page entry (#4);
/// this runs the body on the async runtime's blocking pool instead.
#[tauri::command]
pub async fn rext_scan(
    game_dir: String,
    workshop_dirs: Option<Vec<String>>,
    disabled_items: Option<Vec<String>>,
    scan_workshop: Option<bool>,
) -> Result<ScanView, SerializedError> {
    let workshop_dirs: Vec<PathBuf> = workshop_dirs
        .unwrap_or_default()
        .into_iter()
        .map(PathBuf::from)
        .collect();
    let disabled_items = disabled_items.unwrap_or_default();
    let scan_shop = scan_workshop.unwrap_or(true);
    tauri::async_runtime::spawn_blocking(move || {
        scan_rext_with(
            Path::new(&game_dir),
            &workshop_dirs,
            &disabled_items,
            scan_shop,
        )
    })
    .await
    .map_err(|error| {
        SerializedError::new(
            "installer.thread_join_failed",
            "§9.2",
            format!("scan worker failed: {error}"),
        )
    })?
}

/// Resolve the persistent backup directory of one game directory (spec §9.12).
///
/// The folder is created by the first core install, so a missing directory is
/// a structured error instead of an empty OS folder being opened.
fn backups_dir(game_dir: &str) -> Result<PathBuf, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    let backups = native_separators(&game_dir.join(BACKUPS_REL));
    if !backups.is_dir() {
        return Err(SerializedError::new(
            "rext.backups_missing",
            "§9.12",
            "no backups directory yet; it is created on the first core install",
        ));
    }
    Ok(backups)
}

/// Rebuild a path with platform separators.
///
/// `BACKUPS_REL` embeds forward slashes and `Path::join` keeps them as-is.
/// Windows Explorer receives the path as a command line argument, treats a
/// mixed-separator path as invalid and opens the user profile directory
/// instead — normalize before handing any path to the OS shell.
fn native_separators(path: &Path) -> PathBuf {
    path.components().collect()
}

/// Open the persistent backup directory in the OS file manager (spec §9.12).
#[tauri::command]
pub fn rext_open_backups(app: AppHandle, game_dir: String) -> Result<(), SerializedError> {
    let backups = backups_dir(&game_dir)?;
    app.opener()
        .open_path(backups.to_string_lossy().to_string(), None::<String>)
        .map_err(|error| {
            SerializedError::new(
                "rext.backups_open_failed",
                "§9.12",
                format!("could not open the backups folder: {error}"),
            )
        })
}

/// Result of one backup retention pass (TASK #2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    /// Transaction backup directories removed by this pass (full paths).
    pub pruned: Vec<String>,
    /// Transaction backup directories that could not be removed. The pass
    /// keeps going and reports them instead of failing the command.
    pub failed: Vec<String>,
    /// Transaction backup directories left under the backups root.
    pub remaining: usize,
}

/// Directories under the backups root that are not transactions and must
/// never be pruned: `original/` holds the pristine EXE baseline (spec §8.5
/// step 3) and `game-files/` holds the overwritten game-file backups an
/// uninstall restores (spec §9.12 step 3). Compared case-insensitively because
/// Windows paths are.
const PROTECTED_BACKUP_DIRS: [&str; 2] = ["original", "game-files"];

/// Smallest retention limit a prune honors.
///
/// The settings UI enforces 5, but the command is a separate entry point: a
/// limit below 1 would otherwise delete every transaction backup, including
/// the one just written by the mutation that triggered the pass.
const BACKUP_LIMIT_FLOOR: u32 = 1;

/// Gather the transaction backup directories of one backups root.
///
/// Every immediate subdirectory except [`PROTECTED_BACKUP_DIRS`] is a
/// candidate. An entry whose metadata cannot be read is skipped: without a
/// modification time it cannot be ordered, and deleting it blind could discard
/// the newest backup.
fn collect_backup_candidates(backups: &Path) -> Vec<(PathBuf, SystemTime)> {
    let entries = match fs::read_dir(backups) {
        Ok(entries) => entries,
        // Callers check `is_dir`; a racing removal just leaves nothing to do.
        Err(_) => return Vec::new(),
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if PROTECTED_BACKUP_DIRS
            .iter()
            .any(|protected| name.eq_ignore_ascii_case(protected))
        {
            continue;
        }
        let path = entry.path();
        // `symlink_metadata` never follows a link: a symlinked directory is
        // not a transaction backup and must not be deleted through.
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !metadata.is_dir() {
            continue;
        }
        if let Ok(modified) = metadata.modified() {
            candidates.push((path, modified));
        }
    }
    candidates
}

/// Remove the oldest `candidates` so at most `limit` remain.
///
/// Directory modification time is the only usable recency signal: transaction
/// ids embed a random hash and do not sort chronologically. Ties break on the
/// path so a pass is repeatable. A failed removal does not abort the pass; the
/// path is collected in the second list instead and still counts as remaining.
fn prune_oldest(candidates: &[(PathBuf, SystemTime)], limit: usize) -> (Vec<String>, Vec<String>) {
    let mut ordered: Vec<&(PathBuf, SystemTime)> = candidates.iter().collect();
    ordered.sort_by(|(first_path, first_time), (second_path, second_time)| {
        first_time
            .cmp(second_time)
            .then_with(|| first_path.cmp(second_path))
    });

    let excess = ordered.len().saturating_sub(limit);
    let mut pruned = Vec::new();
    let mut failed = Vec::new();
    for (path, _) in ordered.into_iter().take(excess) {
        match fs::remove_dir_all(path) {
            Ok(()) => pruned.push(path.display().to_string()),
            Err(_) => failed.push(path.display().to_string()),
        }
    }
    (pruned, failed)
}

/// Enforce the transaction backup retention limit of one game directory
/// (TASK #2).
///
/// Unlike [`backups_dir`], a missing backups root is not an error: it is
/// created by the first mutation, so an unconfigured directory simply has
/// nothing to prune.
fn prune_backups(game_dir: &str, limit: u32) -> Result<PruneReport, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    let backups = game_dir.join(BACKUPS_REL);
    if !backups.is_dir() {
        return Ok(PruneReport {
            pruned: Vec::new(),
            failed: Vec::new(),
            remaining: 0,
        });
    }

    let candidates = collect_backup_candidates(&backups);
    let effective_limit = usize::try_from(limit.max(BACKUP_LIMIT_FLOOR)).unwrap_or(usize::MAX);
    let (pruned, failed) = prune_oldest(&candidates, effective_limit);
    Ok(PruneReport {
        remaining: candidates.len() - pruned.len(),
        pruned,
        failed,
    })
}

/// Prune old transaction backup directories (TASK #2).
///
/// Runs after a mutation commits and is best-effort: per-directory failures
/// are reported in [`PruneReport::failed`] instead of failing the command, and
/// a limit below 1 is clamped to 1 so retention can never wipe every backup.
///
/// `async` on purpose: the prune walks and deletes backup trees on disk; see
/// [`rext_scan`] for why such work must run on the blocking pool instead of
/// the IPC thread.
#[tauri::command]
pub async fn rext_prune_backups(
    game_dir: String,
    limit: u32,
) -> Result<PruneReport, SerializedError> {
    tauri::async_runtime::spawn_blocking(move || prune_backups(&game_dir, limit))
        .await
        .map_err(|error| {
            SerializedError::new(
                "installer.thread_join_failed",
                "§9.12",
                format!("prune worker failed: {error}"),
            )
        })?
}

/// Install one `.rextpkg` sub-plugin, optionally enabling it after the install
/// transaction committed (spec §9.8).
#[tauri::command]
pub async fn rext_install(
    app: AppHandle,
    game_dir: String,
    package_path: String,
    enable: bool,
) -> Result<InstallView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        install_rext(game_dir, Path::new(&package_path), enable, game_running)
    })
}

/// Detect the manifest `kind` of one `.rextpkg` (spec §3) so the file dialog
/// can route core packages to the dedicated core lifecycle command (§9.4)
/// instead of failing with `installer.package_not_plugin`.
///
/// `async` on purpose: validation reads and hashes the whole payload (tens of
/// MB for real plugins); see [`rext_scan`] for why that must not run on the
/// UI thread.
#[tauri::command]
pub async fn rext_package_kind(package_path: String) -> Result<String, SerializedError> {
    package_kind_blocking(package_path)
}

/// Blocking body of [`rext_package_kind`], shared with the tests.
fn package_kind_blocking(package_path: String) -> Result<String, SerializedError> {
    validate_package(Path::new(&package_path))
        .map(|package| package.manifest.kind.as_str().to_string())
        .map_err(SerializedError::from)
}

/// Largest preview image the UI accepts as a thumbnail. A larger manifest
/// `preview` is skipped instead of being base64-inflated into the webview.
const PREVIEW_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Largest `manifest.yaml` the preview pre-scan reads. A larger manifest
/// falls through to full validation, which owns its own limits.
const PREVIEW_MANIFEST_MAX_BYTES: u64 = 1024 * 1024;

/// Declared uncompressed size of the manifest preview entry (spec §3.2).
///
/// Returns `None` when the archive cannot be inspected cheaply; full package
/// validation then decides. Avoids extracting a preview before the size cap
/// is known.
fn declared_preview_size(package_path: &Path) -> Option<u64> {
    let file = File::open(package_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut manifest_bytes = Vec::new();
    {
        let mut manifest_entry = archive.by_name("manifest.yaml").ok()?;
        if manifest_entry.size() > PREVIEW_MANIFEST_MAX_BYTES {
            return None;
        }
        manifest_entry.read_to_end(&mut manifest_bytes).ok()?;
    }
    let preview = parse_manifest_bytes(&manifest_bytes).ok()?.preview?;

    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).ok()?;
        if !entry.is_dir() && entry.name().eq_ignore_ascii_case(&preview) {
            return Some(entry.size());
        }
    }
    None
}

/// MIME type of the declared preview file, derived from its extension
/// (spec §3.2). Unknown extensions fall back to PNG.
fn preview_mime(file_name: &str) -> &'static str {
    let extension = Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        "image/jpeg"
    } else if extension.eq_ignore_ascii_case("webp") {
        "image/webp"
    } else if extension.eq_ignore_ascii_case("gif") {
        "image/gif"
    } else if extension.eq_ignore_ascii_case("svg") {
        "image/svg+xml"
    } else if extension.eq_ignore_ascii_case("bmp") {
        "image/bmp"
    } else {
        "image/png"
    }
}

/// Encode the optional preview image of a validated package as a data URL
/// (spec §3.2). `None` when the manifest declares no preview.
fn preview_data_url(package: &ValidatedPackage) -> Option<String> {
    use base64::Engine;

    let bytes = package.preview.as_deref()?;
    let file_name = package.manifest.preview.as_deref()?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{encoded}", preview_mime(file_name)))
}

/// Load the optional manifest `preview` image of one `.rextpkg` as a data URL
/// (spec §3.2). Fail-soft: a package without a preview, or one whose declared
/// preview file is missing, yields `Ok(None)` instead of an error — the row
/// simply shows no thumbnail.
/// `async` on purpose: one row render triggers full package validation
/// (hundreds of MB in aggregate across rows); see [`rext_scan`].
#[tauri::command]
pub async fn rext_package_preview(package_path: String) -> Result<Option<String>, SerializedError> {
    let preview =
        tauri::async_runtime::spawn_blocking(move || package_preview_blocking(package_path))
            .await
            .map_err(|error| {
                SerializedError::new(
                    "installer.thread_join_failed",
                    "§3.2",
                    format!("preview worker failed: {error}"),
                )
            })??;
    Ok(preview)
}

/// Blocking body of [`rext_package_preview`], shared with the tests.
fn package_preview_blocking(package_path: String) -> Result<Option<String>, PackageError> {
    let path = Path::new(&package_path);
    if declared_preview_size(path).is_some_and(|size| size > PREVIEW_MAX_BYTES) {
        return Ok(None);
    }

    match validate_package(path) {
        Ok(package) => {
            // A zip entry can lie about its uncompressed size; the bytes
            // read are the last word.
            if package
                .preview
                .as_ref()
                .is_some_and(|bytes| bytes.len() as u64 > PREVIEW_MAX_BYTES)
            {
                return Ok(None);
            }
            Ok(preview_data_url(&package))
        }
        Err(PackageError::PreviewMissing { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Enable one installed sub-plugin (spec §9.9).
#[tauri::command]
pub async fn rext_enable(
    app: AppHandle,
    game_dir: String,
    name: String,
) -> Result<EnableReportView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        enable_rext(game_dir, &name, game_running)
    })
}

/// Disable one sub-plugin, optionally cascading to enabled dependents
/// (spec §9.10).
#[tauri::command]
pub async fn rext_disable(
    app: AppHandle,
    game_dir: String,
    name: String,
    cascade: bool,
) -> Result<DisableReportView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        disable_rext(game_dir, &name, cascade, game_running)
    })
}

/// Uninstall one sub-plugin, optionally removing its user configuration and
/// cascading to enabled dependents (spec §9.12).
#[tauri::command]
pub async fn rext_uninstall(
    app: AppHandle,
    game_dir: String,
    name: String,
    remove_config: bool,
    // Absent in older frontend calls; treated as `false` (plain uninstall).
    force: Option<bool>,
) -> Result<UninstallReportView, SerializedError> {
    let force = force.unwrap_or(false);
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        uninstall_rext(game_dir, &name, remove_config, force, game_running)
    })
}

/// Install RExtCore from a `kind: core` package (spec §9.4).
#[tauri::command]
pub async fn rext_install_core(
    app: AppHandle,
    game_dir: String,
    package_path: String,
) -> Result<CoreInstallView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        install_core_rext(game_dir, Path::new(&package_path), game_running)
    })
}

/// Enable RExtCore by re-applying the patch (spec §9.5).
#[tauri::command]
pub async fn rext_enable_core(
    app: AppHandle,
    game_dir: String,
) -> Result<CoreToggleView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        enable_core_rext(game_dir, game_running)
    })
}

/// Disable RExtCore by restoring the pristine EXE (spec §9.5).
#[tauri::command]
pub async fn rext_disable_core(
    app: AppHandle,
    game_dir: String,
) -> Result<CoreToggleView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        disable_core_rext(game_dir, game_running)
    })
}

/// Uninstall RExtCore, optionally removing user configuration (spec §9.7).
#[tauri::command]
pub async fn rext_uninstall_core(
    app: AppHandle,
    game_dir: String,
    remove_config: bool,
) -> Result<CoreUninstallView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        uninstall_core_rext(game_dir, remove_config, game_running)
    })
}

/// Update RExtCore with a same-baseline `kind: core` package (spec §9.6).
#[tauri::command]
pub async fn rext_update_core(
    app: AppHandle,
    game_dir: String,
    package_path: String,
) -> Result<CoreUpdateView, SerializedError> {
    run_mutation(app_progress(&app), &game_dir, |game_dir, game_running| {
        update_core_rext(game_dir, Path::new(&package_path), game_running)
    })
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

impl From<PackReport> for PackReportView {
    fn from(report: PackReport) -> Self {
        Self {
            entries: report.entries,
            total_uncompressed_bytes: report.total_uncompressed_bytes,
            archive_sha256: report.archive_sha256,
            output_path: report.output_path,
        }
    }
}

/// Pack a plugin project directory into a deterministic `.rextpkg` archive
/// (spec §9.14). Never touches the game directory, so the game-running lock
/// does not apply.
#[tauri::command]
pub fn rext_pack(
    source_dir: String,
    output_path: String,
) -> Result<PackReportView, SerializedError> {
    pack_plugin(Path::new(&source_dir), Path::new(&output_path))
        .map(PackReportView::from)
        .map_err(SerializedError::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rext::pe::tests::managed_exe_fixture;
    use crate::rext::state::{read_plugins_yaml, write_plugins_yaml};
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Write;
    use tempfile::TempDir;

    const SHA_EXE: &str = "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec";
    const DLL: &[u8] = b"MZ\x90\x00 synthetic command layer payload";
    const CONFIG: &[u8] = b"# default config\nkey: default\n";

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
        use sha2::{Digest, Sha256};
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

    fn core_manifest(version: &str, compat: &str) -> String {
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
             \x20   originalExeSha256: {SHA_EXE}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn install_core(game: &Path) {
        let core = game.join("RExtPlugins/RExtCore");
        write(
            &core.join("manifest.yaml"),
            core_manifest("1.2.2", "1.0.0").as_bytes(),
        );
        write(&core.join("RExtCore.dll"), b"MZ-core");
        // A managed game EXE: without one the core derives `broken`
        // (spec §8.5).
        write(&game.join("rwr_game.exe"), &managed_exe_fixture());
    }

    /// Installed core whose declared game build is the EXE on disk, so the
    /// core reads as `disabled` (pristine build, no backup required).
    fn install_disabled_core(game: &Path) {
        let exe = managed_exe_fixture();
        let exe_sha = sha_hex(&exe);
        let sha = sha_hex(b"MZ-core");
        let manifest = format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: 1.2.2\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {exe_sha}\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             \x20   rwr_game.exe:\n\
             \x20     patchedSectionFingerprint: null\n\
             \x20     writes: []\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        );
        let core = game.join("RExtPlugins/RExtCore");
        write(&core.join("manifest.yaml"), manifest.as_bytes());
        write(&core.join("RExtCore.dll"), b"MZ-core");
        write(&game.join("rwr_game.exe"), &exe);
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
        let dir = plugin_dir(game, name);
        write(
            &dir.join("manifest.yaml"),
            installed_plugin_manifest(name, version, dependencies).as_bytes(),
        );
        write(&dir.join(format!("{name}.dll")), b"MZ");
    }

    struct PackageSpec {
        name: String,
        version: String,
        dll: Vec<u8>,
        config: Option<(String, Vec<u8>)>,
        preview: Option<(String, Vec<u8>)>,
        dependencies: Vec<(String, String)>,
    }

    impl PackageSpec {
        fn plugin(name: &str, version: &str) -> Self {
            Self {
                name: name.to_string(),
                version: version.to_string(),
                dll: DLL.to_vec(),
                config: None,
                preview: None,
                dependencies: Vec::new(),
            }
        }

        fn dependency(mut self, name: &str, range: &str) -> Self {
            self.dependencies
                .push((name.to_string(), range.to_string()));
            self
        }

        fn with_config(mut self, file: &str, bytes: &[u8]) -> Self {
            self.config = Some((file.to_string(), bytes.to_vec()));
            self
        }

        fn with_preview(mut self, file: &str, bytes: &[u8]) -> Self {
            self.preview = Some((file.to_string(), bytes.to_vec()));
            self
        }

        fn manifest_yaml(&self) -> String {
            let dll_sha = sha_hex(&self.dll);
            let name = &self.name;
            let mut text = format!(
                "schemaVersion: 1\n\
                 kind: plugin\n\
                 name: {name}\n\
                 version: {version}\n\
                 rextcoreCompatVersion: 1.0.0\n\
                 entryDll: {name}.dll\n\
                 originalInfo:\n\
                 \x20 rwr_game.exe:\n\
                 \x20   originalExeSha256: {SHA_EXE}\n\
                 files:\n\
                 \x20 plugin:\n\
                 \x20 - path: payload/plugin/{name}.dll\n\
                 \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
                 \x20   sha256: {dll_sha}\n",
                version = self.version,
            );
            match &self.config {
                Some((file, bytes)) => text.push_str(&format!(
                    "  config:\n\
                     \x20 - path: payload/config/{file}\n\
                     \x20   target: RExtPlugins/Configs/{name}/{file}\n\
                     \x20   sha256: {sha}\n\
                     \x20 gameFiles: []\n",
                    sha = sha_hex(bytes),
                )),
                None => text.push_str("  gameFiles: []\n  config: []\n"),
            }
            if !self.dependencies.is_empty() {
                text.push_str("dependencies:\n");
                for (name, range) in &self.dependencies {
                    text.push_str(&format!("  {name}: '{range}'\n"));
                }
            }
            if let Some((file, _)) = &self.preview {
                text.push_str(&format!("preview: {file}\n"));
            }
            text
        }

        fn zip_entries(&self) -> Vec<(String, Vec<u8>)> {
            let mut entries = vec![
                (
                    "manifest.yaml".to_string(),
                    self.manifest_yaml().into_bytes(),
                ),
                (
                    format!("payload/plugin/{}.dll", self.name),
                    self.dll.clone(),
                ),
            ];
            if let Some((file, bytes)) = &self.config {
                entries.push((format!("payload/config/{file}"), bytes.clone()));
            }
            if let Some((file, bytes)) = &self.preview {
                entries.push((file.clone(), bytes.clone()));
            }
            entries
        }
    }

    /// Build an in-memory `.rextpkg` archive, so preview extraction tests do
    /// not need a package on disk.
    fn zip_bytes(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut buffer = std::io::Cursor::new(Vec::new());
        let mut zip = zip::ZipWriter::new(&mut buffer);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, bytes) in entries {
            zip.start_file(name, options).expect("zip entry");
            zip.write_all(bytes).expect("write zip entry");
        }
        zip.finish().expect("finish zip");
        buffer.into_inner()
    }

    fn write_package(path: &Path, spec: &PackageSpec) {
        write(path, &zip_bytes(&spec.zip_entries()));
    }

    fn package_path(sandbox: &Path, spec: &PackageSpec) -> PathBuf {
        let path = sandbox.join(format!("{}-{}.rextpkg", spec.name, spec.version));
        write_package(&path, spec);
        path
    }

    /// Minimal valid `kind: core` Workshop package (spec §6.3).
    fn write_core_package(path: &Path) {
        let dll = b"MZ-core-package";
        let manifest = format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: 2.0.0\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {sha_exe}\n\
             \x20   gameVersionLabel: 1.98.1\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             \x20   rwr_game.exe:\n\
             \x20     patchedSectionFingerprint: null\n\
             \x20     writes:\n\
             \x20     - foa: 4096\n\
             \x20       bytes: aw==\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n",
            sha_exe = SHA_EXE,
            sha = sha_hex(dll),
        );
        let file = fs::File::create(path).expect("create core package");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("manifest.yaml", options).expect("zip entry");
        zip.write_all(manifest.as_bytes()).expect("write manifest");
        zip.start_file("payload/plugin/RExtCore.dll", options)
            .expect("zip entry");
        zip.write_all(dll).expect("write dll");
        zip.finish().expect("finish zip");
    }

    fn plugin_dir(game: &Path, name: &str) -> PathBuf {
        game.join(format!("RExtPlugins/SubPlugins/{name}"))
    }

    fn config_dir(game: &Path, name: &str) -> PathBuf {
        game.join(format!("RExtPlugins/Configs/{name}"))
    }

    fn defaults_dir(game: &Path, name: &str) -> PathBuf {
        game.join(format!("RExtPlugins/.rext-manager/defaults/{name}"))
    }

    fn plugins_yaml_path(game: &Path) -> PathBuf {
        game.join("RExtPlugins/plugins.yaml")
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

    /// Full game-directory snapshot (paths plus file hashes), including the
    /// manager directory so the lock test detects any side effect.
    fn snapshot(root: &Path) -> BTreeMap<String, Option<String>> {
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
        walk(root, root, &mut entries);
        entries
    }

    /// Test-only override for the real `tasklist` probe. The lock serializes
    /// tests that flip the switch; `Drop` always restores "not running".
    struct GameRunningGuard {
        _lock: MutexGuard<'static, ()>,
    }

    impl GameRunningGuard {
        fn enter(running: bool) -> Self {
            let lock = TEST_GAME_STATE_LOCK
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            TEST_GAME_RUNNING.store(running, Ordering::SeqCst);
            Self { _lock: lock }
        }
    }

    impl Drop for GameRunningGuard {
        fn drop(&mut self) {
            TEST_GAME_RUNNING.store(false, Ordering::SeqCst);
        }
    }

    /// Serializes tests that drive the shared [`GAME_PROBE_CACHE`].
    static GAME_PROBE_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

    /// Run `body` against an empty probe cache.
    fn with_empty_probe_cache<R>(body: impl FnOnce() -> R) -> R {
        let _lock = GAME_PROBE_CACHE_TEST_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        *game_probe_cache() = None;
        body()
    }

    fn assert_view_round_trip<T>(view: &T, keys: &[&str])
    where
        T: Serialize + serde::de::DeserializeOwned + std::fmt::Debug + PartialEq,
    {
        let json = serde_json::to_value(view).expect("serialize view");
        for key in keys {
            assert!(json.get(*key).is_some(), "missing camelCase key {key}");
        }
        let parsed: T = serde_json::from_value(json).expect("deserialize view");
        assert_eq!(&parsed, view);
    }

    #[cfg(target_os = "windows")]
    fn long_running_command() -> Command {
        let mut command = Command::new("ping");
        command.args(["-n", "30", "127.0.0.1"]);
        command
    }

    #[cfg(not(target_os = "windows"))]
    fn long_running_command() -> Command {
        let mut command = Command::new("sh");
        command.args(["-c", "sleep 30"]);
        command
    }

    #[test]
    fn rext_game_running_blocks_every_mutation_without_side_effects() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");
        let package = package_path(dir.path(), &PackageSpec::plugin("Gamma", "1.0.0"));
        let before = snapshot(&game);

        let attempts: Vec<(&str, Result<(), SerializedError>)> = vec![
            (
                "install",
                install_rext(&game, &package, false, true).map(|_| ()),
            ),
            (
                "install and enable",
                install_rext(&game, &package, true, true).map(|_| ()),
            ),
            ("enable", enable_rext(&game, "Beta", true).map(|_| ())),
            (
                "disable",
                disable_rext(&game, "Alpha", false, true).map(|_| ()),
            ),
            (
                "cascade disable",
                disable_rext(&game, "Alpha", true, true).map(|_| ()),
            ),
            (
                "uninstall",
                uninstall_rext(&game, "Beta", false, false, true).map(|_| ()),
            ),
        ];

        for (label, attempt) in attempts {
            let error = attempt.expect_err(&format!("{label} must be blocked"));
            assert_eq!(error.code, "rext.game_running", "{label}");
            assert_eq!(error.spec_ref, "§9.2", "{label}");
            assert_eq!(snapshot(&game), before, "{label} changed the game tree");
        }
    }

    #[test]
    fn rext_install_installs_without_enabling() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let package = package_path(
            dir.path(),
            &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
        );

        let result = install_rext(&game, &package, false, false).expect("install");

        assert_eq!(result.install.name, "Alpha");
        assert_eq!(result.install.version, "1.0.0");
        assert_eq!(result.install.status, "installed");
        assert!(result.enable.is_none());
        assert_file(&plugin_dir(&game, "Alpha").join("Alpha.dll"), DLL);
        assert_file(&config_dir(&game, "Alpha").join("alpha.yaml"), CONFIG);
        assert_eq!(
            result.install.config_installed,
            vec!["RExtPlugins/Configs/Alpha/alpha.yaml".to_string()]
        );
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            Vec::<String>::new()
        );
        assert!(
            crate::rext::installer::manager_dir(&game).is_dir(),
            "management root must be <game>/RExtPlugins/.rext-manager"
        );

        let json = serde_json::to_value(&result).expect("serialize install view");
        assert!(json["install"].get("installedDir").is_some());
        assert!(json["install"].get("configInstalled").is_some());
        assert!(json.get("enable").is_none(), "enable step omitted");
        let round_trip: InstallView =
            serde_json::from_value(json).expect("deserialize install view");
        assert_eq!(round_trip, result);
    }

    #[test]
    fn rext_install_and_enable_adds_plugin_to_plugins_yaml() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

        let result = install_rext(&game, &package, true, false).expect("install and enable");

        let enable = result.enable.as_ref().expect("enable step");
        assert!(result.enable_error.is_none());
        assert_eq!(result.install.name, "Alpha");
        assert_eq!(enable.name, "Alpha");
        assert_eq!(enable.status, "enabled");
        assert_eq!(enable.enabled, vec!["Alpha".to_string()]);
        assert!(enable.changed);
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            vec!["Alpha".to_string()]
        );

        let json = serde_json::to_value(&result).expect("serialize install view");
        assert!(json["install"].get("installedDir").is_some());
        assert!(json["enable"].get("changed").is_some());
        let round_trip: InstallView =
            serde_json::from_value(json).expect("deserialize install view");
        assert_eq!(round_trip, result);
    }

    // TC-IE-003 (command layer): a failing enable step keeps the install and
    // crosses the boundary as a structured `enableError` instead of an error.
    #[test]
    fn rext_install_and_enable_reports_partial_success_in_view() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Base", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Mid",
            "1.0.0",
            &[("Base".to_string(), ">=1.0.0".to_string())],
        );
        fs::remove_file(plugin_dir(&game, "Base").join("Base.dll")).expect("break Base");
        let package = package_path(
            dir.path(),
            &PackageSpec::plugin("Top", "1.0.0").dependency("Mid", ">=1.0.0"),
        );

        let result = install_rext(&game, &package, true, false).expect("install succeeds");

        assert_eq!(result.install.name, "Top");
        assert_eq!(result.install.status, "installed");
        assert!(result.enable.is_none(), "the target must not be enabled");
        let error = result
            .enable_error
            .as_ref()
            .expect("structured enable failure");
        assert_eq!(error.code, "installer.dependency_unreadable");
        assert_eq!(error.spec_ref, "§9.8");
        assert!(!error.message.is_empty());
        assert!(
            read_plugins_yaml(&plugins_yaml_path(&game))
                .expect("plugins.yaml")
                .is_empty(),
            "the target stays out of plugins.yaml when the enable step fails"
        );

        let json = serde_json::to_value(&result).expect("serialize install view");
        assert!(json.get("enable").is_none(), "enable step omitted");
        assert_eq!(
            json["enableError"]["code"],
            "installer.dependency_unreadable"
        );
        assert!(json["enableError"]["message"].as_str().is_some());
        let round_trip: InstallView =
            serde_json::from_value(json).expect("deserialize install view");
        assert_eq!(round_trip, result);
    }

    #[test]
    fn rext_enable_appends_to_existing_plugins_yaml() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()])
            .expect("plugins.yaml");

        let result = enable_rext(&game, "Beta", false).expect("enable");

        assert_eq!(result.name, "Beta");
        assert_eq!(result.status, "enabled");
        assert_eq!(
            result.enabled,
            vec!["Alpha".to_string(), "Beta".to_string()]
        );
        assert!(result.changed);
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            vec!["Alpha".to_string(), "Beta".to_string()]
        );

        let view = scan_rext(&game, &[], &[]).expect("scan");
        let alpha = view
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Alpha")
            .expect("Alpha");
        let beta = view
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Beta")
            .expect("Beta");
        assert_eq!(alpha.order, Some(1));
        assert_eq!(beta.order, Some(2));
        assert_view_round_trip(&result, &["name", "status", "enabled", "changed"]);
    }

    #[test]
    fn rext_enable_is_idempotent_for_enabled_plugin() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()])
            .expect("plugins.yaml");
        let yaml = fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml");
        let before = snapshot(&game);

        let result = enable_rext(&game, "alpha", false).expect("idempotent enable");

        assert_eq!(result.name, "Alpha");
        assert_eq!(result.status, "enabled");
        assert_eq!(result.enabled, vec!["Alpha".to_string()]);
        assert!(!result.changed);
        assert_eq!(
            fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml"),
            yaml
        );
        assert_eq!(snapshot(&game), before, "idempotent enable wrote files");
    }

    #[test]
    fn rext_disable_is_idempotent_for_disabled_plugin() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write_plugins_yaml(&plugins_yaml_path(&game), &["Beta".to_string()]).expect("plugins.yaml");
        let yaml = fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml");
        let before = snapshot(&game);

        for cascade in [false, true] {
            let result = disable_rext(&game, "Alpha", cascade, false).expect("idempotent disable");

            assert_eq!(result.name, "Alpha");
            assert_eq!(result.status, "installed");
            assert_eq!(result.enabled, vec!["Beta".to_string()]);
            assert!(result.cascaded.is_empty());
            assert!(result.removed.is_empty());
            assert!(!result.changed);
            assert_eq!(
                fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml"),
                yaml
            );
            assert_eq!(snapshot(&game), before, "idempotent disable wrote files");
        }
    }

    #[test]
    fn rext_disable_removes_only_the_requested_plugin() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let result = disable_rext(&game, "Alpha", false, false).expect("disable");

        assert_eq!(result.name, "Alpha");
        assert_eq!(result.status, "installed");
        assert_eq!(result.enabled, vec!["Beta".to_string()]);
        assert!(result.cascaded.is_empty());
        assert_eq!(result.removed, vec!["Alpha".to_string()]);
        assert!(result.changed);
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            vec!["Beta".to_string()]
        );
        assert!(plugin_dir(&game, "Alpha").is_dir(), "code must be kept");
        assert_view_round_trip(
            &result,
            &[
                "name", "status", "enabled", "cascaded", "removed", "changed",
            ],
        );
    }

    #[test]
    fn rext_disable_cascades_to_enabled_dependents() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let result = disable_rext(&game, "Alpha", true, false).expect("cascade disable");

        assert_eq!(result.enabled, Vec::<String>::new());
        assert_eq!(result.cascaded, vec!["Beta".to_string()]);
        assert_eq!(
            result.removed,
            vec!["Beta".to_string(), "Alpha".to_string()]
        );
        assert!(result.changed);
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            Vec::<String>::new()
        );
        assert_view_round_trip(
            &result,
            &[
                "name", "status", "enabled", "cascaded", "removed", "changed",
            ],
        );
    }

    #[test]
    fn rext_uninstall_keeps_user_config_by_default() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let package = package_path(
            dir.path(),
            &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
        );
        install_rext(&game, &package, false, false).expect("install");

        let result = uninstall_rext(&game, "Alpha", false, false, false).expect("uninstall");

        assert_eq!(result.name, "Alpha");
        assert!(result.removed_config_dir.is_none());
        assert_eq!(
            result.retained_config_dir.as_deref(),
            Some(config_dir(&game, "Alpha").display().to_string().as_str())
        );
        assert_absent(&plugin_dir(&game, "Alpha"));
        assert_absent(&defaults_dir(&game, "Alpha"));
        assert!(result.removed_defaults_dir.is_some());
        assert_file(&config_dir(&game, "Alpha").join("alpha.yaml"), CONFIG);

        let json = serde_json::to_value(&result).expect("serialize uninstall view");
        assert!(json.get("removedPluginDir").is_some());
        assert!(json.get("retainedConfigDir").is_some());
        assert!(json.get("removedConfigDir").is_none());
        let round_trip: UninstallReportView =
            serde_json::from_value(json).expect("deserialize uninstall view");
        assert_eq!(round_trip, result);
    }

    #[test]
    fn rext_uninstall_removes_config_on_request() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let package = package_path(
            dir.path(),
            &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
        );
        install_rext(&game, &package, false, false).expect("install");

        let result = uninstall_rext(&game, "Alpha", true, false, false).expect("uninstall");

        assert_eq!(
            result.removed_config_dir.as_deref(),
            Some(config_dir(&game, "Alpha").display().to_string().as_str())
        );
        assert!(result.retained_config_dir.is_none());
        assert_absent(&plugin_dir(&game, "Alpha"));
        assert_absent(&config_dir(&game, "Alpha"));

        assert_view_round_trip(
            &result,
            &["name", "removedPluginDir", "removedConfigDir", "txid"],
        );
    }

    // TC-UN-008 (command layer): `force = true` cascades the enabled
    // dependents through the command view.
    #[test]
    fn rext_uninstall_force_cascades_enabled_dependents() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let error = uninstall_rext(&game, "Alpha", false, false, false)
            .expect_err("enabled dependent blocks the uninstall");
        assert_eq!(error.code, "installer.dependents_enabled");

        let result = uninstall_rext(&game, "Alpha", false, true, false).expect("forced cascade");
        assert_eq!(result.name, "Alpha");
        assert_eq!(result.cascaded, vec!["Beta".to_string()]);
        assert_absent(&plugin_dir(&game, "Alpha"));
        assert_absent(&plugin_dir(&game, "Beta"));
        assert!(read_plugins_yaml(&plugins_yaml_path(&game))
            .expect("plugins.yaml")
            .is_empty());
        assert_view_round_trip(&result, &["name", "cascaded", "removedPluginDir", "txid"]);
    }

    #[test]
    fn rext_errors_are_serialized_with_code_and_camel_case_spec_ref() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let error = enable_rext(&game, "Alpha", true).expect_err("game running");
        let value = serde_json::to_value(&error).expect("serialize error");
        let object = value.as_object().expect("error object");
        assert_eq!(
            object.get("code").and_then(|value| value.as_str()),
            Some("rext.game_running")
        );
        assert_eq!(
            object.get("specRef").and_then(|value| value.as_str()),
            Some("§9.2")
        );
        assert!(object
            .get("message")
            .and_then(|value| value.as_str())
            .is_some_and(|message| !message.is_empty()));
        assert!(!object.contains_key("spec_ref"), "camelCase keys only");
        assert!(
            !object.contains_key("details"),
            "the lock error carries no payload"
        );
        let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize error");
        assert_eq!(round_trip, error);

        // Dependency blockers carry structured details for the UI; the message
        // must not leak Rust enum names or source chains.
        let error = disable_rext(&game, "Alpha", false, false).expect_err("required by Beta");
        assert_eq!(error.code, "installer.required_by_enabled");
        assert_eq!(error.spec_ref, "§9.10");
        assert!(!error.message.contains("RequiredByEnabled"));
        let value = serde_json::to_value(&error).expect("serialize details");
        assert_eq!(value["details"]["name"], "Alpha");
        assert_eq!(value["details"]["dependents"][0], "Beta");
        let round_trip: SerializedError =
            serde_json::from_value(value).expect("deserialize details");
        assert_eq!(round_trip, error);

        let no_core = game_sandbox();
        let package = package_path(dir.path(), &PackageSpec::plugin("Gamma", "1.0.0"));
        let error =
            install_rext(no_core.1.as_path(), &package, false, false).expect_err("missing core");
        assert_eq!(error.code, "installer.core_not_installed");
        assert_eq!(error.spec_ref, "§9.8");
        assert!(!error.message.contains("CoreNotInstalled"));
        let value = serde_json::to_value(&error).expect("serialize installer error");
        assert_eq!(
            value.get("specRef").and_then(|value| value.as_str()),
            Some("§9.8")
        );
    }

    #[test]
    fn rext_missing_game_dir_returns_structured_errors() {
        let dir = sandbox();
        let missing = dir.path().join("missing-game");
        let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

        let error = scan_rext(&missing, &[], &[]).expect_err("scan must fail");
        assert_eq!(error.code, "scanner.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");

        let attempts = [
            install_rext(&missing, &package, false, false).map(|_| ()),
            enable_rext(&missing, "Alpha", false).map(|_| ()),
            disable_rext(&missing, "Alpha", false, false).map(|_| ()),
            uninstall_rext(&missing, "Alpha", false, false, false).map(|_| ()),
        ];
        for attempt in attempts {
            let error = attempt.expect_err("missing game dir must fail");
            assert_eq!(error.code, "state.game_dir_missing");
            assert_eq!(error.spec_ref, "§9.2");
            assert!(error.message.contains("missing-game"));
        }

        let empty = Path::new("");
        let error = scan_rext(empty, &[], &[]).expect_err("empty scan path");
        assert_eq!(error.code, "scanner.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");
        assert_eq!(error.message, "game directory is not configured");
        let error = install_rext(empty, &package, false, false).expect_err("empty install path");
        assert_eq!(error.code, "state.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");
        assert_eq!(error.message, "game directory is not configured");
        let error = enable_rext(empty, "Alpha", false).expect_err("empty enable path");
        assert_eq!(error.code, "state.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");
        assert_eq!(error.message, "game directory is not configured");

        // Guard order: an unconfigured directory wins over the running lock.
        let error = enable_rext(empty, "Alpha", true).expect_err("guard order");
        assert_eq!(error.code, "state.game_dir_missing");

        let whitespace = Path::new("   ");
        let error = scan_rext(whitespace, &[], &[]).expect_err("whitespace scan path");
        assert_eq!(error.code, "scanner.game_dir_missing");

        let relative = Path::new("relative/game");
        let error = scan_rext(relative, &[], &[]).expect_err("relative scan path");
        assert_eq!(error.code, "rext.game_dir_invalid");
        assert_eq!(error.spec_ref, "§9.2");
        let error =
            install_rext(relative, &package, false, false).expect_err("relative install path");
        assert_eq!(error.code, "rext.game_dir_invalid");
        assert_eq!(error.spec_ref, "§9.2");

        #[cfg(target_os = "windows")]
        assert!(
            ensure_game_dir_configured(Path::new(r"\\server\share\game"), "state.game_dir_missing")
                .is_ok(),
            "UNC paths must be accepted"
        );
    }

    #[test]
    fn rext_scan_merges_installed_and_workshop_views() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()])
            .expect("plugins.yaml");

        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("Alpha-1.1.0.rextpkg"),
            &PackageSpec::plugin("Alpha", "1.1.0"),
        );
        write(&workshop.join("Broken.rextpkg"), b"not a zip archive");

        let view = scan_rext(&game, std::slice::from_ref(&workshop), &[]).expect("scan");

        let core = view.core.as_ref().expect("core view");
        // The fixture game EXE is a managed modification (spec §8.5).
        assert_eq!(core.status, "active");
        assert_eq!(core.name.as_deref(), Some("RExtCore"));
        assert_eq!(core.version.as_deref(), Some("1.2.2"));
        assert_eq!(core.rextcore_compat_version.as_deref(), Some("1.0.0"));
        assert!(core.broken_reasons.is_empty());
        assert_eq!(view.enabled, vec!["Alpha".to_string()]);

        let alpha = view
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Alpha")
            .expect("Alpha");
        assert_eq!(alpha.status, "enabled");
        assert_eq!(alpha.order, Some(1));
        assert_eq!(alpha.version.as_deref(), Some("1.0.0"));
        let beta = view
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Beta")
            .expect("Beta");
        assert_eq!(beta.status, "installed");
        assert_eq!(beta.order, None);

        assert_eq!(view.available.len(), 1);
        let package = &view.available[0];
        assert_eq!(package.name, "Alpha");
        assert_eq!(package.version, "1.1.0");
        assert_eq!(package.rextcore_compat_version, "1.0.0");
        assert!(package.compatible);
        assert!(package.needs_update);

        assert_eq!(view.incompatible.len(), 1);
        assert_eq!(view.incompatible[0].name, "Broken.rextpkg");
        assert_eq!(view.incompatible[0].error.code, "package.zip");
        assert_eq!(view.incompatible[0].error.spec_ref, "§3.2");
        assert!(view.warnings.is_empty());

        let json = serde_json::to_value(&view).expect("serialize scan view");
        assert!(json["available"][0].get("rextcoreCompatVersion").is_some());
        assert!(json["available"][0].get("needsUpdate").is_some());
        assert!(json["plugins"][0].get("brokenReasons").is_some());
        let round_trip: ScanView = serde_json::from_value(json).expect("deserialize scan view");
        assert_eq!(round_trip, view);

        let without_workshop = scan_rext(&game, &[], &[]).expect("scan without workshop");
        assert!(without_workshop.available.is_empty());
        assert!(without_workshop.incompatible.is_empty());
        assert_eq!(without_workshop.enabled, vec!["Alpha".to_string()]);

        let empty_workshop = scan_rext(&game, &[PathBuf::from("")], &[])
            .expect("empty workshop path means not configured");
        assert!(empty_workshop.available.is_empty());
        assert!(empty_workshop.incompatible.is_empty());
    }

    /// `rext_package_kind` routes the file dialog: plugin packages report
    /// `plugin`, core packages report `core`, and a corrupt file fails with
    /// the structured package error instead of a generic message (spec §3).
    #[test]
    fn rext_package_kind_detects_core_and_plugin() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));
        let plugin_path = package_path(&workshop, &PackageSpec::plugin("Alpha", "1.0.0"));
        let core_path = workshop.join("RExtCore-2.0.0.rextpkg");

        assert_eq!(
            package_kind_blocking(plugin_path.display().to_string()).expect("plugin kind"),
            "plugin"
        );
        assert_eq!(
            package_kind_blocking(core_path.display().to_string()).expect("core kind"),
            "core"
        );
        let corrupt = workshop.join("corrupt.rextpkg");
        write(&corrupt, b"not a zip archive");
        let error =
            package_kind_blocking(corrupt.display().to_string()).expect_err("corrupt package");
        assert!(
            error.code.starts_with("package."),
            "unexpected code {}",
            error.code
        );
    }

    /// The backups entry is only offered once the directory exists; before the
    /// first core install it maps to a structured error (spec §9.12).
    #[test]
    fn backups_dir_reports_missing_directory() {
        let (_dir, game) = game_sandbox();

        let error = backups_dir(&game.to_string_lossy()).expect_err("missing backups folder");

        assert_eq!(error.code, "rext.backups_missing");
        assert_eq!(error.spec_ref, "§9.12");
    }

    #[test]
    fn backups_dir_resolves_existing_directory() {
        let (_dir, game) = game_sandbox();
        fs::create_dir_all(game.join(BACKUPS_REL)).expect("backups dir");

        let path = backups_dir(&game.to_string_lossy()).expect("existing backups folder");

        assert_eq!(path, game.join(BACKUPS_REL));
        // Regression: BACKUPS_REL embeds forward slashes and Path::join keeps
        // them; Explorer opens the user profile for such mixed-separator
        // command line arguments. The shell-facing path must be native.
        #[cfg(windows)]
        assert!(
            !path.to_string_lossy().contains('/'),
            "mixed separators leak to Explorer: {}",
            path.display()
        );
    }

    /// `native_separators` rebuilds the path from components, so embedded
    /// forward slashes become platform separators (unit-level, platform
    /// independent via the string form).
    #[test]
    fn native_separators_rebuilds_embedded_forward_slashes() {
        let mixed = if cfg!(windows) {
            std::path::PathBuf::from("C:\\game").join("RExtPlugins/.rext-manager/backups")
        } else {
            std::path::PathBuf::from("/game").join("RExtPlugins/.rext-manager/backups")
        };
        let rebuilt = native_separators(&mixed);
        let text = rebuilt.to_string_lossy();
        let separator = std::path::MAIN_SEPARATOR_STR;
        assert!(
            !text.contains('/') || separator == "/",
            "forward slash survived normalization: {text}"
        );
        assert_eq!(
            Path::new(text.as_ref()),
            mixed,
            "components must be preserved"
        );
    }

    /// Retention keeps `limit` candidates and removes the oldest first. The
    /// list is ordered by the supplied modification times, not by directory
    /// name (transaction ids are not sortable), and only `excess` entries are
    /// touched (TASK #2).
    #[test]
    fn prune_oldest_removes_oldest_candidates_and_respects_limit() {
        let dir = sandbox();
        let oldest = dir.path().join("oldest");
        let middle = dir.path().join("middle");
        let newest = dir.path().join("newest");
        for path in [&oldest, &middle, &newest] {
            fs::create_dir_all(path).expect("candidate dir");
            write(&path.join("payload.bin"), b"backup");
        }
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
        let candidates = vec![
            (newest.clone(), base + Duration::from_secs(20)),
            (oldest.clone(), base),
            (middle.clone(), base + Duration::from_secs(10)),
        ];

        let (pruned, failed) = prune_oldest(&candidates, 2);

        assert!(failed.is_empty(), "unexpected failures: {failed:?}");
        assert_eq!(pruned, vec![oldest.display().to_string()]);
        assert!(!oldest.exists(), "the oldest backup must be removed");
        assert!(middle.exists(), "the remaining limit must be honored");
        assert!(newest.exists(), "the newest backup must survive");
    }

    /// A candidate that cannot be deleted is reported and skipped; the pass
    /// still prunes the rest instead of failing as a whole (TASK #2).
    #[test]
    fn prune_oldest_skips_failed_removals_and_continues() {
        let dir = sandbox();
        let missing = dir.path().join("missing");
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        fs::create_dir_all(&old).expect("old dir");
        fs::create_dir_all(&new).expect("new dir");
        let base = SystemTime::UNIX_EPOCH + Duration::from_secs(5_000);
        let candidates = vec![
            (missing.clone(), base),
            (old.clone(), base + Duration::from_secs(1)),
            (new.clone(), base + Duration::from_secs(2)),
        ];

        let (pruned, failed) = prune_oldest(&candidates, 1);

        assert_eq!(failed, vec![missing.display().to_string()]);
        assert_eq!(pruned, vec![old.display().to_string()]);
        assert!(!old.exists(), "the next oldest must still be pruned");
        assert!(new.exists(), "the newest backup must survive");
    }

    /// `backups/original/` (pristine EXE baseline) and `backups/game-files/`
    /// (overwritten game files restored on uninstall) are never transaction
    /// candidates, and the name match is case-insensitive (TASK #2).
    #[test]
    fn prune_backups_excludes_protected_directories() {
        let (_dir, game) = game_sandbox();
        let backups = game.join(BACKUPS_REL);
        for name in ["tx-a", "tx-b", "tx-c"] {
            fs::create_dir_all(backups.join(name)).expect("transaction dir");
        }
        fs::create_dir_all(backups.join("Original")).expect("original dir");
        fs::create_dir_all(backups.join("game-files")).expect("game files dir");

        let report = prune_backups(&game.to_string_lossy(), 1).expect("prune report");

        assert!(report.failed.is_empty(), "unexpected failures: {report:?}");
        assert_eq!(report.pruned.len(), 2, "only the excess must be pruned");
        assert_eq!(report.remaining, 1);
        assert!(
            backups.join("Original").is_dir(),
            "the original baseline must never be pruned"
        );
        assert!(
            backups.join("game-files").is_dir(),
            "persistent game-file backups must never be pruned"
        );
        assert_eq!(
            fs::read_dir(&backups).expect("backups dir").count(),
            3,
            "one transaction dir plus the two protected dirs must remain"
        );
    }

    /// A limit below 1 is clamped to 1: a misconfigured value must never wipe
    /// every transaction backup, including the one just written (TASK #2).
    #[test]
    fn prune_backups_clamps_zero_limit_to_one() {
        let (_dir, game) = game_sandbox();
        let backups = game.join(BACKUPS_REL);
        for name in ["tx-a", "tx-b", "tx-c"] {
            fs::create_dir_all(backups.join(name)).expect("transaction dir");
        }

        let report = prune_backups(&game.to_string_lossy(), 0).expect("prune report");

        assert!(report.failed.is_empty(), "unexpected failures: {report:?}");
        assert_eq!(report.pruned.len(), 2, "limit 0 must behave like limit 1");
        assert_eq!(report.remaining, 1);
        assert_eq!(
            fs::read_dir(&backups).expect("backups dir").count(),
            1,
            "exactly one transaction dir must remain"
        );
    }

    /// A game directory that never ran a mutation has no backups root; the
    /// prune is a no-op instead of an error (TASK #2).
    #[test]
    fn prune_backups_reports_zero_when_backups_missing() {
        let (_dir, game) = game_sandbox();

        let report = prune_backups(&game.to_string_lossy(), 20).expect("zero report");
        assert_eq!(
            report,
            PruneReport {
                pruned: Vec::new(),
                failed: Vec::new(),
                remaining: 0,
            }
        );
    }

    /// The public Tauri command returns the same zero report through the
    /// serialization boundary (TASK #2).
    #[test]
    fn rext_prune_backups_reports_zero_when_backups_missing() {
        let (_dir, game) = game_sandbox();

        let report = tauri::async_runtime::block_on(rext_prune_backups(
            game.to_string_lossy().to_string(),
            20,
        ))
        .expect("zero report");

        assert_eq!(
            report,
            PruneReport {
                pruned: Vec::new(),
                failed: Vec::new(),
                remaining: 0,
            }
        );
        assert!(!game.join(BACKUPS_REL).exists());
    }

    /// Preview extraction from an in-memory archive: the manifest `preview`
    /// file becomes a base64 PNG data URL (spec §3.2).
    #[test]
    fn rext_package_preview_encodes_declared_thumbnail() {
        use base64::Engine;

        let spec = PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", b"PNGDATA");
        let package = crate::rext::package::validate_package_reader(std::io::Cursor::new(
            zip_bytes(&spec.zip_entries()),
        ))
        .expect("valid in-memory package");

        let data_url = preview_data_url(&package).expect("declared preview");

        let encoded = base64::engine::general_purpose::STANDARD.encode(b"PNGDATA");
        assert_eq!(data_url, format!("data:image/png;base64,{encoded}"));
        assert_eq!(preview_mime("THUMB.JPEG"), "image/jpeg");
        assert_eq!(preview_mime("preview"), "image/png");
    }

    /// End-to-end preview command: a package on disk with a small thumbnail
    /// comes back as a PNG data URL (spec §3.2).
    #[test]
    fn rext_package_preview_returns_data_url_from_package_file() {
        use base64::Engine;

        let (dir, _game) = game_sandbox();
        let path = package_path(
            dir.path(),
            &PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", b"PNGDATA"),
        );

        let data_url = package_preview_blocking(path.display().to_string())
            .map_err(SerializedError::from)
            .expect("preview command")
            .expect("declared preview");
        let encoded = data_url
            .strip_prefix("data:image/png;base64,")
            .expect("png data URL");
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encoded)
            .expect("base64 payload");

        assert_eq!(decoded, b"PNGDATA");
    }

    #[test]
    fn rext_package_preview_is_none_without_declared_preview() {
        let (dir, _game) = game_sandbox();
        let path = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

        let preview = package_preview_blocking(path.display().to_string())
            .map_err(SerializedError::from)
            .expect("preview command");

        assert_eq!(preview, None);
    }

    /// A preview above the 5 MB display cap is skipped before extraction, so
    /// it can never inflate into a huge data URL in the webview.
    #[test]
    fn rext_package_preview_skips_oversized_thumbnail() {
        let (dir, _game) = game_sandbox();
        let oversized = vec![0u8; 6 * 1024 * 1024];
        let path = package_path(
            dir.path(),
            &PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", &oversized),
        );

        let preview = package_preview_blocking(path.display().to_string())
            .map_err(SerializedError::from)
            .expect("fail-soft preview");

        assert_eq!(preview, None);
    }

    /// A declared preview whose archive entry is missing is fail-soft, so the
    /// row renders without a thumbnail instead of an error banner.
    #[test]
    fn rext_package_preview_is_none_when_declared_file_is_missing() {
        let (dir, _game) = game_sandbox();
        let spec = PackageSpec::plugin("Alpha", "1.0.0");
        let mut manifest = spec.manifest_yaml();
        manifest.push_str("preview: preview.png\n");
        let entries = vec![
            ("manifest.yaml".to_string(), manifest.into_bytes()),
            (
                format!("payload/plugin/{}.dll", spec.name),
                spec.dll.clone(),
            ),
        ];
        let path = dir.path().join("missing-preview.rextpkg");
        write(&path, &zip_bytes(&entries));

        let preview = package_preview_blocking(path.display().to_string())
            .map_err(SerializedError::from)
            .expect("fail-soft preview");

        assert_eq!(preview, None);
    }

    #[test]
    fn rext_scan_lists_core_package_with_kind() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));

        let view = scan_rext(&game, std::slice::from_ref(&workshop), &[]).expect("scan");
        let core_row = view
            .available
            .iter()
            .find(|package| package.name == "RExtCore")
            .expect("core package row");
        assert_eq!(core_row.kind, "core");
        // The plugin-compat gate does not apply to core packages.
        assert!(core_row.compatible);
        assert_eq!(core_row.version, "2.0.0");
    }

    #[test]
    fn rext_scan_derives_steam_workshop_when_unset() {
        let (dir, _game) = game_sandbox();
        // Fake Steam layout: <steamapps>/common/<installdir> plus the app
        // manifest and a Workshop item holding one package at its first
        // level (spec §9.2, auto-detected layout).
        let steamapps = dir.path().join("steamapps");
        let game = steamapps.join("common").join("game");
        fs::create_dir_all(&game).expect("fake game dir");
        install_core(&game);
        write(
            &steamapps.join("appmanifest_336640.acf"),
            b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
        );
        let item = steamapps.join("workshop").join("content").join("336640");
        fs::create_dir_all(&item).expect("workshop content dir");
        let item_dir = item.join("111111");
        fs::create_dir_all(&item_dir).expect("workshop item dir");
        write_core_package(&item_dir.join("RExtCore-2.0.0.rextpkg"));
        // An item without a first-level package is not scanned as a
        // Workshop directory; a nested package is out of scope.
        let empty_item = item.join("222222");
        fs::create_dir_all(empty_item.join("payload/plugin")).expect("empty item dir");
        write(&empty_item.join("payload/plugin/x.dll"), b"MZ");

        let view = scan_rext(&game, &[], &[]).expect("scan derives the workshop");
        let core_row = view
            .available
            .iter()
            .find(|package| package.name == "RExtCore")
            .expect("derived core package");
        assert_eq!(core_row.kind, "core");
        assert_eq!(core_row.workshop_item_id.as_deref(), Some("111111"));

        // An unrecognised game layout degrades to the no-workshop scan.
        let (dir2, game2) = game_sandbox();
        install_core(&game2);
        let outside = scan_rext(&game2, &[], &[]).expect("scan without steam layout");
        assert!(outside.available.is_empty());
        let _ = dir2;
    }

    #[test]
    fn rext_scan_manual_directory_reports_no_workshop_item_id() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let item = dir
            .path()
            .join("steamapps")
            .join("workshop")
            .join("content")
            .join("336640")
            .join("123456");
        fs::create_dir_all(&item).expect("item dir");
        write_core_package(&item.join("RExtCore-2.0.0.rextpkg"));

        let view = scan_rext(&game, std::slice::from_ref(&item), &[]).expect("scan");
        let row = view
            .available
            .iter()
            .find(|package| package.name == "RExtCore")
            .expect("configured core package");
        assert_eq!(
            row.workshop_item_id, None,
            "a manually configured scan directory has no Workshop item identity"
        );
    }

    #[test]
    fn rext_scan_with_workshop_disabled_reads_installed_state_only() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));

        let disabled = scan_rext_with(&game, std::slice::from_ref(&workshop), &[], false)
            .expect("installed-only scan");
        assert!(disabled.available.is_empty());
        assert!(disabled.incompatible.is_empty());
        assert!(disabled.core.is_some());
        assert_eq!(disabled.plugins.len(), 1);
        assert_eq!(disabled.plugins[0].name, "Alpha");

        let enabled = scan_rext(&game, std::slice::from_ref(&workshop), &[])
            .expect("scan with workshop enabled");
        assert_eq!(enabled.available.len(), 1);
    }

    #[test]
    fn rext_set_order_permutes_enabled_list() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let ordered = set_plugins_order(
            &game,
            &["Beta".to_string(), "Alpha".to_string()],
            false,
            false,
        )
        .expect("reorder");
        assert_eq!(
            ordered.enabled,
            vec!["Beta".to_string(), "Alpha".to_string()]
        );
        let stored = read_plugins_yaml(&plugins_yaml_path(&game)).expect("read back");
        assert_eq!(stored, vec!["Beta".to_string(), "Alpha".to_string()]);

        // Name-conflict matching keeps the stored casing of the enabled
        // member.
        let ordered = set_plugins_order(
            &game,
            &["beta".to_string(), "ALPHA".to_string()],
            false,
            false,
        )
        .expect("reorder with different casing");
        assert_eq!(
            ordered.enabled,
            vec!["Beta".to_string(), "Alpha".to_string()]
        );

        let mismatch = set_plugins_order(&game, &["Beta".to_string()], false, false)
            .expect_err("length mismatch");
        assert_eq!(mismatch.code, "state.order_mismatch");
        let unknown = set_plugins_order(
            &game,
            &["Beta".to_string(), "Gamma".to_string()],
            false,
            false,
        )
        .expect_err("unknown member");
        assert_eq!(unknown.code, "state.order_unknown_plugin");
        let running = set_plugins_order(
            &game,
            &["Beta".to_string(), "Alpha".to_string()],
            false,
            true,
        )
        .expect_err("game running");
        assert_eq!(running.code, "rext.game_running");
    }

    // TC-ORD-002: a submitted order that loads a dependent before its
    // dependency is rejected with the conflicting pairs unless forced.
    #[test]
    fn rext_set_order_rejects_dependency_violation_unless_forced() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Base", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Top",
            "1.0.0",
            &[("Base".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Base".to_string(), "Top".to_string()],
        )
        .expect("plugins.yaml");

        let error = set_plugins_order(
            &game,
            &["Top".to_string(), "Base".to_string()],
            false,
            false,
        )
        .expect_err("dependent before dependency");
        assert_eq!(error.code, "order.dependency_conflict");
        assert_eq!(error.spec_ref, "§5.2");
        let details = error.details.as_ref().expect("structured pairs");
        assert_eq!(details["pairs"][0]["dependent"], "Top");
        assert_eq!(details["pairs"][0]["dependency"], "Base");
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml untouched"),
            vec!["Base".to_string(), "Top".to_string()]
        );

        let forced =
            set_plugins_order(&game, &["Top".to_string(), "Base".to_string()], true, false)
                .expect("force accepts the order");
        assert_eq!(forced.enabled, vec!["Top".to_string(), "Base".to_string()]);
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("forced order stored"),
            vec!["Top".to_string(), "Base".to_string()]
        );

        // An order that keeps dependencies first stays accepted.
        let ordered = set_plugins_order(
            &game,
            &["Base".to_string(), "Top".to_string()],
            false,
            false,
        )
        .expect("valid order");
        assert_eq!(ordered.enabled, vec!["Base".to_string(), "Top".to_string()]);
    }

    // TC-ORD-003 (CP-A-04): a diamond order that keeps every dependency first
    // is accepted even though it is not the stored order.
    #[test]
    fn rext_set_order_accepts_diamond_dependency_order() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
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
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &[
                "Alpha".to_string(),
                "Beta".to_string(),
                "Gamma".to_string(),
                "Delta".to_string(),
            ],
        )
        .expect("plugins.yaml");

        let ordered = set_plugins_order(
            &game,
            &[
                "Alpha".to_string(),
                "Gamma".to_string(),
                "Beta".to_string(),
                "Delta".to_string(),
            ],
            false,
            false,
        )
        .expect("diamond order keeps every dependency first");
        assert_eq!(
            ordered.enabled,
            vec![
                "Alpha".to_string(),
                "Gamma".to_string(),
                "Beta".to_string(),
                "Delta".to_string()
            ]
        );
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
            ordered.enabled
        );
    }

    // TC-ORD-004 (CP-A-05): reversing a chain reports the direct and the
    // inherited (transitive) inversion pairs.
    #[test]
    fn rext_set_order_lists_transitive_dependency_pairs() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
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
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()],
        )
        .expect("plugins.yaml");

        let error = set_plugins_order(
            &game,
            &["Gamma".to_string(), "Beta".to_string(), "Alpha".to_string()],
            false,
            false,
        )
        .expect_err("reversed chain");
        assert_eq!(error.code, "order.dependency_conflict");
        assert_eq!(error.spec_ref, "§5.2");
        let details = error.details.as_ref().expect("structured pairs");
        let pairs = details["pairs"].as_array().expect("pairs array");
        let lists = |dependent: &str, dependency: &str| {
            pairs.iter().any(|pair| {
                pair["dependent"].as_str() == Some(dependent)
                    && pair["dependency"].as_str() == Some(dependency)
            })
        };
        assert!(lists("Gamma", "Beta"), "direct pair missing: {pairs:?}");
        assert!(
            lists("Gamma", "Alpha"),
            "transitive pair missing: {pairs:?}"
        );
        assert!(lists("Beta", "Alpha"), "direct pair missing: {pairs:?}");
        assert_eq!(
            read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml untouched"),
            vec!["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()]
        );
    }

    #[test]
    fn rext_scan_reports_broken_plugin_reasons_camel_case() {
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        fs::remove_file(plugin_dir(&game, "Alpha").join("Alpha.dll")).expect("remove entry dll");

        let view = scan_rext(&game, &[], &[]).expect("scan");
        let alpha = view
            .plugins
            .iter()
            .find(|plugin| plugin.name == "Alpha")
            .expect("Alpha");
        assert_eq!(alpha.status, "broken");
        assert!(!alpha.broken_reasons.is_empty());
        assert_eq!(alpha.broken_reasons[0].code, "state.entry_dll_missing");
        assert_eq!(alpha.broken_reasons[0].spec_ref, "§9.1");

        let json = serde_json::to_value(&view).expect("serialize broken view");
        assert!(json["plugins"][0]["brokenReasons"][0]
            .get("specRef")
            .is_some());
        let round_trip: ScanView = serde_json::from_value(json).expect("deserialize broken view");
        assert_eq!(round_trip, view);
    }

    #[test]
    fn rext_scan_downgrades_invalid_workshop_dir_to_warning() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        let workshop_file = dir.path().join("workshop-file");
        write(&workshop_file, b"not a directory");

        let view = scan_rext(&game, std::slice::from_ref(&workshop_file), &[])
            .expect("scan must not fail");

        assert!(view.available.is_empty());
        assert!(view.incompatible.is_empty());
        assert_eq!(view.plugins.len(), 1);
        let warning = view
            .warnings
            .iter()
            .find(|warning| warning.code == "scanner.workshop_dir_not_directory")
            .expect("invalid workshop warning");
        assert_eq!(warning.spec_ref, "§9.2");
        assert!(!warning.message.is_empty());
    }

    #[test]
    fn rext_scan_merges_packages_across_multiple_workshop_dirs() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        let dir1 = dir.path().join("workshop-a");
        let dir2 = dir.path().join("workshop-b");
        fs::create_dir_all(&dir1).expect("workshop dir 1");
        fs::create_dir_all(&dir2).expect("workshop dir 2");
        write_package(
            &dir1.join("Alpha-1.1.0.rextpkg"),
            &PackageSpec::plugin("Alpha", "1.1.0"),
        );
        write_package(
            &dir2.join("Alpha-1.2.0.rextpkg"),
            &PackageSpec::plugin("Alpha", "1.2.0"),
        );
        write_package(
            &dir2.join("Beta-1.0.0.rextpkg"),
            &PackageSpec::plugin("Beta", "1.0.0"),
        );

        let view = scan_rext(&game, &[dir1.clone(), dir2.clone()], &[]).expect("scan");

        assert_eq!(view.available.len(), 2);
        let alpha = view
            .available
            .iter()
            .find(|package| package.name == "Alpha")
            .expect("Alpha available");
        assert_eq!(alpha.version, "1.2.0");
        assert!(alpha.needs_update);
        assert_eq!(Path::new(&alpha.path), dir2.join("Alpha-1.2.0.rextpkg"));
        let beta = view
            .available
            .iter()
            .find(|package| package.name == "Beta")
            .expect("Beta available");
        assert_eq!(beta.version, "1.0.0");
        assert!(!beta.needs_update);
        assert_eq!(Path::new(&beta.path), dir2.join("Beta-1.0.0.rextpkg"));

        assert_eq!(view.plugins.len(), 1);
        let installed_alpha = &view.plugins[0];
        assert_eq!(installed_alpha.name, "Alpha");
        assert_eq!(installed_alpha.version.as_deref(), Some("1.0.0"));
        assert!(view.incompatible.is_empty());
        assert!(view.warnings.is_empty());
    }

    #[test]
    fn rext_scan_derived_workshops_collapse_duplicate_plugin() {
        let (dir, _game) = game_sandbox();
        let steamapps = dir.path().join("steamapps");
        let game = steamapps.join("common").join("game");
        fs::create_dir_all(&game).expect("fake game dir");
        install_core(&game);
        write(
            &steamapps.join("appmanifest_336640.acf"),
            b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
        );
        let content = steamapps.join("workshop").join("content").join("336640");
        // Two items ship the same plugin (a resubscribed or renamed item):
        // the derived scan must show one row at the highest version (§9.2).
        for (item, version) in [("111111", "1.1.0"), ("222222", "1.2.0")] {
            let item_dir = content.join(item);
            fs::create_dir_all(&item_dir).expect("workshop item dir");
            write_package(
                &item_dir.join(format!("Alpha-{version}.rextpkg")),
                &PackageSpec::plugin("Alpha", version),
            );
        }

        let view = scan_rext(&game, &[], &[]).expect("scan derives the workshop");

        assert_eq!(view.available.len(), 1);
        assert_eq!(view.available[0].name, "Alpha");
        assert_eq!(view.available[0].version, "1.2.0");
        assert_eq!(
            Path::new(&view.available[0].path),
            content.join("222222").join("Alpha-1.2.0.rextpkg")
        );
    }

    #[test]
    fn rext_scan_manual_dirs_win_over_steam_derivation() {
        let (dir, _game) = game_sandbox();
        let steamapps = dir.path().join("steamapps");
        let game = steamapps.join("common").join("game");
        fs::create_dir_all(&game).expect("fake game dir");
        install_core(&game);
        write(
            &steamapps.join("appmanifest_336640.acf"),
            b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
        );
        // The derived Steam item carries a package that must stay invisible
        // while a manual list is configured (TASK decision D1).
        let derived_item = steamapps
            .join("workshop")
            .join("content")
            .join("336640")
            .join("111111");
        fs::create_dir_all(&derived_item).expect("derived item dir");
        write_package(
            &derived_item.join("Derived-1.0.0.rextpkg"),
            &PackageSpec::plugin("Derived", "1.0.0"),
        );
        let manual = dir.path().join("manual-workshop");
        fs::create_dir_all(&manual).expect("manual workshop dir");
        write_package(
            &manual.join("Manual-1.0.0.rextpkg"),
            &PackageSpec::plugin("Manual", "1.0.0"),
        );

        let view = scan_rext(&game, &[manual], &[]).expect("scan manual list");

        assert_eq!(view.available.len(), 1);
        assert_eq!(view.available[0].name, "Manual");
    }

    #[test]
    fn rext_scan_hides_disabled_workshop_items() {
        let (dir, _game) = game_sandbox();
        let steamapps = dir.path().join("steamapps");
        let game = steamapps.join("common").join("game");
        fs::create_dir_all(&game).expect("fake game dir");
        install_core(&game);
        write(
            &steamapps.join("appmanifest_336640.acf"),
            b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n}\n",
        );
        let content = steamapps.join("workshop").join("content").join("336640");
        for (item, name) in [("111111", "Kept"), ("222222", "Hidden")] {
            let item_dir = content.join(item);
            fs::create_dir_all(&item_dir).expect("workshop item dir");
            write_package(
                &item_dir.join(format!("{name}-1.0.0.rextpkg")),
                &PackageSpec::plugin(name, "1.0.0"),
            );
        }

        let all = scan_rext(&game, &[], &[]).expect("scan derives everything");
        assert_eq!(all.available.len(), 2);

        // A removed item stays on disk but is no longer offered.
        let filtered =
            scan_rext(&game, &[], &["222222".to_string()]).expect("scan with a disabled item");
        assert_eq!(filtered.available.len(), 1);
        assert_eq!(filtered.available[0].name, "Kept");
        assert!(content
            .join("222222")
            .join("Hidden-1.0.0.rextpkg")
            .is_file());
    }

    #[test]
    fn rext_scan_warns_on_invalid_dir_and_scans_valid_dirs() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        let workshop_file = dir.path().join("workshop-file");
        write(&workshop_file, b"not a directory");
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("Beta-1.0.0.rextpkg"),
            &PackageSpec::plugin("Beta", "1.0.0"),
        );

        let second_file = dir.path().join("workshop-file-2");
        write(&second_file, b"also not a directory");
        let view = scan_rext(&game, &[workshop_file, second_file, workshop], &[])
            .expect("scan must not fail");

        assert_eq!(view.available.len(), 1);
        assert_eq!(view.available[0].name, "Beta");
        assert_eq!(view.available[0].version, "1.0.0");
        assert_eq!(view.plugins.len(), 1);
        assert_eq!(view.plugins[0].name, "Alpha");
        assert!(view.incompatible.is_empty());
        // One warning per invalid entry, each naming its own path (§9.2).
        let warnings: Vec<_> = view
            .warnings
            .iter()
            .filter(|warning| warning.code == "scanner.workshop_dir_not_directory")
            .collect();
        assert_eq!(warnings.len(), 2);
        assert!(warnings.iter().all(|warning| warning.spec_ref == "§9.2"));
        assert!(warnings
            .iter()
            .any(|warning| warning.message.contains("workshop-file-2")));
    }

    #[test]
    fn rext_scan_deduplicates_configured_workshop_dirs() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write(&workshop.join("Broken.rextpkg"), b"not a zip archive");
        write_package(
            &workshop.join("Alpha-1.0.0.rextpkg"),
            &PackageSpec::plugin("Alpha", "1.0.0"),
        );

        let view = scan_rext(&game, &[workshop.clone(), workshop], &[]).expect("scan");

        assert_eq!(view.available.len(), 1);
        assert_eq!(view.available[0].name, "Alpha");
        assert_eq!(view.incompatible.len(), 1);
        assert_eq!(view.incompatible[0].name, "Broken.rextpkg");
        assert!(view.warnings.is_empty());
    }

    #[test]
    fn rext_invalid_inputs_are_structured_without_panicking() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

        let empty_package = Path::new("");
        let missing_package = dir.path().join("missing.rextpkg");
        for package in [empty_package, missing_package.as_path()] {
            let error = install_rext(&game, package, false, false).expect_err("invalid package");
            assert_eq!(error.code, "package.io");
            assert_eq!(error.spec_ref, "§3.2");
            assert!(!error.message.is_empty());
        }

        for name in ["", "Alpha/Beta", "Missing"] {
            let expected = if name == "Missing" {
                "installer.plugin_not_installed"
            } else {
                "installer.invalid_name"
            };
            let attempts = [
                enable_rext(&game, name, false).map(|_| ()),
                disable_rext(&game, name, false, false).map(|_| ()),
                uninstall_rext(&game, name, false, false, false).map(|_| ()),
            ];
            for attempt in attempts {
                let error = attempt.expect_err("invalid plugin name must be structured");
                assert_eq!(error.code, expected, "name {name:?}");
                assert!(!error.spec_ref.is_empty());
                assert!(!error.message.is_empty());
            }
        }
    }

    #[test]
    fn rext_game_check_platform_classification() {
        assert!(platform_supports_game_process_detection("windows"));
        assert!(platform_supports_game_process_detection("Windows"));
        assert!(!platform_supports_game_process_detection("linux"));
        assert!(!platform_supports_game_process_detection("macos"));
    }

    #[test]
    fn rext_game_check_timeout_kills_and_fails_closed() {
        let mut command = long_running_command();
        let started = Instant::now();

        let error = run_process_with_timeout(&mut command, Duration::from_millis(250))
            .expect_err("long process must time out");
        let elapsed = started.elapsed();

        assert_eq!(error.code, "rext.game_check_failed");
        assert_eq!(error.spec_ref, "§9.2");
        assert!(
            error.message.contains("did not finish"),
            "unexpected message: {}",
            error.message
        );
        assert!(
            elapsed < Duration::from_secs(5),
            "child was not killed and reaped: {elapsed:?}"
        );
    }

    #[test]
    fn rext_tasklist_output_detects_only_the_game_image() {
        assert!(tasklist_reports_game(
            "\"rwr_game.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
        ));
        assert!(tasklist_reports_game(
            "rwr_game.exe    4321 Console            1    123,456 K\n"
        ));
        assert!(tasklist_reports_game(
            "\"RWR_GAME.EXE\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
        ));
        assert!(!tasklist_reports_game(
            "\"rwr_game.exe,foo.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
        ));
        assert!(!tasklist_reports_game(
            "INFO: No tasks are running which match the specified criteria.\n"
        ));
        assert!(!tasklist_reports_game(
            "\"rwr.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
        ));
        assert!(!tasklist_reports_game(""));
    }

    #[test]
    fn rext_probe_cache_reuses_a_result_inside_the_ttl() {
        with_empty_probe_cache(|| {
            let ttl = Duration::from_secs(3);
            let start = Instant::now();
            let mut probes = 0;

            let first = probe_game_running_cached(start, ttl, || {
                probes += 1;
                Ok(false)
            })
            .expect("first probe");
            assert!(!first);
            assert_eq!(probes, 1);

            let second = probe_game_running_cached(start + Duration::from_secs(2), ttl, || {
                probes += 1;
                Ok(true)
            })
            .expect("second call inside the TTL");

            assert!(!second, "the cached answer must win inside the TTL");
            assert_eq!(probes, 1, "the second call must not probe again");
        });
    }

    #[test]
    fn rext_probe_cache_reprobes_once_the_ttl_expired() {
        with_empty_probe_cache(|| {
            let ttl = Duration::from_secs(3);
            let start = Instant::now();
            let mut probes = 0;

            probe_game_running_cached(start, ttl, || {
                probes += 1;
                Ok(false)
            })
            .expect("first probe");

            let refreshed = probe_game_running_cached(start + ttl, ttl, || {
                probes += 1;
                Ok(true)
            })
            .expect("expired entry must probe again");

            assert!(refreshed);
            assert_eq!(probes, 2, "an entry exactly one TTL old is stale");
        });
    }

    #[test]
    fn rext_probe_cache_stores_both_running_states() {
        with_empty_probe_cache(|| {
            let ttl = Duration::from_secs(3);
            let start = Instant::now();

            for running in [false, true] {
                probe_cache_store(start, running);
                assert_eq!(probe_cache_lookup(start, ttl), Some(running));
                assert_eq!(
                    probe_cache_lookup(start + Duration::from_millis(1), ttl),
                    Some(running)
                );
                assert_eq!(
                    probe_cache_lookup(start + ttl, ttl),
                    None,
                    "entry must expire"
                );
            }
        });
    }

    #[test]
    fn rext_probe_cache_does_not_cache_failures() {
        with_empty_probe_cache(|| {
            let ttl = Duration::from_secs(3);
            let start = Instant::now();

            let error = probe_game_running_cached(start, ttl, || {
                Err(SerializedError::new(
                    "rext.game_check_failed",
                    "§9.2",
                    "tasklist timed out",
                ))
            })
            .expect_err("a probe failure surfaces");
            assert_eq!(error.code, "rext.game_check_failed");
            assert_eq!(
                probe_cache_lookup(start, ttl),
                None,
                "a transient failure must never be cached"
            );
        });
    }

    #[test]
    fn rext_mutation_reports_the_probe_and_apply_steps() {
        let _idle = GameRunningGuard::enter(false);
        let (_dir, game) = game_sandbox();
        let mut steps: Vec<String> = Vec::new();

        let game_running = run_mutation(
            |step| steps.push(step.to_string()),
            &game.to_string_lossy(),
            |game_dir, game_running| {
                assert_eq!(game_dir, game.as_path());
                Ok(game_running)
            },
        )
        .expect("the gate hands the resolved directory to the command core");

        assert!(!game_running);
        assert_eq!(
            steps,
            vec!["game-check".to_string(), "mutating".to_string()]
        );
    }

    #[test]
    fn rext_mutation_gate_enforces_game_running_lock() {
        let _running = GameRunningGuard::enter(true);
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

        let error = run_mutation(
            |_| {},
            &game.to_string_lossy(),
            |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
        )
        .expect_err("public wrapper must block while the game is running");

        assert_eq!(error.code, "rext.game_running");
        assert_eq!(error.spec_ref, "§9.2");
    }

    #[test]
    fn rext_public_scan_wrapper_ignores_game_running_lock() {
        let _running = GameRunningGuard::enter(true);
        let (_dir, game) = game_sandbox();
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

        let view = scan_rext(Path::new(&game), &[], &[])
            .expect("scan must not be blocked by the running lock");

        assert_eq!(view.plugins.len(), 1);
        assert_eq!(view.plugins[0].status, "installed");
    }

    #[test]
    fn rext_mutation_gate_validates_game_dir_before_lock() {
        let _running = GameRunningGuard::enter(true);

        let error = run_mutation(
            |_| {},
            "",
            |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
        )
        .expect_err("empty path");
        assert_eq!(error.code, "state.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");

        let error = run_mutation(
            |_| {},
            "relative/game",
            |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
        )
        .expect_err("relative path");
        assert_eq!(error.code, "rext.game_dir_invalid");
        assert_eq!(error.spec_ref, "§9.2");
    }

    // TC-CMD-001: the five core commands are blocked by the game-running lock
    // with zero side effects (spec §9.2 step 7).
    #[test]
    fn rext_core_commands_blocked_by_game_running_lock() {
        let (dir, game) = game_sandbox();
        install_core(&game);
        let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));
        // A valid same-baseline update package: only the lock can reject it.
        let update_package = dir.path().join("RExtCore-2.0.0.rextpkg");
        write_core_package(&update_package);
        let before = snapshot(&game);

        let attempts: Vec<(&str, Result<(), SerializedError>)> = vec![
            (
                "install core",
                install_core_rext(&game, &package, true).map(|_| ()),
            ),
            ("enable core", enable_core_rext(&game, true).map(|_| ())),
            ("disable core", disable_core_rext(&game, true).map(|_| ())),
            (
                "uninstall core",
                uninstall_core_rext(&game, true, true).map(|_| ()),
            ),
            (
                "update core",
                update_core_rext(&game, &update_package, true).map(|_| ()),
            ),
        ];

        for (label, attempt) in attempts {
            let error = attempt.expect_err(&format!("{label} must be blocked"));
            assert_eq!(error.code, "rext.game_running", "{label}");
            assert_eq!(error.spec_ref, "§9.2", "{label}");
        }
        assert_eq!(
            snapshot(&game),
            before,
            "lock attempt changed the game tree"
        );
    }

    // TC-CMD-003: lifecycle errors serialize with code / specRef / camelCase
    // details and no Rust type names.
    #[test]
    fn rext_lifecycle_errors_are_serialized_with_code_and_details() {
        let (_dir, game) = game_sandbox();

        let error = uninstall_core_rext(&game, false, false).expect_err("no core installed");
        assert_eq!(error.code, "installer.core_not_installed");
        assert_eq!(error.spec_ref, "§9.8");
        assert!(!error.message.contains("CoreNotInstalled"));
        let value = serde_json::to_value(&error).expect("serialize");
        assert_eq!(
            value.get("specRef").and_then(|value| value.as_str()),
            Some("§9.8")
        );
        assert!(!value.as_object().unwrap().contains_key("spec_ref"));
        let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize");
        assert_eq!(round_trip, error);

        // Enabled dependents block an uninstall with a structured payload.
        install_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");
        let error = uninstall_rext(&game, "Alpha", false, false, false)
            .expect_err("enabled dependent blocks the uninstall");
        assert_eq!(error.code, "installer.dependents_enabled");
        assert_eq!(error.spec_ref, "§9.12");
        assert!(!error.message.contains("DependentsEnabled"));
        let value = serde_json::to_value(&error).expect("serialize details");
        assert_eq!(value["details"]["name"], "Alpha");
        assert_eq!(value["details"]["dependents"][0], "Beta");
        let round_trip: SerializedError =
            serde_json::from_value(value).expect("deserialize details");
        assert_eq!(round_trip, error);
    }

    // TC-CMD-006 (CP-A-18 command layer): one core disable cascades an enabled
    // dependency chain and leaves plugins.yaml empty.
    #[test]
    fn rext_disable_core_cascades_enabled_dependency_chain() {
        let (_dir, game) = game_sandbox();
        install_disabled_core(&game);
        install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
        install_fixture_plugin(
            &game,
            "Beta",
            "1.0.0",
            &[("Alpha".to_string(), ">=1.0.0".to_string())],
        );
        write_plugins_yaml(
            &plugins_yaml_path(&game),
            &["Alpha".to_string(), "Beta".to_string()],
        )
        .expect("plugins.yaml");

        let result = disable_core_rext(&game, false).expect("disable cascades");

        assert_eq!(result.status, "disabled");
        assert!(read_plugins_yaml(&plugins_yaml_path(&game))
            .expect("plugins.yaml")
            .is_empty());
        let scan = scan_rext(&game, &[], &[]).expect("scan");
        for name in ["Alpha", "Beta"] {
            let plugin = scan
                .plugins
                .iter()
                .find(|plugin| plugin.name == name)
                .unwrap_or_else(|| panic!("{name} missing from the scan"));
            assert_eq!(
                plugin.status, "installed",
                "{name} must be disabled but kept"
            );
        }
    }

    // TC-CMD-004: an unconfigured game directory wins over the running lock
    // for the core commands too.
    #[test]
    fn rext_core_mutation_gate_validates_game_dir_before_lock() {
        let _running = GameRunningGuard::enter(true);

        let error = run_mutation(|_| {}, "", enable_core_rext).expect_err("empty path");
        assert_eq!(error.code, "state.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");

        let error =
            run_mutation(|_| {}, "relative/game", disable_core_rext).expect_err("relative path");
        assert_eq!(error.code, "rext.game_dir_invalid");
        assert_eq!(error.spec_ref, "§9.2");

        let error = run_mutation(
            |_| {},
            "",
            |game_dir, game_running| uninstall_core_rext(game_dir, false, game_running),
        )
        .expect_err("empty path");
        assert_eq!(error.code, "state.game_dir_missing");

        let error = run_mutation(
            |_| {},
            "",
            |game_dir, game_running| {
                install_core_rext(game_dir, Path::new("package.rextpkg"), game_running)
            },
        )
        .expect_err("empty path");
        assert_eq!(error.code, "state.game_dir_missing");
    }
}

#[cfg(test)]
mod json_serialization_tests {
    use super::*;

    /// The scan view crosses serde_json; u128 would fail at runtime
    /// ("u128 is not supported") despite compiling fine.
    #[test]
    fn scan_view_serializes_available_package_modified_ms() {
        let view = ScanView {
            core: None,
            plugins: Vec::new(),
            enabled: Vec::new(),
            available: vec![AvailablePackageView {
                name: "Alpha".to_string(),
                kind: "plugin".to_string(),
                version: "1.0.0".to_string(),
                rextcore_compat_version: "1.0.0".to_string(),
                compatible: true,
                needs_update: false,
                path: "C:/p.rextpkg".to_string(),
                entry_dll: "Alpha.dll".to_string(),
                modified_ms: 1_700_000_000_000,
                workshop_item_id: Some("123456".to_string()),
            }],
            incompatible: Vec::new(),
            warnings: Vec::new(),
        };
        let json = serde_json::to_string(&view).expect("scan view must serialize");
        assert!(json.contains("\"modifiedMs\":1700000000000"), "{json}");
        assert!(json.contains("\"workshopItemId\":\"123456\""), "{json}");
    }

    #[test]
    fn workshop_item_id_requires_the_subscribed_layout() {
        // `<lib>/steamapps/workshop/content/270150/<item>/Pkg.rextpkg`.
        let subscribed = Path::new("C:/lib/steamapps/workshop/content/270150/987654/Pkg.rextpkg");
        assert_eq!(
            workshop_item_id_of(subscribed).as_deref(),
            Some("987654"),
            "a subscribed item is removable as a unit"
        );

        // A package nested one level deeper still belongs to that item.
        let nested = Path::new("C:/lib/steamapps/workshop/content/270150/987654/sub/Pkg.rextpkg");
        assert_eq!(workshop_item_id_of(nested).as_deref(), Some("987654"));

        // A manually configured Workshop folder has no item id: removing it as
        // a unit would hide an unrelated directory.
        let manual = Path::new("D:/my-plugins/Alpha-1.0.0.rextpkg");
        assert_eq!(workshop_item_id_of(manual), None);
        let wrong_layout = Path::new("D:/workshop/other/12345/Alpha-1.0.0.rextpkg");
        assert_eq!(workshop_item_id_of(wrong_layout), None);
    }
}
