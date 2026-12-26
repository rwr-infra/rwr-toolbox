use std::path::Path;

use crate::rext::compat::ensure_core_compatible;
use crate::rext::manifest::{names_conflict, validate_name, FileEntry, FileSection, ManifestKind};
use crate::rext::package::validate_package;
use crate::rext::state::{read_installed_view, write_plugins_yaml, PluginStatus};

use super::constants::{CONFIGS_REL, DEFAULTS_REL, LOGS_REL, PLUGINS_YAML_REL, SUBPLUGINS_REL};
use super::error::InstallerError;
use super::fs_util::{ensure_directory_if_present, path_exists};
use super::game_files::{install_game_files, plan_config_files, uninstall_game_files, ConfigPlan};
use super::preconditions::{
    check_name_conflict, ensure_original_exe_matches, require_installed_core,
    require_plugin_manifest,
};
use super::report::{
    DisableReport, EnableReport, InstallAndEnableReport, InstallReport, UninstallReport,
};
use super::resolution::{
    build_enable_plan, check_conflicts, check_dependencies_enabled, check_dependencies_installed,
    check_dependent_ranges, compute_enable_order, dependency_closure_for_disable,
    direct_enabled_dependents, reverse_dependency_closure_order,
};
use super::staging::{installed_status, stage_package};
use super::transaction::Transaction;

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
