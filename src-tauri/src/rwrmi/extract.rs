use anyhow::Result as AnyhowResult;
use std::fs;
use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

use super::constants::{CHANGELOG_FILE, CONFIG_FILE, README_FILE};

/// Return the normalized target path of one archive entry, rejecting
/// traversal (`..`), absolute paths and Windows prefixes.
///
/// `enclosed_name()` normalizes `a/../b` to `b`, so an archive can still name
/// the same file through two different raw strings. Rejecting `..` keeps the
/// backup filter (`extractable_paths`) and the extractor (`extract_zip`) in
/// agreement about what will be written.
pub(super) fn safe_entry_path(name: &str, enclosed: Option<PathBuf>) -> Option<PathBuf> {
    let raw = Path::new(name);
    if raw.components().any(|part| {
        matches!(
            part,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    }) {
        return None;
    }
    enclosed
}

/// Stable slash-joined key for comparing archive entry paths with selection
/// strings across platforms. This is for comparisons only, never for
/// filesystem paths: on Unix a literal backslash in a filename must not turn
/// into a leading slash.
pub(super) fn selection_key(path: &Path) -> String {
    path.components()
        .map(|part| part.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

pub(super) fn is_safe_relative_path(path: &Path) -> bool {
    !path.is_absolute()
        && !path.components().any(|part| {
            matches!(
                part,
                Component::ParentDir | Component::RootDir | Component::Prefix(_)
            )
        })
}

/// Extract zip file to target path.
/// If `selected_files` is provided, only extracts files whose path is in the list.
pub(super) fn extract_zip(
    path: &str,
    target_path: &str,
    selected_files: Option<Vec<String>>,
) -> AnyhowResult<()> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;

    let selected_set: Option<std::collections::HashSet<String>> =
        selected_files.map(|v| v.into_iter().collect());

    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let raw_name = file.name().to_owned();

        // Skip directory entries in zip - we'll create them as needed for files.
        if raw_name.ends_with('/') {
            continue;
        }

        // Reject entries that escape the target directory: absolute paths,
        // Windows prefixes and `..` traversal (zip slip). `enclosed_name()`
        // normalizes `a/../b` to `b`, so reject `..` on the raw name before
        // accepting the normalized path.
        let Some(enclosed) = safe_entry_path(&raw_name, file.enclosed_name()) else {
            continue;
        };
        let file_name = selection_key(&enclosed);

        // Check if file is selected (when filtering is enabled).
        if let Some(ref set) = selected_set {
            if !set.contains(&file_name) {
                continue;
            }
        }

        // Skip metadata files.
        let file_path = Path::new(&file_name);
        if let Some(name) = file_path.file_name().and_then(|n| n.to_str()) {
            if name == README_FILE || name == CONFIG_FILE || name == CHANGELOG_FILE {
                continue;
            }
        }

        let outpath = Path::new(target_path).join(&enclosed);

        if let Some(p) = outpath.parent() {
            if !p.exists() {
                fs::create_dir_all(p)?;
            }
        }

        let mut outfile = fs::File::create(&outpath)?;
        io::copy(&mut file, &mut outfile)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;

            if let Some(mode) = file.unix_mode() {
                fs::set_permissions(&outpath, fs::Permissions::from_mode(mode))?;
            }
        }
    }

    Ok(())
}

/// The file paths `extract_zip` would write for an archive: non-directory
/// entries except the bundle metadata files (README / CONFIG / CHANGELOG).
pub(super) fn extractable_paths(path: &str) -> AnyhowResult<Vec<String>> {
    let file = File::open(path)?;
    let mut archive = zip::ZipArchive::new(file)?;
    let mut out = Vec::new();
    for i in 0..archive.len() {
        let entry = archive.by_index(i)?;
        let raw_name = entry.name().to_owned();
        if raw_name.ends_with('/') {
            continue;
        }
        // Reuse the extractor's path rule: normalized, and `..` entries are
        // rejected so the backup set matches exactly what extract_zip writes.
        let Some(enclosed) = safe_entry_path(&raw_name, entry.enclosed_name()) else {
            continue;
        };
        let file_name = enclosed
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or("");
        if file_name == README_FILE || file_name == CONFIG_FILE || file_name == CHANGELOG_FILE {
            continue;
        }
        out.push(selection_key(&enclosed));
    }
    Ok(out)
}
