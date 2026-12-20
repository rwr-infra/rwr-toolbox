use crate::rext::manifest::{names_conflict, Manifest};
use crate::rext::state::{BrokenReason, InstalledPlugin, InstalledView, PluginStatus};

use super::error::InstallerError;

pub(super) fn require_core_manifest(view: &InstalledView) -> Result<&Manifest, InstallerError> {
    let Some(core) = view.core.as_ref() else {
        return Err(InstallerError::CoreNotInstalled);
    };
    core.manifest
        .as_ref()
        .ok_or(InstallerError::CoreManifestMissing)
}

pub(super) fn require_installed_core(view: &InstalledView) -> Result<&Manifest, InstallerError> {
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
pub(super) fn require_update_core(view: &InstalledView) -> Result<&Manifest, InstallerError> {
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

pub(super) fn require_plugin_manifest(
    plugin: &InstalledPlugin,
) -> Result<&Manifest, InstallerError> {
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

pub(super) fn ensure_original_exe_matches(
    manifest: &Manifest,
    core: &Manifest,
) -> Result<(), InstallerError> {
    if manifest.original_info.original_exe_sha256 != core.original_info.original_exe_sha256 {
        return Err(InstallerError::OriginalExeMismatch {
            plugin: manifest.name.clone(),
            expected: core.original_info.original_exe_sha256,
            declared: manifest.original_info.original_exe_sha256,
        });
    }
    Ok(())
}

pub(super) fn check_name_conflict(name: &str, view: &InstalledView) -> Result<(), InstallerError> {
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

pub(super) fn broken_detail(plugin: &InstalledPlugin) -> String {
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
