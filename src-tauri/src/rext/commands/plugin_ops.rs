use std::path::Path;

use crate::rext::installer::{
    disable_subplugin, enable_subplugin, install_and_enable_subplugin, install_subplugin,
    uninstall_subplugin, InstallAndEnableReport,
};
use crate::rext::manifest::names_conflict;
use crate::rext::state::{read_installed_view, PluginStatus};

use super::error::SerializedError;
use super::process::{ensure_game_dir_configured, ensure_game_not_running};
use super::view_builders::plugin_status_label;
use super::views::{DisableReportView, EnableReportView, InstallView, UninstallReportView};

/// Install core (spec §9.8); the caller supplies the game-running flag.
pub(super) fn install_rext(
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
pub(super) fn enable_rext(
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
pub(super) fn disable_rext(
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
pub(super) fn uninstall_rext(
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
