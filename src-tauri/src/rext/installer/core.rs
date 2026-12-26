use std::fs;
use std::path::Path;

use crate::rext::manifest::Sha256Hex;
use crate::rext::patch::apply_patch;
use crate::rext::pe::{section_fingerprint, ExeIdentity};
use crate::rext::state::{
    comment_external_core_load_line, read_installed_view, CoreStatus, GAME_ROOT_OGRE_INIT_REL,
};
use crate::rext::versioninfo::add_version_resource;

use super::constants::{
    CONFIGS_REL, CORE_REL, DEFAULTS_REL, GAME_EXE_REL, LOGS_REL, OGRE_INIT_CFG_CONTENT,
    OGRE_INIT_CFG_REL, ORIGINAL_EXE_BACKUP_REL, PLUGINS_YAML_REL,
};
use super::core_exe::{
    build_core_tags, check_enabled_plugins_compatible, classify_exe, core_replacement,
    exe_matches_declared_build, persist_original_backup, read_game_exe, read_original_backup,
    verify_core_exe,
};
use super::error::InstallerError;
use super::fs_util::{path_exists, sha256_bytes};
use super::game_files::uninstall_game_files;
use super::preconditions::{require_core_manifest, require_installed_core};
use super::report::{CoreToggleReport, CoreUninstallReport};
use super::resolution::disable_all_enabled_plugins;
use super::transaction::Transaction;

/// Enable RExtCore: bring the game EXE back to the patched state (spec §9.5).
///
/// The patch input is the pristine backup while the EXE is currently patched
/// (a managed modification), and the EXE itself while it is still the declared
/// pristine build — a shipped tree may carry no backup at all, in which case
/// enabling also backfills the backup for later toggles. Enabling an already
/// active core is a no-op (`changed = false`).
pub fn enable_rext_core(game_dir: &Path) -> Result<CoreToggleReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;
    let patch = core_replacement(core)?;
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;

    // §9.5 step 4: refuse to write the EXE while an enabled sub-plugin is
    // incompatible with the current core.
    check_enabled_plugins_compatible(&view, core)?;

    // Baseline resolution first: only a currently patched EXE needs the
    // pristine backup; the declared pristine build is patched in place and
    // also backfills the backup (spec §9.5 step 2, fingerprint-basis form).
    let baseline = {
        let identity = classify_exe(&exe_bytes, original_sha256)?;
        match identity {
            ExeIdentity::Managed(tags)
                if tags.original_sha256_hash() == Some(original_sha256)
                    && patch.patched_section_fingerprint.is_some()
                    && tags.section_fingerprint
                        == patch
                            .patched_section_fingerprint
                            .as_ref()
                            .map(|fingerprint| fingerprint.to_string()) =>
            {
                return Ok(CoreToggleReport {
                    status: CoreStatus::Active,
                    changed: false,
                    exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_bytes)),
                    section_fingerprint: patch
                        .patched_section_fingerprint
                        .expect("no-op arm requires a declared patchedSectionFingerprint"),
                    txid: None,
                    backup_dir: None,
                });
            }
            ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => {
                // Currently patched: the pristine backup is the patch input.
                read_original_backup(game_dir, original_sha256, declared_fingerprint)?
            }
            ExeIdentity::Original => {
                // Digest-declared original: patch in place and make sure the
                // backup exists for later toggles (idempotent).
                persist_original_backup(
                    game_dir,
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                )?;
                exe_bytes.clone()
            }
            ExeIdentity::Unknown
                if exe_matches_declared_build(
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                ) =>
            {
                // Fingerprint-basis pristine build (e.g. a shipped tree
                // without a backup): patch in place and backfill the backup.
                persist_original_backup(
                    game_dir,
                    &exe_bytes,
                    original_sha256,
                    declared_fingerprint,
                )?;
                exe_bytes.clone()
            }
            ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
                return Err(InstallerError::ExeUnknown {
                    path: GAME_EXE_REL.to_string(),
                    detail: "the game EXE is not the known original nor a matching managed \
                             modification"
                        .to_string(),
                })
            }
        }
    };

    let patched = apply_patch(
        &baseline,
        &patch
            .writes
            .iter()
            .map(|write| (write.foa, write.bytes.clone()))
            .collect::<Vec<_>>(),
    )?;
    let section_fingerprint = section_fingerprint(&patched)?;
    if let Some(expected) = patch.patched_section_fingerprint {
        if expected != section_fingerprint {
            return Err(InstallerError::FingerprintMismatch {
                expected,
                actual: section_fingerprint,
            });
        }
    }

    // §9.5 steps 3 and 5: re-patch, write tags and restore `ogre_init.cfg`.
    let tags = build_core_tags(core, section_fingerprint);
    let exe_out = add_version_resource(&patched, &tags)?;
    let mut transaction = Transaction::begin(game_dir)?;
    let exe_staged = transaction.stage_bytes("enabled/rwr_game.exe", &exe_out)?;
    transaction.replace_file(
        GAME_EXE_REL,
        &exe_staged,
        Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
    )?;
    let ogre_staged = transaction.stage_bytes("enabled/ogre_init.cfg", OGRE_INIT_CFG_CONTENT)?;
    transaction.replace_file(
        OGRE_INIT_CFG_REL,
        &ogre_staged,
        Sha256Hex::from_bytes(sha256_bytes(OGRE_INIT_CFG_CONTENT)),
    )?;
    transaction.commit()?;

    if let Err(cause) = verify_core_exe(&exe_path, original_sha256, &tags, section_fingerprint) {
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreToggleReport {
        status: CoreStatus::Active,
        changed: true,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
        section_fingerprint,
        txid: Some(transaction.txid().to_string()),
        backup_dir: transaction.backup_dir(),
    })
}

/// Disable RExtCore: restore the pristine EXE from the backup (spec §9.5).
///
/// Every enabled sub-plugin is disabled first (dependents before their
/// dependencies, spec §9.9), so one action leaves `plugins.yaml` empty and the
/// core disabled instead of the contradictory "core disabled, plugins enabled"
/// state. RExtCore files, sub-plugin files and configuration are kept so the
/// core can be enabled again.
pub fn disable_rext_core(game_dir: &Path) -> Result<CoreToggleReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_installed_core(&view)?;
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;

    let exe_bytes = read_game_exe(game_dir)?;
    let exe_fingerprint = section_fingerprint(&exe_bytes)?;
    // Classify before touching the backup: the declared pristine build —
    // with or without a backup present — is already in the disabled EXE
    // state, so disabling is a no-op there. Only a currently patched EXE
    // needs the pristine backup to restore (its absence is a genuine error
    // in that case).
    let backup = match classify_exe(&exe_bytes, original_sha256)? {
        ExeIdentity::Original => None,
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, original_sha256, declared_fingerprint) =>
        {
            None
        }
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => Some(
            read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
        ),
        ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "the game EXE is not the known original nor a matching managed \
                         modification"
                    .to_string(),
            })
        }
    };
    // The EXE state is usable: disable the sub-plugins before the core.
    disable_all_enabled_plugins(game_dir)?;
    let Some(backup) = backup else {
        return disable_no_op_report(game_dir, &exe_bytes, exe_fingerprint);
    };
    let backup_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backup));

    let mut transaction = Transaction::begin(game_dir)?;
    let exe_staged = transaction.stage_bytes("disabled/rwr_game.exe", &backup)?;
    transaction.replace_file(GAME_EXE_REL, &exe_staged, backup_sha256)?;
    // The pristine executable reads the game-root `ogre_init.cfg`
    // independently of the patched one; leave no load source behind (§9.5).
    comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    transaction.commit()?;

    let restored =
        read_game_exe(game_dir).map_err(|cause| transaction.rollback_after_commit(cause))?;
    if !exe_matches_declared_build(&restored, original_sha256, declared_fingerprint) {
        let cause = InstallerError::VerificationFailed {
            path: GAME_EXE_REL.to_string(),
            expected: format!(
                "the declared game build (digest {original_sha256} or fingerprint \
                 {})",
                declared_fingerprint
                    .as_ref()
                    .map(|fingerprint| fingerprint.to_string())
                    .unwrap_or_else(|| "<none>".to_string())
            ),
            actual: Sha256Hex::from_bytes(sha256_bytes(&restored)).to_string(),
        };
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreToggleReport {
        status: CoreStatus::Disabled,
        changed: true,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&restored)),
        section_fingerprint: section_fingerprint(&restored)?,
        txid: Some(transaction.txid().to_string()),
        backup_dir: transaction.backup_dir(),
    })
}

/// Queue a transaction operation that comments out the `Plugin=RExtCore`
/// line in the game-root `ogre_init.cfg` — the pristine executable's plugin
/// list, read independently of the patched executable. Without this, a
/// disabled or uninstalled core would still load on machines where that
/// line exists (manual deployments, older toolboxes). Returns whether the
/// content changed; a missing file or absent line is a no-op.
fn comment_external_core_load_in_transaction(
    transaction: &mut Transaction,
    game_dir: &Path,
) -> Result<bool, InstallerError> {
    let path = game_dir.join(GAME_ROOT_OGRE_INIT_REL);
    let Ok(content) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    let Some(commented) = comment_external_core_load_line(&content) else {
        return Ok(false);
    };
    let staged = transaction.stage_bytes("disabled/ogre_init.cfg", commented.as_bytes())?;
    transaction.replace_file(
        GAME_ROOT_OGRE_INIT_REL,
        &staged,
        Sha256Hex::from_bytes(sha256_bytes(commented.as_bytes())),
    )?;
    Ok(true)
}

/// No-op disable on an already pristine EXE: the EXE needs no restore, but
/// the game-root `ogre_init.cfg` may still enable `Plugin=RExtCore` for the
/// pristine executable (manual deployments, older toolboxes) — comment that
/// line inside its own transaction so the disabled state holds (§9.5).
fn disable_no_op_report(
    game_dir: &Path,
    exe_bytes: &[u8],
    exe_fingerprint: Sha256Hex,
) -> Result<CoreToggleReport, InstallerError> {
    let mut transaction = Transaction::begin(game_dir)?;
    let ogre_commented = comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    if ogre_commented {
        transaction.commit()?;
        Ok(CoreToggleReport {
            status: CoreStatus::Disabled,
            changed: false,
            exe_sha256: Sha256Hex::from_bytes(sha256_bytes(exe_bytes)),
            section_fingerprint: exe_fingerprint,
            txid: Some(transaction.txid().to_string()),
            backup_dir: transaction.backup_dir(),
        })
    } else {
        drop(transaction);
        Ok(CoreToggleReport {
            status: CoreStatus::Disabled,
            changed: false,
            exe_sha256: Sha256Hex::from_bytes(sha256_bytes(exe_bytes)),
            section_fingerprint: exe_fingerprint,
            txid: None,
            backup_dir: None,
        })
    }
}

/// Uninstall RExtCore (spec §9.7).
///
/// Requires an empty `plugins.yaml` enabled list. A managed EXE modification
/// is reverted to the pristine original. `RExtPlugins/RExtCore/` (which hosts
/// `manifest.yaml` and `ogre_init.cfg`) and `plugins.yaml` are removed;
/// sub-plugin directories stay. User configuration, runtime logs and the
/// pristine EXE backup are kept unless `remove_config` is set (spec §9.7
/// step 4); the backup is deliberately kept by default so the core can be
/// reinstalled without a Steam verification.
pub fn uninstall_rext_core(
    game_dir: &Path,
    remove_config: bool,
) -> Result<CoreUninstallReport, InstallerError> {
    let view = read_installed_view(game_dir)?;
    let core = require_core_manifest(&view)?;
    if !view.enabled.is_empty() {
        return Err(InstallerError::CoreUninstallHasEnabledPlugins {
            plugins: view.enabled.clone(),
        });
    }
    let config_dir_rel = format!("{CONFIGS_REL}/{}", core.name);
    let logs_dir_rel = format!("{LOGS_REL}/{}", core.name);
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{}", core.name);
    let config_exists = path_exists(&game_dir.join(&config_dir_rel))?;
    let logs_exists = path_exists(&game_dir.join(&logs_dir_rel))?;
    let defaults_exists = path_exists(&game_dir.join(&defaults_dir_rel))?;
    let removed_ogre_init = path_exists(&game_dir.join(OGRE_INIT_CFG_REL))?;
    let plugins_yaml_exists = path_exists(&game_dir.join(PLUGINS_YAML_REL))?;

    // §9.7 step 2: a pristine EXE needs no restore and therefore no backup.
    let original_sha256 = core.original_info.original_exe_sha256;
    let declared_fingerprint = core_replacement(core)?.patched_section_fingerprint;
    let restore_bytes = match classify_exe(&read_game_exe(game_dir)?, original_sha256)? {
        ExeIdentity::Original => None,
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(original_sha256) => Some(
            read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
        ),
        ExeIdentity::Unknown
            if {
                let bytes = read_game_exe(game_dir)?;
                exe_matches_declared_build(&bytes, original_sha256, declared_fingerprint)
            } =>
        {
            None
        }
        ExeIdentity::Managed(_) | ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "the game EXE is not the known original nor a matching managed \
                         modification"
                    .to_string(),
            })
        }
    };
    let exe_restored = restore_bytes.is_some();

    let mut transaction = Transaction::begin(game_dir)?;
    if let Some(backup) = &restore_bytes {
        let backup_sha256 = Sha256Hex::from_bytes(sha256_bytes(backup));
        let exe_staged = transaction.stage_bytes("uninstalled/rwr_game.exe", backup)?;
        transaction.replace_file(GAME_EXE_REL, &exe_staged, backup_sha256)?;
    }
    // The pristine executable reads the game-root `ogre_init.cfg`
    // independently of the patched one; after an uninstall no load source
    // may survive (§9.7).
    comment_external_core_load_in_transaction(&mut transaction, game_dir)?;
    let (game_files, game_files_backup_retained) = uninstall_game_files(
        &mut transaction,
        game_dir,
        &core.name,
        &core.files.game_files,
    )?;

    transaction.delete_path(CORE_REL)?;
    if plugins_yaml_exists {
        transaction.delete_path(PLUGINS_YAML_REL)?;
    }
    let removed_config_dir = if remove_config && config_exists {
        transaction.delete_path(&config_dir_rel)?;
        Some(game_dir.join(&config_dir_rel))
    } else {
        None
    };
    let removed_logs_dir = if remove_config && logs_exists {
        transaction.delete_path(&logs_dir_rel)?;
        Some(game_dir.join(&logs_dir_rel))
    } else {
        None
    };
    let removed_defaults_dir = if remove_config && defaults_exists {
        transaction.delete_path(&defaults_dir_rel)?;
        Some(game_dir.join(&defaults_dir_rel))
    } else {
        None
    };
    transaction.commit()?;

    let view_after = read_installed_view(game_dir)?;
    if view_after.core.is_some() {
        let cause = InstallerError::VerificationFailed {
            path: CORE_REL.to_string(),
            expected: "absent".to_string(),
            actual: "present".to_string(),
        };
        return Err(transaction.rollback_after_commit(cause));
    }
    Ok(CoreUninstallReport {
        txid: transaction.txid().to_string(),
        exe_restored,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&read_game_exe(game_dir)?)),
        removed_core_dir: game_dir.join(CORE_REL),
        removed_ogre_init,
        removed_plugins_yaml: plugins_yaml_exists,
        removed_config_dir,
        retained_config_dir: (config_exists && !remove_config)
            .then(|| game_dir.join(&config_dir_rel)),
        removed_logs_dir,
        retained_logs_dir: (logs_exists && !remove_config).then(|| game_dir.join(&logs_dir_rel)),
        removed_defaults_dir,
        game_files,
        game_files_backup_retained,
        original_backup: game_dir.join(ORIGINAL_EXE_BACKUP_REL),
        backup_dir: transaction.backup_dir(),
    })
}
