use std::path::Path;

use crate::rext::installer::{
    disable_rext_core, enable_rext_core, install_rext_core, uninstall_rext_core, update_rext_core,
};

use super::error::SerializedError;
use super::process::{ensure_game_dir_configured, ensure_game_not_running};
use super::views::{CoreInstallView, CoreToggleView, CoreUninstallView, CoreUpdateView};

/// Install core (spec §9.4); the caller supplies the game-running flag.
pub(super) fn install_core_rext(
    game_dir: &Path,
    package_path: &Path,
    game_running: bool,
) -> Result<CoreInstallView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(install_rext_core(&game_dir, package_path)?.into())
}

/// Enable core (spec §9.5); the caller supplies the game-running flag.
pub(super) fn enable_core_rext(
    game_dir: &Path,
    game_running: bool,
) -> Result<CoreToggleView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(enable_rext_core(&game_dir)?.into())
}

/// Disable core (spec §9.5); the caller supplies the game-running flag.
pub(super) fn disable_core_rext(
    game_dir: &Path,
    game_running: bool,
) -> Result<CoreToggleView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(disable_rext_core(&game_dir)?.into())
}

/// Uninstall core (spec §9.7); the caller supplies the game-running flag.
pub(super) fn uninstall_core_rext(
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
pub(super) fn update_core_rext(
    game_dir: &Path,
    package_path: &Path,
    game_running: bool,
) -> Result<CoreUpdateView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    Ok(update_rext_core(&game_dir, package_path)?.into())
}
