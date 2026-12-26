use anyhow::Result as AnyhowResult;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use super::backup::{backup, backup_to};
use super::extract::{extract_zip, extractable_paths, is_safe_relative_path};

static NEXT_ARCHIVE_SNAPSHOT: AtomicU64 = AtomicU64::new(0);

/// A private copy of an archive used for both backup enumeration and
/// extraction, so a concurrent change to the Workshop file cannot make the
/// backup set differ from what is extracted.
struct ArchiveSnapshot {
    path: PathBuf,
}

impl Drop for ArchiveSnapshot {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

fn snapshot_archive(archive: &Path) -> AnyhowResult<ArchiveSnapshot> {
    let mut path = std::env::temp_dir();
    path.push(format!(
        "rwr-toolbox-rwrmi-{}-{}.zip",
        std::process::id(),
        NEXT_ARCHIVE_SNAPSHOT.fetch_add(1, Ordering::Relaxed)
    ));
    if let Err(error) = fs::copy(archive, &path) {
        let _ = fs::remove_file(&path);
        return Err(error.into());
    }
    Ok(ArchiveSnapshot { path })
}

/// Back up the files an item's archive would overwrite, then extract it.
///
/// `backup_roots` lets tests point the backup at a temp directory; the command
/// passes `None` to use the user's cache/data dirs.
pub(super) fn install_workshop_item_at(
    item_path: &Path,
    target_path: &str,
    backup_roots: Option<(&Path, &Path)>,
) -> Result<String, String> {
    if !item_path.is_dir() {
        return Err("rwrmi.item_missing".to_string());
    }
    if !Path::new(target_path).is_dir() {
        return Err("rwrmi.target_missing".to_string());
    }

    // The item must ship one installable archive; an unpacked `media/` tree is
    // not an installer source any more (see `scan_workshop_items`).
    let Some(archive) = crate::steam_library::root_rwr_archive_pub(item_path) else {
        return Err("rwrmi.no_archive".to_string());
    };
    let snapshot = snapshot_archive(&archive).map_err(|error| error.to_string())?;
    let archive = snapshot.path.to_string_lossy().into_owned();

    // Back up the files this install would overwrite first, so a bad install
    // stays rollbackable (`recover_backup` restores the backup zip). The old
    // `media/` copy path did the same before the archive-only switch.
    let existing: Vec<String> = extractable_paths(&archive)
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|relative| {
            let path = Path::new(relative);
            is_safe_relative_path(path) && Path::new(target_path).join(path).is_file()
        })
        .collect();
    if !existing.is_empty() {
        let result = match backup_roots {
            Some((prefix_path, backup_file)) => {
                backup_to(prefix_path, backup_file, existing, target_path)
            }
            None => backup(&archive, existing, target_path),
        };
        result.map_err(|error| error.to_string())?;
    }

    extract_zip(&archive, target_path, None).map_err(|error| error.to_string())?;
    Ok(Path::new(target_path)
        .join("media")
        .to_string_lossy()
        .into_owned())
}
