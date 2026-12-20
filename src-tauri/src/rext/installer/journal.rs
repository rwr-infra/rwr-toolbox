use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::error::InstallerError;
use super::fs_util::{
    clear_readonly, copy_path_io, file_type_is_link, force_remove_path, hash_file, io_error,
    path_is_within, write_atomic,
};

/// Journal operation persisted before the commit starts (spec §9.3 step 5).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct JournalOperation {
    pub(super) target: String,
    pub(super) kind: JournalKind,
    pub(super) backup: Option<String>,
    pub(super) expected_sha256: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JournalKind {
    Replace,
    Delete,
}

/// Journal status. `Prepared` means commit may have started; `Committed` and
/// `RollbackFailed` are terminal. A successfully rolled back journal is
/// removed, so it has no status of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum JournalStatus {
    Prepared,
    Committed,
    RollbackFailed,
}

/// On-disk journal. `operations[].backup` is the pre-transaction state;
/// `operations[].kind` plus `expected_sha256` and `created_dirs` describe the
/// target state (spec §9.3).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Journal {
    pub(super) schema_version: u32,
    pub(super) txid: String,
    pub(super) status: JournalStatus,
    pub(super) created_dirs: Vec<String>,
    pub(super) operations: Vec<JournalOperation>,
}

// ---------------------------------------------------------------------------
// Journal rollback
// ---------------------------------------------------------------------------

pub(super) fn rollback_from_journal(
    game_dir: &Path,
    manager_dir: &Path,
    txid: &str,
) -> Result<(), Vec<String>> {
    let journal_path = manager_dir.join("journal").join(format!("{txid}.json"));
    let bytes = fs::read(&journal_path)
        .map_err(|error| vec![format!("read {}: {error}", journal_path.display())])?;
    let journal: Journal = serde_json::from_slice(&bytes)
        .map_err(|error| vec![format!("parse {}: {error}", journal_path.display())])?;
    if journal.txid != txid {
        return Err(vec![format!(
            "journal {} belongs to transaction {}",
            journal_path.display(),
            journal.txid
        )]);
    }
    let backup_root = manager_dir.join("backups").join(txid);
    let mut errors = Vec::new();

    for operation in journal.operations.iter().rev() {
        let target = game_dir.join(&operation.target);
        if let Some(backup) = &operation.backup {
            if let Err(error) = restore_backup(&backup_root.join(backup), &target) {
                errors.push(format!("restore {}: {error}", operation.target));
            }
        } else if matches!(operation.kind, JournalKind::Replace) {
            if let Err(error) = force_remove_path(&target) {
                errors.push(format!("remove {}: {error}", operation.target));
            }
        }
    }

    // A created directory must be kept only when it is a restored target or an
    // ancestor of one: removing an ancestor would delete restored content.
    // Created directories inside a restored target are new transaction output
    // and must be removed.
    let restored: Vec<String> = journal
        .operations
        .iter()
        .filter(|operation| operation.backup.is_some())
        .map(|operation| operation.target.to_lowercase())
        .collect();
    for relative in journal.created_dirs.iter().rev() {
        let lower = relative.to_lowercase();
        if restored.iter().any(|target| path_is_within(target, &lower)) {
            continue;
        }
        let path = game_dir.join(relative);
        if let Err(error) = force_remove_path(&path) {
            errors.push(format!("remove {relative}: {error}"));
        }
    }

    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

pub(super) fn update_journal_status(
    journal_path: &Path,
    status: JournalStatus,
) -> Result<(), InstallerError> {
    let bytes = fs::read(journal_path)
        .map_err(|error| io_error(format!("read {}", journal_path.display()), error))?;
    let mut journal: Journal =
        serde_json::from_slice(&bytes).map_err(|error| InstallerError::Io {
            context: format!("parse {}", journal_path.display()),
            message: error.to_string(),
        })?;
    journal.status = status;
    let bytes = serde_json::to_vec_pretty(&journal).map_err(|error| InstallerError::Io {
        context: format!("serialize {}", journal_path.display()),
        message: error.to_string(),
    })?;
    write_atomic(journal_path, &bytes)
}

pub(super) fn restore_backup(backup: &Path, target: &Path) -> io::Result<()> {
    let metadata = fs::symlink_metadata(backup)?;
    if metadata.is_dir() {
        return restore_directory_exact(backup, target);
    }
    // A failed same-volume rename leaves the old target untouched; restoring
    // identical content would only fail on read-only parents, so skip it.
    if same_file_content(backup, target)? {
        return Ok(());
    }
    force_remove_path(target)?;
    copy_path_io(backup, target)
}

/// Restore a directory as an exact copy of the backup: overwrite files, add
/// missing entries and delete target entries the backup does not contain.
fn restore_directory_exact(backup: &Path, target: &Path) -> io::Result<()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => force_remove_path(target)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    fs::create_dir_all(target)?;

    let source_names = fs::read_dir(backup)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<io::Result<HashSet<std::ffi::OsString>>>()?;
    for entry in fs::read_dir(target)? {
        let entry = entry?;
        if !source_names.contains(&entry.file_name()) {
            force_remove_path(&entry.path())?;
        }
    }

    for entry in fs::read_dir(backup)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type_is_link(&file_type) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!(
                    "refusing to follow symbolic link {}",
                    entry.path().display()
                ),
            ));
        }
        let destination = target.join(entry.file_name());
        if file_type.is_dir() {
            restore_directory_exact(&entry.path(), &destination)?;
            continue;
        }
        match fs::symlink_metadata(&destination) {
            Ok(metadata) => {
                if metadata.is_dir() || file_type_is_link(&metadata.file_type()) {
                    force_remove_path(&destination)?;
                } else {
                    clear_readonly(&destination, &metadata);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        fs::copy(entry.path(), &destination)?;
    }
    Ok(())
}

fn same_file_content(first: &Path, second: &Path) -> io::Result<bool> {
    let first_metadata = fs::symlink_metadata(first)?;
    let second_metadata = match fs::symlink_metadata(second) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error),
    };
    if !first_metadata.is_file()
        || !second_metadata.is_file()
        || first_metadata.len() != second_metadata.len()
    {
        return Ok(false);
    }
    Ok(hash_file(first)? == hash_file(second)?)
}
