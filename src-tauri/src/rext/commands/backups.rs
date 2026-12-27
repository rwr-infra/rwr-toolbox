use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::rext::installer::BACKUPS_REL;

use super::error::SerializedError;
use super::process::ensure_game_dir_configured;

/// Resolve the persistent backup directory of one game directory (spec §9.12).
///
/// The folder is created by the first core install, so a missing directory is
/// a structured error instead of an empty OS folder being opened.
pub(super) fn backups_dir(game_dir: &str) -> Result<PathBuf, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    let backups = native_separators(&game_dir.join(BACKUPS_REL));
    if !backups.is_dir() {
        return Err(SerializedError::new(
            "rext.backups_missing",
            "§9.12",
            "no backups directory yet; it is created on the first core install",
        ));
    }
    Ok(backups)
}

/// Rebuild a path with platform separators.
///
/// `BACKUPS_REL` embeds forward slashes and `Path::join` keeps them as-is.
/// Windows Explorer receives the path as a command line argument, treats a
/// mixed-separator path as invalid and opens the user profile directory
/// instead — normalize before handing any path to the OS shell.
pub(super) fn native_separators(path: &Path) -> PathBuf {
    crate::utils::native_separators(path)
}

/// Result of one backup retention pass (TASK #2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PruneReport {
    /// Transaction backup directories removed by this pass (full paths).
    pub pruned: Vec<String>,
    /// Transaction backup directories that could not be removed. The pass
    /// keeps going and reports them instead of failing the command.
    pub failed: Vec<String>,
    /// Transaction backup directories left under the backups root.
    pub remaining: usize,
}

/// Directories under the backups root that are not transactions and must
/// never be pruned: `original/` holds the pristine EXE baseline (spec §8.5
/// step 3) and `game-files/` holds the overwritten game-file backups an
/// uninstall restores (spec §9.12 step 3). Compared case-insensitively because
/// Windows paths are.
const PROTECTED_BACKUP_DIRS: [&str; 2] = ["original", "game-files"];

/// Smallest retention limit a prune honors.
///
/// The settings UI enforces 5, but the command is a separate entry point: a
/// limit below 1 would otherwise delete every transaction backup, including
/// the one just written by the mutation that triggered the pass.
const BACKUP_LIMIT_FLOOR: u32 = 1;

/// Gather the transaction backup directories of one backups root.
///
/// Every immediate subdirectory except [`PROTECTED_BACKUP_DIRS`] is a
/// candidate. An entry whose metadata cannot be read is skipped: without a
/// modification time it cannot be ordered, and deleting it blind could discard
/// the newest backup.
fn collect_backup_candidates(backups: &Path) -> Vec<(PathBuf, SystemTime)> {
    let entries = match fs::read_dir(backups) {
        Ok(entries) => entries,
        // Callers check `is_dir`; a racing removal just leaves nothing to do.
        Err(_) => return Vec::new(),
    };
    let mut candidates = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if PROTECTED_BACKUP_DIRS
            .iter()
            .any(|protected| name.eq_ignore_ascii_case(protected))
        {
            continue;
        }
        let path = entry.path();
        // `symlink_metadata` never follows a link: a symlinked directory is
        // not a transaction backup and must not be deleted through.
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(_) => continue,
        };
        if !metadata.is_dir() {
            continue;
        }
        if let Ok(modified) = metadata.modified() {
            candidates.push((path, modified));
        }
    }
    candidates
}

/// Remove the oldest `candidates` so at most `limit` remain.
///
/// Directory modification time is the only usable recency signal: transaction
/// ids embed a random hash and do not sort chronologically. Ties break on the
/// path so a pass is repeatable. A failed removal does not abort the pass; the
/// path is collected in the second list instead and still counts as remaining.
pub(super) fn prune_oldest(
    candidates: &[(PathBuf, SystemTime)],
    limit: usize,
) -> (Vec<String>, Vec<String>) {
    let mut ordered: Vec<&(PathBuf, SystemTime)> = candidates.iter().collect();
    ordered.sort_by(|(first_path, first_time), (second_path, second_time)| {
        first_time
            .cmp(second_time)
            .then_with(|| first_path.cmp(second_path))
    });

    let excess = ordered.len().saturating_sub(limit);
    let mut pruned = Vec::new();
    let mut failed = Vec::new();
    for (path, _) in ordered.into_iter().take(excess) {
        match fs::remove_dir_all(path) {
            Ok(()) => pruned.push(path.display().to_string()),
            Err(_) => failed.push(path.display().to_string()),
        }
    }
    (pruned, failed)
}

/// Enforce the transaction backup retention limit of one game directory
/// (TASK #2).
///
/// Unlike [`backups_dir`], a missing backups root is not an error: it is
/// created by the first mutation, so an unconfigured directory simply has
/// nothing to prune.
pub(super) fn prune_backups(game_dir: &str, limit: u32) -> Result<PruneReport, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    let backups = game_dir.join(BACKUPS_REL);
    if !backups.is_dir() {
        return Ok(PruneReport {
            pruned: Vec::new(),
            failed: Vec::new(),
            remaining: 0,
        });
    }

    let candidates = collect_backup_candidates(&backups);
    let effective_limit = usize::try_from(limit.max(BACKUP_LIMIT_FLOOR)).unwrap_or(usize::MAX);
    let (pruned, failed) = prune_oldest(&candidates, effective_limit);
    Ok(PruneReport {
        remaining: candidates.len() - pruned.len(),
        pruned,
        failed,
    })
}
