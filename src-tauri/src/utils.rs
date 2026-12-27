//! Utility functions for RWR toolbox
//!
//! Contains shared helper functions used across multiple modules.

use std::path::{Path, PathBuf};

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
