use serde_json::json;

use crate::rext::installer::InstallerError;
use crate::rext::package::PackageError;
use crate::rext::scanner::ScanError;
use crate::rext::state::{BrokenReason, StateError};

use super::error::{
    conflict_source_label, core_compat_error, manifest_error, plugins_config_error, SerializedError,
};
use super::view_builders::core_status_label;

pub(super) fn package_error(error: &PackageError) -> SerializedError {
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

pub(super) fn state_error(error: &StateError) -> SerializedError {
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

pub(super) fn scan_error(error: &ScanError) -> SerializedError {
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

pub(super) fn installer_error(error: &InstallerError) -> SerializedError {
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
