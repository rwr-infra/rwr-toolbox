use std::path::Path;

use serde_json::json;

use crate::rext::compat::{is_core_compatible, StrictVersion};
use crate::rext::installer::{
    CoreInstallReport, CoreToggleReport, CoreUninstallReport, CoreUpdateReport, DisableReport,
    EnableReport, GameFileOutcome, InstallReport, UninstallReport,
};
use crate::rext::manifest::{names_conflict, ManifestKind};
use crate::rext::pack::PackReport;
use crate::rext::scanner::{ScanReport, WorkshopPackage};
use crate::rext::state::{
    BrokenReason, CoreStatus, CoreView, InstalledPlugin, InstalledView, PluginStatus, ScanWarning,
};

use super::error::SerializedError;
use super::views::{
    AvailablePackageView, CoreInstallView, CoreToggleView, CoreUninstallView, CoreUpdateView,
    DisableReportView, EnableReportView, GameFileOutcomeView, IncompatiblePackageView,
    InstallReportView, InstalledPluginView, PackReportView, RextCoreView, ScanView,
    UninstallReportView,
};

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

pub(super) fn core_status_label(status: CoreStatus) -> &'static str {
    match status {
        CoreStatus::Active => "active",
        CoreStatus::Disabled => "disabled",
        CoreStatus::Installed => "installed",
        CoreStatus::Broken => "broken",
    }
}

pub(super) fn plugin_status_label(status: PluginStatus) -> &'static str {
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
        description: core
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.description.clone()),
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
        description: plugin
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.description.clone()),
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
pub(super) fn workshop_item_id_of(package_path: &Path) -> Option<String> {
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

pub(super) fn scan_view(report: &ScanReport) -> ScanView {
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
                    description: package.description.clone(),
                    dependencies: package.dependencies.clone(),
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
                    description: package.description.clone(),
                    dependencies: package.dependencies.clone(),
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
