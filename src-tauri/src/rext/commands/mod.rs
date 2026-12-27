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

mod backups;
mod core_ops;
mod error;
mod error_map;
mod ops;
mod packages;
mod plugin_files;
mod plugin_ops;
mod process;
#[cfg(test)]
mod tests;
mod view_builders;
mod views;

pub use self::backups::PruneReport;
pub use self::error::SerializedError;
pub use self::plugin_files::{PluginFileContentView, PluginFileEntryView};
pub use self::views::{
    AvailablePackageView, CoreInstallView, CoreToggleView, CoreUninstallView, CoreUpdateView,
    DisableReportView, EnableReportView, EnabledOrderView, GameFileOutcomeView,
    IncompatiblePackageView, InstallReportView, InstallView, InstalledPluginView, PackReportView,
    RextCoreView, ScanView, UninstallReportView,
};

use std::path::{Path, PathBuf};

use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;

use crate::rext::pack::pack_plugin;

use self::backups::{backups_dir, prune_backups};
use self::core_ops::{
    disable_core_rext, enable_core_rext, install_core_rext, uninstall_core_rext, update_core_rext,
};
use self::ops::{app_progress, run_mutation, scan_rext_with, set_plugins_order};
use self::packages::{package_kind_blocking, package_preview_blocking};
use self::plugin_ops::{disable_rext, enable_rext, install_rext, uninstall_rext};

#[cfg(test)]
use self::backups::{native_separators, prune_oldest};
#[cfg(test)]
use self::ops::scan_rext;
#[cfg(test)]
use self::packages::{preview_data_url, preview_mime};
#[cfg(test)]
use self::process::{
    ensure_game_dir_configured, game_probe_cache, platform_supports_game_process_detection,
    probe_cache_lookup, probe_cache_store, probe_game_running_cached, run_process_with_timeout,
    tasklist_reports_game, TEST_GAME_RUNNING, TEST_GAME_STATE_LOCK,
};
#[cfg(test)]
use self::view_builders::workshop_item_id_of;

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

/// List config or log files for one installed sub-plugin (spec §4).
///
/// `async` on purpose: recursive directory walking and metadata reads must run
/// on the blocking pool rather than the IPC/UI thread (same reason as `rext_scan`).
#[tauri::command]
pub async fn rext_list_plugin_files(
    game_dir: String,
    name: String,
    kind: String,
) -> Result<Vec<PluginFileEntryView>, SerializedError> {
    tauri::async_runtime::spawn_blocking(move || {
        plugin_files::list_plugin_files(&game_dir, &name, &kind)
    })
    .await
    .map_err(|error| {
        SerializedError::new(
            "installer.thread_join_failed",
            "§4",
            format!("plugin file list worker failed: {error}"),
        )
    })?
}

/// Read one config or log file for an installed sub-plugin (capped at 512 KiB).
///
/// `async` on purpose: canonicalization and bounded reads run on the blocking pool.
#[tauri::command]
pub async fn rext_read_plugin_file(
    game_dir: String,
    name: String,
    kind: String,
    rel_path: String,
) -> Result<PluginFileContentView, SerializedError> {
    tauri::async_runtime::spawn_blocking(move || {
        plugin_files::read_plugin_file(&game_dir, &name, &kind, &rel_path)
    })
    .await
    .map_err(|error| {
        SerializedError::new(
            "installer.thread_join_failed",
            "§4",
            format!("plugin file read worker failed: {error}"),
        )
    })?
}

/// Open the config or log directory of one installed sub-plugin.
#[tauri::command]
pub async fn rext_open_plugin_dir(
    app: AppHandle,
    game_dir: String,
    name: String,
    kind: String,
) -> Result<(), SerializedError> {
    tauri::async_runtime::spawn_blocking(move || {
        plugin_files::open_plugin_dir(app, &game_dir, &name, &kind)
    })
    .await
    .map_err(|error| {
        SerializedError::new(
            "installer.thread_join_failed",
            "§4",
            format!("plugin dir open worker failed: {error}"),
        )
    })?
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
