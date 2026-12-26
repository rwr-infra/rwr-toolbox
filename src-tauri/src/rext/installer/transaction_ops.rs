use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;

use super::constants::JOURNAL_SCHEMA_VERSION;
use super::error::InstallerError;
use super::fs_util::{
    add_dir_chain, copy_backup, ensure_ancestors_are_directories, force_remove_path, hash_file,
    io_error, metadata_is_link, path_is_within, validate_target_path, write_atomic,
};
use super::journal::{Journal, JournalKind, JournalOperation, JournalStatus};
use super::transaction::{OperationKind, Transaction, TransactionOperation};

impl Transaction {
    /// Validate every operation target and reject case-insensitive duplicates
    /// and conflicting file / directory shapes.
    fn validate_operations(&self) -> Result<(), InstallerError> {
        let mut seen: HashSet<String> = HashSet::new();
        for operation in &self.operations {
            validate_target_path(&operation.target)?;
            let key = operation.target.to_lowercase();
            if !seen.insert(key.clone()) {
                return Err(InstallerError::TargetConflict {
                    path: operation.target.clone(),
                    detail: "target is listed more than once".to_string(),
                });
            }
            match operation.kind {
                OperationKind::Replace { .. } => {
                    ensure_ancestors_are_directories(&self.game_dir, &operation.target, true)?;
                }
                OperationKind::Delete => {
                    ensure_ancestors_are_directories(&self.game_dir, &operation.target, false)?;
                }
            }
        }
        for dir in &self.create_dirs {
            validate_target_path(dir)?;
            if !seen.insert(dir.to_lowercase()) {
                return Err(InstallerError::TargetConflict {
                    path: dir.clone(),
                    detail: "target is listed more than once".to_string(),
                });
            }
            ensure_ancestors_are_directories(&self.game_dir, dir, false)?;
        }

        // A replacement target may live below a deletion target (reinstall of
        // the plugin directory), but two deletions may not nest and a file
        // target may not be an ancestor of another file.
        let delete_targets: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        for (index, first) in delete_targets.iter().enumerate() {
            for second in delete_targets.iter().skip(index + 1) {
                if path_is_within(first, second) || path_is_within(second, first) {
                    return Err(InstallerError::TargetConflict {
                        path: first.clone(),
                        detail: format!("nested deletion also lists {second}"),
                    });
                }
            }
        }
        let replace_targets: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Replace { .. }))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        for (index, first) in replace_targets.iter().enumerate() {
            for second in replace_targets.iter().skip(index + 1) {
                if path_is_within(first, second) || path_is_within(second, first) {
                    return Err(InstallerError::TargetConflict {
                        path: first.clone(),
                        detail: format!(
                            "file target is nested inside another file target {second}"
                        ),
                    });
                }
            }
        }
        Ok(())
    }

    /// Directories that must exist for the commit, shallowest first.
    fn needed_dirs(&self) -> Vec<String> {
        let mut dirs: BTreeMap<String, (usize, String)> = BTreeMap::new();
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Replace { .. }) {
                if let Some((parent, _)) = operation.target.rsplit_once('/') {
                    if !parent.is_empty() {
                        add_dir_chain(&mut dirs, parent);
                    }
                }
            }
        }
        for dir in &self.create_dirs {
            add_dir_chain(&mut dirs, dir);
        }
        let mut entries: Vec<(usize, String)> = dirs.into_values().collect();
        entries.sort_by(|first, second| {
            first
                .0
                .cmp(&second.0)
                .then_with(|| first.1.to_lowercase().cmp(&second.1.to_lowercase()))
        });
        entries.into_iter().map(|(_, path)| path).collect()
    }

    /// Determine which directories the transaction has to create. Directories
    /// below a deletion target are recreated even when they exist now.
    pub(super) fn plan_created_dirs(&self) -> Result<Vec<String>, InstallerError> {
        self.validate_operations()?;
        let deleted: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        let mut created = Vec::new();
        for relative in self.needed_dirs() {
            let lower = relative.to_lowercase();
            let under_delete = deleted
                .iter()
                .any(|target| lower == *target || path_is_within(&lower, target));
            let path = self.game_dir.join(&relative);
            match fs::symlink_metadata(&path) {
                Ok(metadata) => {
                    if metadata_is_link(&metadata) {
                        return Err(InstallerError::SymlinkTarget {
                            path: path.display().to_string(),
                        });
                    }
                    if !metadata.is_dir() {
                        return Err(InstallerError::TargetConflict {
                            path: path.display().to_string(),
                            detail: "directory expected".to_string(),
                        });
                    }
                    if under_delete {
                        created.push(relative);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => created.push(relative),
                Err(error) => {
                    return Err(io_error(format!("stat {}", path.display()), error));
                }
            }
        }
        Ok(created)
    }

    /// Copy every target that will be overwritten or deleted (spec §9.3 step 4).
    pub(super) fn prepare_backups(&mut self) -> Result<(), InstallerError> {
        let deleted: Vec<String> = self
            .operations
            .iter()
            .filter(|operation| matches!(operation.kind, OperationKind::Delete))
            .map(|operation| operation.target.to_lowercase())
            .collect();
        let backup_root = self.manager_dir.join("backups").join(&self.txid);
        let mut has_backups = false;
        for operation in &mut self.operations {
            let target = self.game_dir.join(&operation.target);
            let exists = match fs::symlink_metadata(&target) {
                Ok(_) => true,
                Err(error) if error.kind() == io::ErrorKind::NotFound => false,
                Err(error) => {
                    return Err(io_error(format!("stat {}", target.display()), error));
                }
            };
            match operation.kind {
                OperationKind::Delete => {
                    if exists {
                        copy_backup(&backup_root, &operation.target, &target)?;
                        operation.backup = Some(operation.target.clone());
                        has_backups = true;
                    }
                }
                OperationKind::Replace { .. } => {
                    let lower = operation.target.to_lowercase();
                    let covered = deleted
                        .iter()
                        .any(|delete_target| path_is_within(&lower, delete_target));
                    if exists && !covered {
                        copy_backup(&backup_root, &operation.target, &target)?;
                        operation.backup = Some(operation.target.clone());
                        has_backups = true;
                    }
                }
            }
        }
        self.has_backups = has_backups;
        Ok(())
    }

    fn journal(&self, status: JournalStatus) -> Journal {
        Journal {
            schema_version: JOURNAL_SCHEMA_VERSION,
            txid: self.txid.clone(),
            status,
            created_dirs: self.created_dirs.clone(),
            operations: self
                .operations
                .iter()
                .map(|operation| JournalOperation {
                    target: operation.target.clone(),
                    kind: match operation.kind {
                        OperationKind::Replace { .. } => JournalKind::Replace,
                        OperationKind::Delete => JournalKind::Delete,
                    },
                    backup: operation.backup.clone(),
                    expected_sha256: match operation.kind {
                        OperationKind::Replace { expected } => Some(expected.to_string()),
                        OperationKind::Delete => None,
                    },
                })
                .collect(),
        }
    }

    pub(super) fn write_journal(&self, status: JournalStatus) -> Result<(), InstallerError> {
        let journal = self.journal(status);
        let bytes = serde_json::to_vec_pretty(&journal).map_err(|error| InstallerError::Io {
            context: format!("serialize journal {}", self.txid),
            message: error.to_string(),
        })?;
        write_atomic(&self.journal_path, &bytes)
    }

    pub(super) fn apply_operations(&self) -> Result<(), InstallerError> {
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Delete) {
                let target = self.game_dir.join(&operation.target);
                force_remove_path(&target)
                    .map_err(|error| io_error(format!("remove {}", target.display()), error))?;
            }
        }
        for relative in &self.created_dirs {
            let path = self.game_dir.join(relative);
            fs::create_dir_all(&path)
                .map_err(|error| io_error(format!("create {}", path.display()), error))?;
        }
        for operation in &self.operations {
            if matches!(operation.kind, OperationKind::Replace { .. }) {
                self.apply_replace(operation)?;
            }
        }
        Ok(())
    }

    fn apply_replace(&self, operation: &TransactionOperation) -> Result<(), InstallerError> {
        let staged = operation
            .staged
            .as_ref()
            .ok_or_else(|| InstallerError::Io {
                context: format!("resolve staged payload for {}", operation.target),
                message: "replacement has no staged source".to_string(),
            })?;
        let target = self.game_dir.join(&operation.target);
        let parent = target.parent().ok_or_else(|| InstallerError::Io {
            context: format!("resolve parent of {}", target.display()),
            message: "target has no parent directory".to_string(),
        })?;
        fs::create_dir_all(parent)
            .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        let file_name = target
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .ok_or_else(|| InstallerError::Io {
                context: format!("resolve file name of {}", target.display()),
                message: "target has no file name".to_string(),
            })?;
        let temp = parent.join(format!(".{file_name}.rext-tmp-{}", self.txid));
        let write_result = (|| -> io::Result<()> {
            let mut source = fs::File::open(staged)?;
            let mut destination = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)?;
            io::copy(&mut source, &mut destination)?;
            destination.sync_all()
        })();
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp);
            return Err(io_error(format!("write {}", temp.display()), error));
        }
        // `rename` replaces an existing file on the same volume on every
        // supported platform; a read-only target fails here and triggers the
        // journal rollback.
        if let Err(error) = fs::rename(&temp, &target) {
            let _ = fs::remove_file(&temp);
            return Err(io_error(format!("replace {}", target.display()), error));
        }
        Ok(())
    }

    /// Re-read and hash-verify every target (spec §9.3 step 7).
    pub(super) fn verify_applied(&self) -> Result<(), InstallerError> {
        for operation in &self.operations {
            let target = self.game_dir.join(&operation.target);
            match operation.kind {
                OperationKind::Replace { expected } => {
                    let actual = hash_file(&target)
                        .map_err(|error| io_error(format!("read {}", target.display()), error))?;
                    if actual != expected {
                        return Err(InstallerError::VerificationFailed {
                            path: operation.target.clone(),
                            expected: expected.to_string(),
                            actual: actual.to_string(),
                        });
                    }
                }
                OperationKind::Delete => {
                    // A reinstall deletes the plugin directory and then
                    // recreates it for the new files; only verify deletion
                    // when nothing is installed below the target.
                    let lower = operation.target.to_lowercase();
                    let recreated = self.operations.iter().any(|candidate| {
                        matches!(candidate.kind, OperationKind::Replace { .. })
                            && path_is_within(&candidate.target.to_lowercase(), &lower)
                    }) || self
                        .created_dirs
                        .iter()
                        .any(|dir| path_is_within(&dir.to_lowercase(), &lower));
                    if recreated {
                        continue;
                    }
                    match fs::symlink_metadata(&target) {
                        Ok(_) => {
                            return Err(InstallerError::VerificationFailed {
                                path: operation.target.clone(),
                                expected: "absent".to_string(),
                                actual: "present".to_string(),
                            })
                        }
                        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                        Err(error) => {
                            return Err(io_error(format!("stat {}", target.display()), error));
                        }
                    }
                }
            }
        }
        for relative in &self.created_dirs {
            let path = self.game_dir.join(relative);
            if !path.is_dir() {
                return Err(InstallerError::VerificationFailed {
                    path: relative.clone(),
                    expected: "directory".to_string(),
                    actual: "missing".to_string(),
                });
            }
        }
        Ok(())
    }
}
