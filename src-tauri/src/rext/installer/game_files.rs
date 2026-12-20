use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use yaml_rust2::yaml::Hash;
use yaml_rust2::{Yaml, YamlEmitter, YamlLoader};

use crate::rext::compat::StrictVersion;
use crate::rext::manifest::{FileEntry, FileSection, Sha256Hex};

use super::constants::{CONFIGS_REL, DEFAULTS_REL, GAME_FILE_BACKUP_ROOT_REL};
use super::error::InstallerError;
use super::fs_util::{
    ensure_ancestors_are_directories, hash_file, io_error, path_exists, sha256_bytes,
};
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
    /// Existing targets rewritten because the package defaults added keys.
    pub(super) merged: Vec<String>,
    /// Existing targets left byte-identical.
    pub(super) preserved: Vec<String>,
}

/// Queue §9.13 configuration handling for every `payload/config` file.
///
/// The native template is always recorded under
/// `.rext-manager/defaults/<name>/<version>/`; the user target is only copied
/// when it does not exist yet. An existing YAML target is deep-merged with the
/// new package defaults so keys the user deleted or never had are backfilled
/// while every user value wins; unmergeable targets stay byte-identical.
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
            // §9.13: the user target wins, but keys it is missing are
            // backfilled from the package defaults.
            match merged_config_bytes(&file.target, &file.staged, &config_target)? {
                Some(bytes) => {
                    let staged =
                        transaction.stage_bytes(&format!("merged/{}", file.target), &bytes)?;
                    transaction.replace_file(
                        &file.target,
                        &staged,
                        Sha256Hex::from_bytes(sha256_bytes(&bytes)),
                    )?;
                    plan.merged.push(file.target.clone());
                }
                None => plan.preserved.push(file.target.clone()),
            }
        } else {
            transaction.replace_file(&file.target, &file.staged, file.sha256)?;
            plan.installed.push(file.target.clone());
        }
    }
    Ok(plan)
}

/// Compute the backfilled bytes for an existing YAML configuration target.
///
/// Returns `None` when the target must stay untouched: a non-YAML extension,
/// unreadable or unparseable YAML on either side, multiple documents, a merge
/// that adds no structure (idempotence keeps comments on reinstalls), or a
/// merged document the emitter cannot render. Mappings merge recursively, keys
/// only present in the defaults are backfilled, keys only present in the user
/// file are kept, and every other pairing (scalars, sequences) keeps the user
/// value. An empty user document is treated as an empty mapping while the
/// defaults hold keys, so a blanked config file is fully backfilled.
///
/// Anchors and aliases are resolved by `yaml-rust2` before the merge and
/// [`YamlEmitter`] writes the expanded form, so a rewrite duplicates an
/// aliased subtree inline. That happens only on the single rewrite that
/// backfills keys; a file needing no backfill is never rewritten.
fn merged_config_bytes(
    target: &str,
    defaults: &Path,
    existing: &Path,
) -> Result<Option<Vec<u8>>, InstallerError> {
    if !has_yaml_extension(target) {
        return Ok(None);
    }
    let defaults_bytes = fs::read(defaults)
        .map_err(|error| io_error(format!("read {}", defaults.display()), error))?;
    let existing_bytes = fs::read(existing)
        .map_err(|error| io_error(format!("read {}", existing.display()), error))?;
    let (Ok(defaults_text), Ok(existing_text)) = (
        std::str::from_utf8(&defaults_bytes),
        std::str::from_utf8(&existing_bytes),
    ) else {
        return Ok(None);
    };
    let (Ok(defaults_documents), Ok(existing_documents)) = (
        YamlLoader::load_from_str(defaults_text),
        YamlLoader::load_from_str(existing_text),
    ) else {
        return Ok(None);
    };
    let [defaults_document] = defaults_documents.as_slice() else {
        return Ok(None);
    };
    if defaults_document.is_badvalue() {
        return Ok(None);
    }
    // A blank user file parses as no document, a bare `---` as a null
    // placeholder; both are an empty mapping to backfill.
    let existing_document = match existing_documents.as_slice() {
        [] => None,
        [document] => Some(document),
        _ => return Ok(None),
    };
    let mut merged_document = match existing_document {
        None | Some(Yaml::BadValue | Yaml::Null) => {
            // Seed the merge from an empty mapping so the package defaults are
            // written instead of leaving the user file blank.
            if !matches!(defaults_document, Yaml::Hash(map) if !map.is_empty()) {
                return Ok(None);
            }
            Yaml::Hash(Hash::new())
        }
        Some(document) => document.clone(),
    };
    backfill_yaml(&mut merged_document, defaults_document);

    // The in-memory structural diff decides whether to write: a merge that
    // adds nothing never rewrites the user file (comments survive reinstalls),
    // and a successful merge is not discarded because of an emitter round-trip
    // quirk.
    if existing_document.is_some_and(|document| merged_document == *document) {
        return Ok(None);
    }

    let mut emitted = String::new();
    if YamlEmitter::new(&mut emitted)
        .dump(&merged_document)
        .is_err()
    {
        return Ok(None);
    }
    let Ok(reloaded) = YamlLoader::load_from_str(&emitted) else {
        return Ok(None);
    };
    // The bytes we are about to write must read back as the merged structure
    // (e.g. an alias expansion must still be valid YAML).
    if !matches!(reloaded.as_slice(), [document] if *document == merged_document) {
        return Ok(None);
    }
    Ok(Some(emitted.into_bytes()))
}

/// `true` for a `.yaml` / `.yml` target (ASCII case insensitive).
fn has_yaml_extension(target: &str) -> bool {
    Path::new(target)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("yaml") || extension.eq_ignore_ascii_case("yml")
        })
}

/// Backfill every key `user` is missing; mappings recurse, everything else
/// keeps the user node.
fn backfill_yaml(user: &mut Yaml, defaults: &Yaml) {
    let Yaml::Hash(user_map) = user else {
        return;
    };
    let Yaml::Hash(default_map) = defaults else {
        return;
    };
    for (key, default_value) in default_map {
        if let Some(user_value) = user_map.get_mut(key) {
            backfill_yaml(user_value, default_value);
        } else {
            user_map.insert(key.clone(), default_value.clone());
        }
    }
}
