//! Utility functions for RWR toolbox
//!
//! Contains shared helper functions used across multiple modules.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};

/// Maximum XML/template file size read by the data scanners (1 MiB).
pub(crate) const MAX_XML_SCAN_BYTES: u64 = 1024 * 1024;

pub(crate) fn is_weapon_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "weapon")
}

pub(crate) fn is_carry_item_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "carry_item")
}

pub(crate) fn is_visual_item_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "visual_item")
}

/// Derive the package directory name from the first component of `path`
/// relative to `packages_root` (`media/packages`).
pub(crate) fn package_name_from_root(path: &Path, packages_root: &Path) -> String {
    path.strip_prefix(packages_root)
        .ok()
        .and_then(|rel| rel.components().next())
        .and_then(|c| c.as_os_str().to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_string()
}

/// Ensure `dir` exists as a real (non-symlink) directory whose canonical path
/// stays contained within `canon_root`.
pub(crate) fn is_contained_dir_no_symlink(dir: &Path, canon_root: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(dir) else {
        return false;
    };
    if !meta.file_type().is_dir() || meta.file_type().is_symlink() {
        return false;
    }
    fs::canonicalize(dir).is_ok_and(|canon| canon.starts_with(canon_root))
}

/// Read a UTF-8 file only if it is a regular (non-symlink) file contained
/// within `root` and no larger than `max_bytes`.
pub(crate) fn read_file_bounded_utf8(
    path: &Path,
    root: &Path,
    max_bytes: u64,
) -> Result<String, String> {
    let meta = fs::symlink_metadata(path).map_err(|e| format!("Failed to stat file: {e}"))?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return Err("Refusing to read non-regular or symlinked file".to_string());
    }
    let canon_root =
        fs::canonicalize(root).map_err(|e| format!("Failed to resolve root directory: {e}"))?;
    let canon_path =
        fs::canonicalize(path).map_err(|e| format!("Failed to resolve file path: {e}"))?;
    if !canon_path.starts_with(&canon_root) {
        return Err("Refusing to read file outside packages root".to_string());
    }

    let file = File::open(&canon_path).map_err(|e| format!("Failed to open file: {e}"))?;
    let mut buf = Vec::new();
    file.take(max_bytes.saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| format!("Failed to read file: {e}"))?;
    if buf.len() as u64 > max_bytes {
        return Err(format!("File exceeds maximum size ({max_bytes} bytes)"));
    }
    String::from_utf8(buf).map_err(|e| format!("File is not valid UTF-8: {e}"))
}

/// Resolve packages directories for game/workshop paths
///
/// Supports multiple installation layouts:
/// - Direct `packages` directory
/// - macOS app bundle: `<base>/RunningWithRifles.app/Contents/Resources/media/packages`
/// - Workshop/custom: `<base>/media/packages`
/// - Direct packages: `<base>/packages`
///
/// # Arguments
/// * `base` - Base path to resolve packages from
///
/// # Returns
/// Vector of possible packages directories, deduplicated and ordered
pub fn resolve_packages_dirs(base: &Path) -> Vec<PathBuf> {
    if base.ends_with("packages") {
        return vec![base.to_path_buf()];
    }

    // A saved macOS `.app` bundle path (any case, trailing slash included) is
    // one level below the game root; resolve from the game root.
    let normalized = crate::directories::normalize_macos_app(base);
    let base = normalized.as_path();

    let mut roots: Vec<PathBuf> = Vec::new();

    // macOS Steam installs often keep base game resources inside the app bundle.
    let app_bundle_packages = base
        .join("RunningWithRifles.app")
        .join("Contents")
        .join("Resources")
        .join("media")
        .join("packages");
    if app_bundle_packages.exists() {
        roots.push(app_bundle_packages);
    }

    // Workshop/custom content is typically under `media/packages` next to the executable.
    let media_packages = base.join("media").join("packages");
    if media_packages.exists() {
        roots.push(media_packages);
    }

    // Some setups pass a game root where `packages/` exists directly.
    let direct_packages = base.join("packages");
    if direct_packages.exists() {
        roots.push(direct_packages);
    }

    if roots.is_empty() {
        roots.push(base.join("packages"));
    }

    // De-dupe while keeping order.
    let mut deduped: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !deduped.contains(&root) {
            deduped.push(root);
        }
    }

    deduped
}

/// Rebuild a path with native platform separators before passing it to OS APIs.
/// Windows Explorer treats mixed `/` and `\` separators as invalid.
pub fn native_separators(path: &Path) -> PathBuf {
    path.components().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    fn bundle_packages(root: &Path) -> PathBuf {
        root.join("RunningWithRifles.app")
            .join("Contents")
            .join("Resources")
            .join("media")
            .join("packages")
    }

    #[test]
    fn resolve_packages_dirs_normalizes_macos_app_bundle_input() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("RunningWithRifles");
        let packages = bundle_packages(&root);
        fs::create_dir_all(packages.join("Base")).unwrap();

        let selections = [
            root.join("RunningWithRifles.app"),
            root.join("runningwithrifles.app"),
            PathBuf::from(format!("{}/", root.join("runningwithrifles.app").display())),
            PathBuf::from(format!("{}/", root.join("RunningWithRifles.app").display())),
        ];
        for selected in selections {
            assert_eq!(
                resolve_packages_dirs(&selected),
                vec![packages.clone()],
                "{}",
                selected.display()
            );
        }
    }

    #[test]
    fn resolve_packages_dirs_leaves_other_layouts_untouched() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path().join("RunningWithRifles");
        let media_packages = root.join("media").join("packages");
        fs::create_dir_all(&media_packages).unwrap();

        assert_eq!(resolve_packages_dirs(&root), vec![media_packages.clone()]);
        assert_eq!(resolve_packages_dirs(&media_packages), vec![media_packages]);

        let empty = tmp.path().join("EmptyGame");
        assert_eq!(resolve_packages_dirs(&empty), vec![empty.join("packages")]);
    }
}
