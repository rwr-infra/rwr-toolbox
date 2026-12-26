use std::path::Path;

use crate::rext::manifest::{
    backfill_patched_section_fingerprint, FileSection, ManifestKind, Sha256Hex,
};
use crate::rext::package::validate_package;
use crate::rext::patch::apply_patch;
use crate::rext::pe::{section_fingerprint, ExeIdentity};
use crate::rext::state::{read_installed_view, render_plugins_yaml, CoreStatus};
use crate::rext::versioninfo::add_version_resource;

use super::constants::{
    CORE_REL, GAME_EXE_REL, LOGS_REL, OGRE_INIT_CFG_CONTENT, OGRE_INIT_CFG_REL,
    ORIGINAL_EXE_BACKUP_REL, PLUGINS_YAML_REL,
};
use super::core_exe::{
    build_core_tags, check_reinstall_only, classify_exe, core_replacement,
    exe_matches_declared_build, persist_original_backup, read_game_exe, read_original_backup,
    verify_core_exe,
};
use super::error::InstallerError;
use super::fs_util::{ensure_directory_if_present, path_exists, sha256_bytes};
use super::game_files::{install_game_files, plan_config_files, ConfigPlan};
use super::report::CoreInstallReport;
use super::staging::stage_package;
use super::transaction::Transaction;

// ---------------------------------------------------------------------------
// RExtCore lifecycle (spec §9.4–§9.7)
//
// RExtCore update (spec §9.6) is deliberately not implemented here: it needs
// coordinated old/new package fixtures and belongs to the real-game validation
// phase. Installing over an existing core is only allowed as a same-version,
// same-original reinstall; anything else is rejected up front.
// ---------------------------------------------------------------------------

/// Install RExtCore from a `kind: core` package (spec §9.4).
///
/// Steps: classify the current EXE (§8.5) and pick the patch baseline, apply
/// `patchInfo` (§8.2), write the four VERSIONINFO tags (§8.4), backfill the
/// §8.3 fingerprint into the installed manifest, install the core files,
/// generate `ogre_init.cfg` (§5.1) and create an empty `plugins.yaml` on first
/// install (§9.4 step 12). Everything goes through one [`Transaction`].
pub fn install_rext_core(
    game_dir: &Path,
    package_path: &Path,
) -> Result<CoreInstallReport, InstallerError> {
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
    let installed_core = check_reinstall_only(game_dir, &manifest)?;

    let original_sha256 = manifest.original_info.original_exe_sha256;
    let exe_path = game_dir.join(GAME_EXE_REL);
    let exe_bytes = read_game_exe(game_dir)?;
    // §9.4 steps 5–7: patch, tags, fingerprint. Fetched before the identity
    // match so the fingerprint-basis branch can use the declared value.
    let patch = core_replacement(&manifest)?;
    // The packager ships the core manifest with `patchedSectionFingerprint:
    // null`; the backfilled value lives in the installed manifest, so a
    // repair reinstall over an existing tree falls back to that record.
    let declared_fingerprint = patch.patched_section_fingerprint.or_else(|| {
        installed_core
            .as_ref()
            .and_then(|installed| core_replacement(installed).ok())
            .and_then(|replacement| replacement.patched_section_fingerprint)
    });
    let identity = classify_exe(&exe_bytes, original_sha256)?;
    let (baseline, write_original_backup) = match identity {
        ExeIdentity::Original => {
            // Guard against `identify_exe` semantics drifting: the original
            // branch must hash to `originalExeSha256` before anything writes.
            let actual = Sha256Hex::from_bytes(sha256_bytes(&exe_bytes));
            if actual != original_sha256 {
                return Err(InstallerError::VerificationFailed {
                    path: GAME_EXE_REL.to_string(),
                    expected: original_sha256.to_string(),
                    actual: actual.to_string(),
                });
            }
            (exe_bytes.clone(), true)
        }
        ExeIdentity::Managed(tags) => {
            if tags.original_sha256_hash() != Some(original_sha256) {
                return Err(InstallerError::ExeUnknown {
                    path: GAME_EXE_REL.to_string(),
                    detail: "managed EXE OriginalSha256 tag does not match the package \
                             originalExeSha256"
                        .to_string(),
                });
            }
            (
                read_original_backup(game_dir, original_sha256, declared_fingerprint)?,
                false,
            )
        }
        ExeIdentity::Unknown
            if exe_matches_declared_build(&exe_bytes, original_sha256, declared_fingerprint) =>
        {
            // The digest does not match `originalExeSha256` and there are no
            // VERSIONINFO tags, but the §8.3 section fingerprint equals the
            // declared `patchedSectionFingerprint` — the pristine build the
            // patch table targets (e.g. the shipped plugin test tree). The
            // untagged build becomes the patch baseline and the backup.
            (exe_bytes.clone(), true)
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
    let tags = build_core_tags(&manifest, section_fingerprint);
    let exe_out = add_version_resource(&patched, &tags)?;

    // §9.4 step 7: backfill `patchedSectionFingerprint` into the installed
    // manifest, keeping comments and layout (§8.2 rule 6).
    // §8.5 step 3: the pristine EXE backup is deliberately written *outside*
    // the transaction journal — a rollback must never delete the only copy of
    // the original executable.
    if write_original_backup {
        persist_original_backup(game_dir, &baseline, original_sha256, declared_fingerprint)?;
    }
    let mut transaction = Transaction::begin(game_dir)?;
    let staged = stage_package(&transaction, package_path, &manifest)?;
    let backfilled = backfill_patched_section_fingerprint(
        &staged.manifest_bytes,
        GAME_EXE_REL,
        &section_fingerprint,
    )?;
    let backfilled_sha256 = Sha256Hex::from_bytes(sha256_bytes(&backfilled));

    // A reinstall replaces the whole core directory (spec §9.4 step 13).
    if path_exists(&game_dir.join(CORE_REL))? {
        transaction.delete_path(CORE_REL)?;
    }

    // The EXE is replaced first so a late failure exercises the full journal
    // rollback over an already written executable.
    let exe_staged = transaction.stage_bytes("installed/rwr_game.exe", &exe_out)?;
    transaction.replace_file(
        GAME_EXE_REL,
        &exe_staged,
        Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
    )?;

    for file in &staged.files {
        if file.section == FileSection::Plugin {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        }
    }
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

    let manifest_staged = transaction.stage_bytes("installed/manifest.yaml", &backfilled)?;
    transaction.replace_file(
        &format!("{CORE_REL}/manifest.yaml"),
        &manifest_staged,
        backfilled_sha256,
    )?;
    let ogre_staged = transaction.stage_bytes("installed/ogre_init.cfg", OGRE_INIT_CFG_CONTENT)?;
    transaction.replace_file(
        OGRE_INIT_CFG_REL,
        &ogre_staged,
        Sha256Hex::from_bytes(sha256_bytes(OGRE_INIT_CFG_CONTENT)),
    )?;

    // §9.4 step 12: an empty `plugins.yaml` on first install only.
    let plugins_yaml_created = !path_exists(&game_dir.join(PLUGINS_YAML_REL))?;
    if plugins_yaml_created {
        let content = render_plugins_yaml(&[]);
        let staged_yaml = transaction.stage_bytes("installed/plugins.yaml", content.as_bytes())?;
        transaction.replace_file(
            PLUGINS_YAML_REL,
            &staged_yaml,
            Sha256Hex::from_bytes(sha256_bytes(content.as_bytes())),
        )?;
    }

    // §9.4 step 10.
    let logs_dir_rel = format!("{LOGS_REL}/{}", manifest.name);
    ensure_directory_if_present(game_dir, &logs_dir_rel)?;
    transaction.create_dir(&logs_dir_rel)?;

    let game_files = install_game_files(&mut transaction, game_dir, &manifest.name, &staged.files)?;
    transaction.commit()?;

    // §9.3 step 7 plus the §9.4 acceptance: the written EXE must classify as a
    // managed modification carrying exactly the written tags.
    if let Err(cause) = verify_core_exe(&exe_path, original_sha256, &tags, section_fingerprint) {
        return Err(transaction.rollback_after_commit(cause));
    }
    let status = match read_installed_view(game_dir) {
        Ok(view) => view
            .core
            .map(|core| core.status)
            .unwrap_or(CoreStatus::Installed),
        Err(cause) => return Err(transaction.rollback_after_commit(cause.into())),
    };

    Ok(CoreInstallReport {
        name: manifest.name.clone(),
        version: manifest.version,
        status,
        txid: transaction.txid().to_string(),
        core_dir: game_dir.join(CORE_REL),
        exe_path,
        exe_sha256: Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
        section_fingerprint,
        original_backup: game_dir.join(ORIGINAL_EXE_BACKUP_REL),
        ogre_init_path: game_dir.join(OGRE_INIT_CFG_REL),
        plugins_yaml_created,
        config_installed,
        config_merged,
        config_preserved,
        game_files,
        backup_dir: transaction.backup_dir(),
    })
}
