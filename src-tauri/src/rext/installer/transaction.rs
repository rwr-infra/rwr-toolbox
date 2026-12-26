use std::fs;
use std::path::{Path, PathBuf};

use crate::rext::manifest::Sha256Hex;

use super::constants::{manager_dir, MANAGER_REL};
use super::error::InstallerError;
use super::fs_util::{
    ensure_directory_if_present, io_error, metadata_is_link, new_txid, validate_target_path,
};
use super::journal::{rollback_from_journal, update_journal_status, JournalStatus};

/// One target operation recorded in a transaction (spec §9.3 step 3).
#[derive(Debug, Clone)]
pub(super) struct TransactionOperation {
    /// Game relative target path.
    pub(super) target: String,
    pub(super) kind: OperationKind,
    /// Staged source file for replacements.
    pub(super) staged: Option<PathBuf>,
    /// Backup path relative to `backups/<txid>/`, when the target existed.
    pub(super) backup: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OperationKind {
    Replace { expected: Sha256Hex },
    Delete,
}

/// Generic same-volume install transaction (spec §9.3).
///
/// The caller stages payload files through [`Transaction::stage_bytes`], adds
/// replacement / deletion / directory operations, then commits. Any failure
/// after the journal is written restores the pre-transaction state and keeps
/// the journal plus backups for inspection.
pub struct Transaction {
    pub(super) game_dir: PathBuf,
    pub(super) manager_dir: PathBuf,
    pub(super) txid: String,
    pub(super) staging_dir: PathBuf,
    pub(super) journal_path: PathBuf,
    pub(super) operations: Vec<TransactionOperation>,
    pub(super) create_dirs: Vec<String>,
    pub(super) created_dirs: Vec<String>,
    pub(super) has_backups: bool,
    pub(super) committed: bool,
}

impl Transaction {
    /// Create the manager skeleton and a fresh staging directory.
    pub fn begin(game_dir: &Path) -> Result<Self, InstallerError> {
        let metadata = fs::symlink_metadata(game_dir)
            .map_err(|error| io_error(format!("stat {}", game_dir.display()), error))?;
        if metadata_is_link(&metadata) {
            return Err(InstallerError::SymlinkTarget {
                path: game_dir.display().to_string(),
            });
        }
        if !metadata.is_dir() {
            return Err(InstallerError::TargetConflict {
                path: game_dir.display().to_string(),
                detail: "game directory expected".to_string(),
            });
        }

        let manager = manager_dir(game_dir);
        for relative in [
            MANAGER_REL,
            "RExtPlugins/.rext-manager/staging",
            "RExtPlugins/.rext-manager/backups",
            "RExtPlugins/.rext-manager/journal",
        ] {
            ensure_directory_if_present(game_dir, relative)?;
            let path = game_dir.join(relative);
            fs::create_dir_all(&path)
                .map_err(|error| io_error(format!("create {}", path.display()), error))?;
        }

        let txid = new_txid();
        let staging_dir = manager.join("staging").join(&txid);
        fs::create_dir(&staging_dir)
            .map_err(|error| io_error(format!("create {}", staging_dir.display()), error))?;
        let journal_path = manager.join("journal").join(format!("{txid}.json"));

        Ok(Self {
            game_dir: game_dir.to_path_buf(),
            manager_dir: manager,
            txid,
            staging_dir,
            journal_path,
            operations: Vec::new(),
            create_dirs: Vec::new(),
            created_dirs: Vec::new(),
            has_backups: false,
            committed: false,
        })
    }

    /// Transaction id (timestamp plus random suffix).
    pub fn txid(&self) -> &str {
        &self.txid
    }

    /// Staging root for this transaction.
    pub fn staging_dir(&self) -> &Path {
        &self.staging_dir
    }

    /// Backup root when at least one target was backed up.
    pub fn backup_dir(&self) -> Option<PathBuf> {
        self.has_backups
            .then(|| self.manager_dir.join("backups").join(&self.txid))
    }

    /// Write one package file into staging under its package relative path.
    pub fn stage_bytes(&self, relative: &str, bytes: &[u8]) -> Result<PathBuf, InstallerError> {
        validate_target_path(relative)?;
        let staged = self
            .staging_dir
            .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = staged.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        }
        fs::write(&staged, bytes)
            .map_err(|error| io_error(format!("write {}", staged.display()), error))?;
        Ok(staged)
    }

    /// Copy an existing file into staging under its game relative path. Used
    /// for persistent backups whose content already lives on disk, so large
    /// game files are never buffered in memory.
    pub fn stage_file(&self, relative: &str, source: &Path) -> Result<PathBuf, InstallerError> {
        validate_target_path(relative)?;
        let staged = self
            .staging_dir
            .join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
        if let Some(parent) = staged.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
        }
        fs::copy(source, &staged)
            .map_err(|error| io_error(format!("stage {}", source.display()), error))?;
        Ok(staged)
    }

    /// Queue a file replacement. `expected` is verified after the commit.
    pub fn replace_file(
        &mut self,
        target: &str,
        staged: &Path,
        expected: Sha256Hex,
    ) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        let metadata = fs::symlink_metadata(staged)
            .map_err(|error| io_error(format!("stat {}", staged.display()), error))?;
        if !metadata.is_file() {
            return Err(InstallerError::TargetConflict {
                path: staged.display().to_string(),
                detail: "staged payload is not a regular file".to_string(),
            });
        }
        self.operations.push(TransactionOperation {
            target: target.to_string(),
            kind: OperationKind::Replace { expected },
            staged: Some(staged.to_path_buf()),
            backup: None,
        });
        Ok(())
    }

    /// Queue a file or directory deletion.
    pub fn delete_path(&mut self, target: &str) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        self.operations.push(TransactionOperation {
            target: target.to_string(),
            kind: OperationKind::Delete,
            staged: None,
            backup: None,
        });
        Ok(())
    }

    /// Ensure a directory exists after the commit (created dirs are removed on
    /// rollback when the transaction created them).
    pub fn create_dir(&mut self, target: &str) -> Result<(), InstallerError> {
        validate_target_path(target)?;
        self.create_dirs.push(target.to_string());
        Ok(())
    }

    /// Validate, back up, journal, commit and verify (spec §9.3 steps 2–8).
    pub fn commit(&mut self) -> Result<(), InstallerError> {
        self.created_dirs = self.plan_created_dirs()?;
        if let Err(error) = self.prepare_backups() {
            self.discard_preparation();
            return Err(error);
        }
        if let Err(error) = self.write_journal(JournalStatus::Prepared) {
            self.discard_preparation();
            return Err(error);
        }
        if let Err(error) = self.apply_operations() {
            return Err(self.fail_and_rollback(error));
        }
        if let Err(error) = self.verify_applied() {
            return Err(self.fail_and_rollback(error));
        }
        // The transaction is committed; a journal status write failure does not
        // make the installed files invalid, so it is best effort.
        let _ = self.write_journal(JournalStatus::Committed);
        self.discard_staging();
        self.committed = true;
        Ok(())
    }

    pub(super) fn rollback_after_commit(&self, cause: InstallerError) -> InstallerError {
        match rollback_from_journal(&self.game_dir, &self.manager_dir, &self.txid) {
            Ok(()) => {
                // The pre-transaction state is restored; the journal is no
                // longer needed. Backups stay as the provable evidence
                // required by the checkpoint acceptance.
                let _ = fs::remove_file(&self.journal_path);
                cause
            }
            Err(errors) => {
                let _ = update_journal_status(&self.journal_path, JournalStatus::RollbackFailed);
                InstallerError::TransactionRollback {
                    txid: self.txid.clone(),
                    source: Box::new(cause),
                    errors,
                }
            }
        }
    }

    fn fail_and_rollback(&self, cause: InstallerError) -> InstallerError {
        let error = self.rollback_after_commit(cause);
        self.discard_staging();
        error
    }

    fn discard_staging(&self) {
        let _ = fs::remove_dir_all(&self.staging_dir);
    }

    /// Clean up before the journal is written: no commit happened, so the
    /// staging tree and any partially created backup root are safe to remove.
    fn discard_preparation(&self) {
        self.discard_staging();
        let _ = fs::remove_dir_all(self.manager_dir.join("backups").join(&self.txid));
    }
}

impl Drop for Transaction {
    fn drop(&mut self) {
        if !self.committed {
            self.discard_staging();
        }
    }
}
