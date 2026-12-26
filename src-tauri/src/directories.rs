//! Directory validation module
//!
//! Validates user-selected game/workshop directories for scanning.
//! Checks for path existence, directory type, read permissions, and media subdirectory.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Directory name of the macOS game bundle, matched case-insensitively.
const MACOS_APP_BUNDLE: &str = "RunningWithRifles.app";

/// Validation result for directory scanning
/// Note: Renamed to avoid conflict with weapons::ValidationResult
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirectoryValidationResult {
    pub valid: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<DirectoryErrorCode>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub details: Option<ValidationDetails>,
    /// Number of package subdirectories found in media/
    #[serde(skip_serializing_if = "Option::is_none")]
    pub package_count: Option<usize>,
}

/// Error codes for directory validation
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryErrorCode {
    PathNotFound,
    NotADirectory,
    AccessDenied,
    MissingMediaSubdirectory,
    PackagesNotFound,
}

/// Detailed validation information
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ValidationDetails {
    pub path_exists: bool,
    pub is_directory: bool,
    pub is_readable: bool,
    #[serde(rename = "hasMediaSubdirectory")]
    pub has_media_subdirectory: bool,
}

/// Validate a directory path for game data scanning
///
/// Performs 4 validation checks:
/// 1. Path exists on filesystem
/// 2. Path is a directory (not a file)
/// 3. Path is readable (no permission denied)
/// 4. Path contains a `media` subdirectory
/// 5. Counts package subdirectories in media/
#[tauri::command]
pub fn validate_directory(path: String) -> DirectoryValidationResult {
    let path_obj = Path::new(&path);

    // Check 1: Path exists
    if !path_obj.exists() {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::PathNotFound),
            message: "The specified path does not exist".to_string(),
            details: Some(ValidationDetails {
                path_exists: false,
                is_directory: false,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    // Check 2: Is a directory
    if !path_obj.is_dir() {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::NotADirectory),
            message: "The path is not a directory".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: false,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    // Check 3: Is readable (platform-specific)
    let is_readable = is_readable(path_obj);
    if !is_readable {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::AccessDenied),
            message: "Access to the directory is denied".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: true,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    // Check 4: Has media subdirectory
    let media_path = path_obj.join("media");
    let has_media = media_path.exists() && media_path.is_dir();
    if !has_media {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::MissingMediaSubdirectory),
            message: "Directory must contain a 'media' subdirectory".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: true,
                is_readable: true,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    // Count package subdirectories in media/
    let package_count = count_subdirs(&media_path);

    // All checks passed
    DirectoryValidationResult {
        valid: true,
        error_code: None,
        message: "Directory is valid".to_string(),
        details: Some(ValidationDetails {
            path_exists: true,
            is_directory: true,
            is_readable: true,
            has_media_subdirectory: true,
        }),
        package_count: Some(package_count),
    }
}

/// Count immediate subdirectories.
pub(crate) fn count_subdirs(path: &Path) -> usize {
    match std::fs::read_dir(path) {
        Ok(entries) => entries
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.path().is_dir())
            .count(),
        Err(_) => 0,
    }
}

/// True when `path` names the macOS `RunningWithRifles.app` bundle itself
/// (matched case-insensitively, trailing separators ignored).
pub(crate) fn is_macos_app_bundle(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case(MACOS_APP_BUNDLE)
    })
}

/// Normalize the macOS app bundle path to the game root containing it:
/// `<game-root>/RunningWithRifles.app` -> `<game-root>`.
///
/// Matching is case-insensitive and ignores trailing separators. Any other
/// path (including a bare `RunningWithRifles.app` with no parent directory)
/// is returned unchanged.
pub(crate) fn normalize_macos_app(path: &Path) -> PathBuf {
    if is_macos_app_bundle(path) {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                return parent.to_path_buf();
            }
        }
    }
    path.to_path_buf()
}

/// Check if a path is readable (platform-specific)
pub(crate) fn candidate_packages_dirs(base: &Path) -> Vec<std::path::PathBuf> {
    if base.ends_with("packages") {
        return vec![base.to_path_buf()];
    }

    // A selected `RunningWithRifles.app` bundle (any case, with or without a
    // trailing slash) is one level below the game root.
    let normalized = normalize_macos_app(base);
    let base = normalized.as_path();

    let mut roots: Vec<PathBuf> = Vec::new();

    // Common layouts
    roots.push(base.join("media").join("packages"));
    roots.push(base.join("packages"));

    // macOS Steam install: base points to a Steam folder containing the app bundle.
    roots.push(
        base.join(MACOS_APP_BUNDLE)
            .join("Contents")
            .join("Resources")
            .join("media")
            .join("packages"),
    );

    // If base is already inside the app bundle resources.
    if base.ends_with("Resources") {
        roots.push(base.join("media").join("packages"));
    }

    // If base is media/ inside the app bundle.
    if base.ends_with("media") {
        roots.push(base.join("packages"));
    }

    // De-dupe while preserving order
    let mut deduped: Vec<PathBuf> = Vec::new();
    for r in roots {
        if !deduped.contains(&r) {
            deduped.push(r);
        }
    }

    deduped
}

/// Validate a game installation directory (base game) for loading content.
///
/// Unlike `validate_directory`, this accepts multiple layouts:
/// - `<dir>/media/packages`
/// - `<dir>/packages`
/// - `<dir>/RunningWithRifles.app/Contents/Resources/media/packages` (macOS)
///
/// Selecting the `.app` bundle itself (any letter case, with or without a
/// trailing slash) is accepted and normalized to its parent game root before
/// validation.
///
/// It is considered valid if we can locate at least one existing `packages` root.
#[tauri::command]
pub fn validate_game_install_directory(path: String) -> DirectoryValidationResult {
    let normalized = normalize_macos_app(Path::new(&path));
    let path_obj = normalized.as_path();

    if !path_obj.exists() {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::PathNotFound),
            message: "The specified path does not exist".to_string(),
            details: Some(ValidationDetails {
                path_exists: false,
                is_directory: false,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    if !path_obj.is_dir() {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::NotADirectory),
            message: "The path is not a directory".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: false,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    let readable = is_readable(path_obj);
    if !readable {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::AccessDenied),
            message: "Access to the directory is denied".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: true,
                is_readable: false,
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    let candidates = candidate_packages_dirs(path_obj);
    let existing: Vec<PathBuf> = candidates
        .into_iter()
        .filter(|p| p.exists() && p.is_dir())
        .collect();

    if existing.is_empty() {
        return DirectoryValidationResult {
            valid: false,
            error_code: Some(DirectoryErrorCode::PackagesNotFound),
            message: "No packages folder found under the selected directory".to_string(),
            details: Some(ValidationDetails {
                path_exists: true,
                is_directory: true,
                is_readable: true,
                // Not applicable here, but keep the shape consistent for the frontend.
                has_media_subdirectory: false,
            }),
            package_count: None,
        };
    }

    let package_count: usize = existing.iter().map(|p| count_subdirs(p)).sum();

    DirectoryValidationResult {
        valid: true,
        error_code: None,
        message: "Directory is valid".to_string(),
        details: Some(ValidationDetails {
            path_exists: true,
            is_directory: true,
            is_readable: true,
            has_media_subdirectory: true,
        }),
        package_count: Some(package_count),
    }
}

fn is_readable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        match path.metadata() {
            Ok(meta) => {
                let permissions = meta.permissions();
                // Check if owner or group or others have read permission
                permissions.mode() & 0o444 != 0
            }
            Err(_) => false,
        }
    }

    #[cfg(windows)]
    {
        // On Windows, try to read the directory entries
        std::fs::read_dir(path).is_ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    fn bundle_path(name: &str) -> PathBuf {
        PathBuf::from("games").join("RunningWithRifles").join(name)
    }

    fn game_root_with_bundle(temp: &TempDir) -> PathBuf {
        let root = temp.path().join("RunningWithRifles");
        let package = root
            .join("RunningWithRifles.app")
            .join("Contents")
            .join("Resources")
            .join("media")
            .join("packages")
            .join("Base");
        std::fs::create_dir_all(package).unwrap();
        root
    }

    #[test]
    fn normalize_macos_app_matches_bundle_case_insensitively() {
        let expected = PathBuf::from("games").join("RunningWithRifles");
        for name in [
            "RunningWithRifles.app",
            "runningwithrifles.app",
            "RUNNINGWITHRIFLES.APP",
            "runNingWithRifles.App",
            "runningwithrifles.app/",
        ] {
            assert_eq!(normalize_macos_app(&bundle_path(name)), expected, "{name}");
        }
    }

    #[test]
    fn normalize_macos_app_leaves_other_paths_untouched() {
        let paths = [
            PathBuf::from("games").join("RunningWithRifles"),
            PathBuf::from("games").join("RunningWithRifles.app.bak"),
            PathBuf::from("games").join("RunningWithRifles.exe"),
            PathBuf::from("games").join("rwr_game"),
            PathBuf::from("games").join("Other.app"),
            PathBuf::from("C:").join("Games").join("RunningWithRifles"),
            PathBuf::from("games")
                .join("RunningWithRifles")
                .join("RunningWithRifles.app")
                .join("Contents")
                .join("Resources"),
            PathBuf::from("RunningWithRifles.app"),
        ];
        for raw in paths {
            assert_eq!(normalize_macos_app(&raw), raw, "{}", raw.display());
        }
    }

    #[test]
    fn validate_game_install_directory_accepts_app_bundle_variants() {
        let temp = TempDir::new().unwrap();
        let root = game_root_with_bundle(&temp);
        let canonical = root.join("RunningWithRifles.app");

        let selections = [
            canonical.to_string_lossy().into_owned(),
            format!("{}/", canonical.display()),
            format!("{}/runningwithrifles.app", root.display()),
            format!("{}/runningwithrifles.app/", root.display()),
            format!("{}/RUNNINGWITHRIFLES.APP/", root.display()),
            root.to_string_lossy().into_owned(),
        ];

        for selected in selections {
            let result = validate_game_install_directory(selected.clone());
            assert!(result.valid, "selection rejected: {selected}");
            assert!(result.error_code.is_none(), "{selected}");
            assert_eq!(result.package_count, Some(1), "{selected}");
            let details = result.details.expect("details");
            assert!(details.path_exists && details.is_directory && details.is_readable);
            assert!(details.has_media_subdirectory);
        }
    }

    #[test]
    fn validate_game_install_directory_keeps_non_app_layout_behavior() {
        let temp = TempDir::new().unwrap();
        let root = temp.path().join("StandaloneGame");
        std::fs::create_dir_all(root.join("media").join("packages").join("Base")).unwrap();
        let result = validate_game_install_directory(root.to_string_lossy().into_owned());
        assert!(result.valid);
        assert_eq!(result.package_count, Some(1));

        let empty = temp.path().join("EmptyGame");
        std::fs::create_dir_all(&empty).unwrap();
        let result = validate_game_install_directory(empty.to_string_lossy().into_owned());
        assert!(!result.valid);
        assert!(matches!(
            result.error_code,
            Some(DirectoryErrorCode::PackagesNotFound)
        ));
        assert_eq!(result.package_count, None);
    }
}
