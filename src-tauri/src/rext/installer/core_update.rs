use std::fs;
use std::io;
use std::path::Path;

use crate::rext::manifest::{
    backfill_patched_section_fingerprint, FileSection, ManifestKind, Sha256Hex,
};
use crate::rext::package::validate_package;
use crate::rext::patch::apply_patch;
use crate::rext::pe::{section_fingerprint, ExeIdentity};
use crate::rext::state::{read_installed_view, CoreStatus};
use crate::rext::versioninfo::add_version_resource;

use super::constants::{
    CORE_REL, GAME_EXE_REL, LOGS_REL, OGRE_INIT_CFG_CONTENT, OGRE_INIT_CFG_REL,
    ORIGINAL_EXE_BACKUP_REL,
};
use super::core_exe::{
    build_core_tags, classify_exe, core_replacement, exe_matches_declared_build,
    incompatible_enabled_plugins, read_game_exe, verify_core_exe,
};
use super::error::InstallerError;
use super::fs_util::{ensure_directory_if_present, io_error, path_exists, sha256_bytes};
use super::game_files::{install_game_files, plan_config_files, ConfigPlan};
use super::preconditions::require_update_core;
use super::report::CoreUpdateReport;
use super::staging::stage_package;
use super::transaction::Transaction;

/// Update RExtCore with a package of the same game baseline (spec §9.6).
///
/// Same-baseline only: the package must declare the `originalExeSha256` the
/// installed core targets. A package for another game build (for example after
/// a Steam update) is rejected with [`InstallerError::ExeBaselineChanged`];
/// cross-baseline updates are a separate feature. The installed version must
/// differ from the package version — the same version is
/// [`InstallerError::CoreUpdateSameVersion`] (reinstall / repair is the right
/// flow) — while a lower package version is an explicitly allowed downgrade.
///
/// The EXE baseline is resolved from the live executable (spec §9.6 step 3):
///
/// | current `rwr_game.exe` | update branch | EXE effect |
/// |---|---|---|
/// | managed modification for the installed original | active | re-patched from the pristine backup |
/// | pristine original (digest match) | disabled | untouched |
/// | pristine build (section fingerprint match) | disabled | untouched |
/// | anything else | — | [`InstallerError::ExeUnknown`] |
///
/// Every enabled sub-plugin is pre-checked against the package's
/// `rextcoreCompatVersion` before a byte is written; one incompatible entry
/// blocks the whole update and names the offenders (spec §9.6 steps 4–6). The
/// transaction backs up the old core directory, replaces its files, merges the
/// package defaults into the existing native configuration (§9.13) and leaves
/// `Configs/RExtCore`, `Logs/RExtCore` and `plugins.yaml` untouched (spec
/// §9.6 step 11 / step 12). An active core gets the canonical
/// `ogre_init.cfg`; a disabled core keeps its own loader configuration and
/// stays disabled (spec §9.6 last paragraph).
pub fn update_rext_core(
    game_dir: &Path,
    package_path: &Path,
) -> Result<CoreUpdateReport, InstallerError> {
    let package = validate_package(package_path)?;
    let manifest = package.manifest.clone();
    if manifest.kind != ManifestKind::Core {
        return Err(InstallerError::PackageNotCore {
            kind: manifest.kind,
        });
    }
    if manifest.name != "RExtCore" || manifest.entry_dll != "RExtCore.dll" {
        return Err(InstallerError::CoreIdentityInvalid {
            name: manifest.name.clone(),
            entry_dll: manifest.entry_dll.clone(),
        });
    }

    let view = read_installed_view(game_dir)?;
    let core = require_update_core(&view)?;
    // A same-version package is a repair reinstall, matching the install
    // command's semantics: rerunning the full update flow is idempotent for
    // the core directory (files replace to the same content, user config and
    // plugins.yaml untouched), so it no longer errors (user feedback: the
    // "install from file" path already accepted the same version).
    let installed_original = core.original_info.original_exe_sha256;
    let new_original = manifest.original_info.original_exe_sha256;
    if installed_original != new_original {
        return Err(InstallerError::ExeBaselineChanged {
            installed: installed_original,
            declared: new_original,
            backup: None,
        });
    }

    // §9.6 steps 4–6: no write may happen before every enabled sub-plugin is
    // known to stay compatible with the new core.
    let incompatible = incompatible_enabled_plugins(&view, &manifest)?;
    if !incompatible.is_empty() {
        return Err(InstallerError::CoreUpdateIncompatiblePlugins {
            plugins: incompatible,
        });
    }

    let patch = core_replacement(&manifest)?;
    // The packager ships `patchedSectionFingerprint: null`; the backfilled
    // value of the installed manifest describes the same game build, so it is
    // the fallback identity basis (§8.2 rule 6).
    let declared_fingerprint = patch
        .patched_section_fingerprint
        .or(core_replacement(core)?.patched_section_fingerprint);
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;
    let writes = patch
        .writes
        .iter()
        .map(|write| (write.foa, write.bytes.clone()))
        .collect::<Vec<_>>();

    // §9.6 step 3: the live EXE selects the branch. A managed modification is
    // re-patched from the pristine backup (the live file itself may be
    // corrupted); the pristine build is the disabled state.
    let active = match classify_exe(&exe_bytes, new_original)? {
        ExeIdentity::Managed(tags) if tags.original_sha256_hash() == Some(new_original) => true,
        ExeIdentity::Managed(_) => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "managed EXE OriginalSha256 tag does not match the installed \
                         originalExeSha256"
                    .to_string(),
            })
        }
        ExeIdentity::Original => false,
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, new_original, declared_fingerprint) =>
        {
            // Fingerprint-basis pristine build (e.g. the shipped plugin test
            // tree, whose EXE digest differs from the declared original).
            false
        }
        ExeIdentity::Unknown => {
            return Err(InstallerError::ExeUnknown {
                path: GAME_EXE_REL.to_string(),
                detail: "no known original hash, no complete VERSIONINFO tags, and the \
                         section fingerprint does not match the declared \
                         patchedSectionFingerprint"
                    .to_string(),
            })
        }
    };

    let (exe_out, section_fingerprint) = if active {
        // §9.6 steps 3 and 8: the pristine backup is the patch input, never
        // the live executable.
        let backup_path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
        let baseline = fs::read(&backup_path).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => InstallerError::OriginalBackupMissing {
                path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            },
            _ => io_error(format!("read {}", backup_path.display()), error),
        })?;
        if !exe_matches_declared_build(&baseline, new_original, declared_fingerprint) {
            let actual = Sha256Hex::from_bytes(sha256_bytes(&baseline));
            return Err(InstallerError::ExeBaselineChanged {
                installed: installed_original,
                declared: new_original,
                backup: Some(actual),
            });
        }
        let patched = apply_patch(&baseline, &writes)?;
        let fingerprint = section_fingerprint(&patched)?;
        if let Some(expected) = patch.patched_section_fingerprint {
            if expected != fingerprint {
                return Err(InstallerError::FingerprintMismatch {
                    expected,
                    actual: fingerprint,
                });
            }
        }
        let tags = build_core_tags(&manifest, fingerprint);
        let exe_final = add_version_resource(&patched, &tags)?;
        (Some((exe_final, tags)), fingerprint)
    } else {
        // §9.6 last paragraph: a disabled core keeps its EXE. The patch is
        // applied in memory only, so the new manifest can be backfilled with
        // the patched-build fingerprint.
        let patched = apply_patch(&exe_bytes, &writes)?;
        let fingerprint = section_fingerprint(&patched)?;
        if let Some(expected) = patch.patched_section_fingerprint {
            if expected != fingerprint {
                return Err(InstallerError::FingerprintMismatch {
                    expected,
                    actual: fingerprint,
                });
            }
        }
        (None, fingerprint)
    };

    let mut transaction = Transaction::begin(game_dir)?;
    let staged = stage_package(&transaction, package_path, &manifest)?;
    let backfilled = backfill_patched_section_fingerprint(
        &staged.manifest_bytes,
        GAME_EXE_REL,
        &section_fingerprint,
    )?;
    let backfilled_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backfilled));

    // §9.6 step 11: a disabled core keeps its own loader configuration byte
    // for byte; the canonical active content is written further below.
    let preserved_ogre = if active {
        None
    } else {
        let ogre_path = game_dir.join(OGRE_INIT_CFG_REL);
        match fs::read(&ogre_path) {
            Ok(bytes) => Some(bytes),
            Err(error) if error.kind() == io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(format!("read {}", ogre_path.display()), error)),
        }
    };

    // §9.6 step 7: the whole old core directory is backed up and removed by
    // this same transaction, so a late failure restores it exactly.
    if path_exists(&game_dir.join(CORE_REL))? {
        transaction.delete_path(CORE_REL)?;
    }

    // The EXE is replaced first so a late failure exercises the full journal
    // rollback over an already written executable.
    if let Some((exe_final, _)) = &exe_out {
        let exe_staged = transaction.stage_bytes("updated/rwr_game.exe", exe_final)?;
        transaction.replace_file(
            GAME_EXE_REL,
            &exe_staged,
            Sha256Hex::from_bytes(sha256_bytes(exe_final)),
        )?;
    }
    for file in &staged.files {
        if file.section == FileSection::Plugin {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        }
    }
    let ConfigPlan { .. } = plan_config_files(
        &mut transaction,
        game_dir,
        &manifest.name,
        manifest.version,
        &staged.files,
    )?;
    let manifest_staged = transaction.stage_bytes("updated/manifest.yaml", &backfilled)?;
    transaction.replace_file(
        &format!("{CORE_REL}/manifest.yaml"),
        &manifest_staged,
        backfilled_sha256,
    )?;
    let ogre_bytes = if active {
        Some(OGRE_INIT_CFG_CONTENT.to_vec())
    } else {
        preserved_ogre
    };
    if let Some(ogre_bytes) = ogre_bytes {
        let ogre_staged = transaction.stage_bytes("updated/ogre_init.cfg", &ogre_bytes)?;
        transaction.replace_file(
            OGRE_INIT_CFG_REL,
            &ogre_staged,
            Sha256Hex::from_bytes(sha256_bytes(&ogre_bytes)),
        )?;
    }

    // The runtime log directory lives outside the core directory and survives
    // the update (spec §9.6 step 11).
    let logs_dir_rel = format!("{LOGS_REL}/{}", manifest.name);
    ensure_directory_if_present(game_dir, &logs_dir_rel)?;
    transaction.create_dir(&logs_dir_rel)?;

    install_game_files(&mut transaction, game_dir, &manifest.name, &staged.files)?;
    transaction.commit()?;

    if let Some((_, tags)) = &exe_out {
        if let Err(cause) = verify_core_exe(&exe_path, new_original, tags, section_fingerprint) {
            return Err(transaction.rollback_after_commit(cause));
        }
    }
    let expected_status = if active {
        CoreStatus::Active
    } else {
        CoreStatus::Disabled
    };
    let status = match read_installed_view(game_dir) {
        Ok(updated) => updated.core.as_ref().and_then(|core| {
            let installed = core.manifest.as_ref()?;
            (core.status == expected_status && installed.version == manifest.version)
                .then_some(core.status)
        }),
        Err(cause) => return Err(transaction.rollback_after_commit(cause.into())),
    };
    let Some(status) = status else {
        return Err(
            transaction.rollback_after_commit(InstallerError::VerificationFailed {
                path: format!("{CORE_REL}/manifest.yaml"),
                expected: format!(
                    "installed RExtCore {} with status {expected_status:?}",
                    manifest.version
                ),
                actual: "installed state does not match the committed update".to_string(),
            }),
        );
    };

    let exe_sha256 = match &exe_out {
        Some((exe_final, _)) => Sha256Hex::from_bytes(sha256_bytes(exe_final)),
        None => Sha256Hex::from_bytes(sha256_bytes(&exe_bytes)),
    };
    Ok(CoreUpdateReport {
        from_version: core.version,
        to_version: manifest.version,
        status,
        exe_changed: active,
        exe_sha256,
        section_fingerprint,
        txid: transaction.txid().to_string(),
        backup_dir: transaction.backup_dir(),
    })
}
