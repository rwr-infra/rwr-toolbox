//! Shared Steam library discovery for RWRMI and REXT.
//!
//! One source of truth for the RWR app id, candidate Steam roots per platform,
//! the `steamapps/libraryfolders.vdf` `"path"` parser, and Workshop content
//! directory layout.

use std::fs;
use std::path::{Path, PathBuf};

/// Steam app id of Running With Rifles.
pub const RWR_APP_ID: &str = "270150";

/// Candidate Steam installation roots for the current platform, sorted and
/// deduplicated.
pub fn steam_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    // macOS
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join("Library/Application Support/Steam"));
        }
    }

    // Linux
    #[cfg(target_os = "linux")]
    {
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join(".local/share/Steam"));
            roots.push(home.join(".steam/steam"));
        }
    }

    // Windows
    #[cfg(target_os = "windows")]
    {
        if let Ok(pfx86) = std::env::var("PROGRAMFILES(X86)") {
            roots.push(PathBuf::from(pfx86).join("Steam"));
        }
        if let Ok(pf) = std::env::var("PROGRAMFILES") {
            roots.push(PathBuf::from(pf).join("Steam"));
        }
    }

    // Dedupe
    roots.sort();
    roots.dedup();
    roots
}

/// Parse every `"path" "..."` entry from `libraryfolders.vdf`, sorted and
/// deduplicated.
pub fn parse_libraryfolders_paths(vdf_text: &str) -> Vec<PathBuf> {
    // Best-effort: find all occurrences of "path" "...".
    // This is sufficient to discover additional Steam libraries for manifest checks.
    let mut paths: Vec<PathBuf> = Vec::new();

    for line in vdf_text.lines() {
        let line = line.trim();
        if !line.starts_with('"') {
            continue;
        }
        // Very small parser for: "path" "C:\\SteamLibrary"
        if let Some(rest) = line.strip_prefix("\"path\"") {
            let rest = rest.trim();
            if let Some(start) = rest.find('"') {
                let rest = &rest[start + 1..];
                if let Some(end) = rest.find('"') {
                    let raw = &rest[..end];
                    let unescaped = raw.replace("\\\\", "\\");
                    paths.push(PathBuf::from(unescaped));
                }
            }
        }
    }

    paths.sort();
    paths.dedup();
    paths
}

/// All Steam library roots for one Steam installation: the root itself plus
/// the paths listed in `steamapps/libraryfolders.vdf`, sorted and
/// deduplicated. A missing VDF yields just the root.
pub fn library_roots(steam_root: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![steam_root.to_path_buf()];

    let libraryfolders = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(&libraryfolders) {
        for p in parse_libraryfolders_paths(&text) {
            roots.push(p);
        }
    }

    roots.sort();
    roots.dedup();
    roots
}

/// Workshop content directory for one app inside a Steam library:
/// `<library_root>/steamapps/workshop/content/<app_id>`.
pub fn workshop_content_dir(library_root: &Path, app_id: &str) -> PathBuf {
    library_root
        .join("steamapps")
        .join("workshop")
        .join("content")
        .join(app_id)
}

/// Derive the Steam library containing `game_dir` from the canonical
/// `<lib>/steamapps/common/<Game>` layout.
fn library_root_from_game_dir(game_dir: &Path) -> Option<PathBuf> {
    let common = game_dir.parent()?;
    if !common
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("common"))
    {
        return None;
    }
    let steamapps = common.parent()?;
    if !steamapps
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("steamapps"))
    {
        return None;
    }
    let library_root = steamapps.parent()?;
    if library_root.as_os_str().is_empty() {
        return None;
    }
    Some(library_root.to_path_buf())
}

/// Every Steam library root that can hold `game_dir`'s Workshop content: the
/// library derived from `<lib>/steamapps/common/<Game>`, unioned with the
/// libraries of every **existing** platform Steam root, sorted and
/// deduplicated.
///
/// Steam roots that do not exist are skipped rather than returned as
/// libraries of their own: a stale `PROGRAMFILES` guess must not turn into a
/// bogus scan target.
pub fn game_library_roots(game_dir: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    if let Some(library_root) = library_root_from_game_dir(game_dir) {
        roots.push(library_root);
    }

    for steam_root in steam_roots() {
        if steam_root.exists() {
            roots.extend(library_roots(&steam_root));
        }
    }

    roots.sort();
    roots.dedup();
    roots
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rwr-steam-library-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn library_roots_reads_vdf_and_dedupes() {
        let root = temp_root("vdf");
        let steamapps = root.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        let lib_a = root.join("library-a");
        let lib_b = root.join("library-b");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\" \"{root}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\" \"{lib_a}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\" \"{lib_b}\"\n\t}}\n}}\n",
            root = root.display(),
            lib_a = lib_a.display(),
            lib_b = lib_b.display(),
        );
        fs::write(steamapps.join("libraryfolders.vdf"), vdf).unwrap();

        let roots = library_roots(&root);
        let mut expected = vec![root.clone(), lib_a, lib_b];
        expected.sort();
        assert_eq!(roots, expected);
        assert_eq!(roots.len(), 3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_roots_missing_vdf_is_root_only() {
        let root = temp_root("missing-vdf");

        assert_eq!(library_roots(&root), vec![root.clone()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_escaped_windows_paths() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\" \"D:\\\\Games\\\\SteamLibrary\"\n\t}\n}\n";

        assert_eq!(
            parse_libraryfolders_paths(vdf),
            vec![PathBuf::from(r"D:\Games\SteamLibrary")]
        );
    }

    #[test]
    fn game_library_roots_derives_from_install_dir() {
        let tmp = temp_root("game-dir");
        let lib = tmp.join("lib");
        let game = lib.join("steamapps").join("common").join("Game");
        fs::create_dir_all(&game).unwrap();

        let roots = game_library_roots(&game);
        assert!(roots.contains(&lib));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn workshop_content_dir_layout() {
        let lib = PathBuf::from("library");

        assert_eq!(
            workshop_content_dir(&lib, RWR_APP_ID),
            lib.join("steamapps")
                .join("workshop")
                .join("content")
                .join("270150")
        );
    }
}
