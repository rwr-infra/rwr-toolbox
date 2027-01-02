use std::io;
use std::path::{Path, PathBuf};

use crate::rext::compat::StrictVersion;
use crate::rext::manifest::{FileEntry, FileSection};

use super::constants::{CONFIGS_REL, DEFAULTS_REL, GAME_FILE_BACKUP_ROOT_REL};
use super::error::InstallerError;
use super::fs_util::{ensure_ancestors_are_directories, hash_file, io_error, path_exists};
use super::report::{GameFileInstall, GameFileOutcome};
use super::staging::StagedFile;
use super::transaction::Transaction;

/// Record `gameFiles` backups and queue their installation (spec §9.8 step 8).
///
/// Every target that is overwritten and has no recorded original yet is copied
/// to `<manager>/backups/game-files/<owner>/<target>` inside the same
/// transaction, so an uninstall can restore it (spec §9.12 step 3). Targets
/// created by the install have no backup and are deleted on uninstall.
pub(super) fn install_game_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    owner: &str,
    staged_files: &[StagedFile],
) -> Result<Vec<GameFileInstall>, InstallerError> {
    let mut installed = Vec::new();
    for file in staged_files
        .iter()
        .filter(|file| file.section == FileSection::GameFiles)
    {
        ensure_ancestors_are_directories(game_dir, &file.target, true)?;
        let backup_rel = game_file_backup_rel(owner, &file.target);
        let target = game_dir.join(&file.target);
        let backup = game_dir.join(&backup_rel);
        let mut recorded_backup = None;
        if !path_exists(&backup)? && path_exists(&target)? {
            // Only the first overwrite records an original: a reinstall must
            // not replace the pristine pre-RExt file with our own payload.
            let staged_backup = transaction.stage_file(&backup_rel, &target)?;
            let original_hash = hash_file(&target)
                .map_err(|error| io_error(format!("read {}", target.display()), error))?;
            transaction.replace_file(&backup_rel, &staged_backup, original_hash)?;
            recorded_backup = Some(backup);
        } else if path_exists(&backup)? {
            recorded_backup = Some(backup);
        }
        transaction.replace_file(&file.target, &file.staged, file.sha256)?;
        installed.push(GameFileInstall {
            target: file.target.clone(),
            backup: recorded_backup,
        });
    }
    Ok(installed)
}

/// Resolve owned `gameFiles` on uninstall (spec §9.12 step 3).
///
/// Unchanged files get their recorded original back (or are deleted when the
/// install created them), modified files are kept and reported as conflicts,
/// and already deleted files are only recorded. The backup tree is dropped
/// once everything is resolved and kept while conflicts remain.
pub(super) fn uninstall_game_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    owner: &str,
    owned: &[FileEntry],
) -> Result<(Vec<GameFileOutcome>, Option<PathBuf>), InstallerError> {
    let mut outcomes = Vec::new();
    // Missing and conflict outcomes both leave the recorded originals as the
    // only recovery path, so the backup tree survives either (spec §9.12
    // step 3).
    let mut keep_backups = false;
    for entry in owned {
        let backup_rel = game_file_backup_rel(owner, &entry.target);
        let backup = game_dir.join(&backup_rel);
        let target = game_dir.join(&entry.target);
        let current = match hash_file(&target) {
            Ok(hash) => hash,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                keep_backups = true;
                outcomes.push(GameFileOutcome::Missing {
                    target: entry.target.clone(),
                });
                continue;
            }
            Err(error) => return Err(io_error(format!("read {}", target.display()), error)),
        };
        if current != entry.sha256 {
            keep_backups = true;
            outcomes.push(GameFileOutcome::Conflict {
                target: entry.target.clone(),
                expected_sha256: entry.sha256,
                actual_sha256: current,
            });
            continue;
        }
        if path_exists(&backup)? {
            let staged = transaction.stage_file(&entry.target, &backup)?;
            let restored_sha256 = hash_file(&backup)
                .map_err(|error| io_error(format!("read {}", backup.display()), error))?;
            transaction.replace_file(&entry.target, &staged, restored_sha256)?;
            outcomes.push(GameFileOutcome::Restored {
                target: entry.target.clone(),
                restored_sha256,
            });
        } else {
            transaction.delete_path(&entry.target)?;
            outcomes.push(GameFileOutcome::Removed {
                target: entry.target.clone(),
            });
        }
    }

    let backup_root_rel = format!("{GAME_FILE_BACKUP_ROOT_REL}/{owner}");
    let backup_root = game_dir.join(&backup_root_rel);
    if keep_backups {
        // Keep the recorded originals so the user can still recover them.
        Ok((outcomes, Some(backup_root)))
    } else {
        if path_exists(&backup_root)? {
            transaction.delete_path(&backup_root_rel)?;
        }
        Ok((outcomes, None))
    }
}

/// `<manager>/backups/game-files/<owner>/<target>` for one owned game file.
fn game_file_backup_rel(owner: &str, target: &str) -> String {
    format!("{GAME_FILE_BACKUP_ROOT_REL}/{owner}/{target}")
}

/// Configuration targets handled by [`plan_config_files`].
#[derive(Debug, Default)]
pub(super) struct ConfigPlan {
    /// Targets copied because they did not exist yet.
    pub(super) installed: Vec<String>,
    /// Existing targets left byte-identical.
    pub(super) preserved: Vec<String>,
}

/// Queue §9.13 configuration handling for every `payload/config` file.
///
/// The native template is always recorded under
/// `.rext-manager/defaults/<name>/<version>/`; the user target is only copied
/// when it does not exist yet. Existing user files are left byte-identical so
/// comments, formatting, key order, and third-party YAML parser compatibility
/// (for example avoiding `yaml-rust2`'s leading `---` marker and premature
/// schema-version backfills) are preserved.
pub(super) fn plan_config_files(
    transaction: &mut Transaction,
    game_dir: &Path,
    name: &str,
    version: StrictVersion,
    staged_files: &[StagedFile],
) -> Result<ConfigPlan, InstallerError> {
    let defaults_dir_rel = format!("{DEFAULTS_REL}/{name}/{version}");
    let config_root = format!("{CONFIGS_REL}/{name}");
    let mut plan = ConfigPlan::default();
    for file in staged_files
        .iter()
        .filter(|file| file.section == FileSection::Config)
    {
        let rest = file
            .target
            .strip_prefix(&format!("{config_root}/"))
            .ok_or_else(|| InstallerError::TargetConflict {
                path: file.target.clone(),
                detail: format!("configuration target is outside {config_root}"),
            })?;
        let defaults_target = format!("{defaults_dir_rel}/{rest}");
        ensure_ancestors_are_directories(game_dir, &defaults_target, true)?;
        transaction.replace_file(&defaults_target, &file.staged, file.sha256)?;

        let config_target = game_dir.join(&file.target);
        ensure_ancestors_are_directories(game_dir, &file.target, true)?;
        if path_exists(&config_target)? {
            plan.preserved.push(file.target.clone());
        } else {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
            plan.installed.push(file.target.clone());
        }
    }
    Ok(plan)
}
