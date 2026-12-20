//! Read-only detection of Running With Rifles installations on Steam.
//!
//! Every candidate is validated with the same package-directory check the
//! settings page uses. Detection never launches the game, writes Steam
//! configuration or spawns `reg.exe`.

use serde::{Serialize, Serializer};
use std::fs;
use std::path::{Path, PathBuf};

use crate::directories;
use crate::steam_library::{self, SteamEnv, SteamRootSource, RWR_APP_ID};
use crate::steam_registry::{platform_registry, Hive, RegView, RegistryReader};

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 270150";
const WOW6432_UNINSTALL_KEY: &str =
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 270150";

/// How a candidate installation was discovered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum InstallSource {
    Uninstall,
    SteamPath,
    Manifest,
    WellKnown,
    EnvFallback,
}

/// Why a detected candidate is not usable.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DetectWarning {
    DriveMissing,
    NotASteamLayout,
    NotInstalled,
}

/// One detected RWR installation candidate.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DetectedInstall {
    #[serde(serialize_with = "steam_library::serialize_path")]
    pub path: PathBuf,
    pub source: InstallSource,
    #[serde(serialize_with = "serialize_optional_path")]
    pub steam_root: Option<PathBuf>,
    #[serde(serialize_with = "serialize_optional_path")]
    pub library_root: Option<PathBuf>,
    pub valid: bool,
    pub package_count: Option<usize>,
    pub state_flags: Option<u64>,
    pub reason: Option<DetectWarning>,
}

fn serialize_optional_path<S: Serializer>(
    path: &Option<PathBuf>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match path {
        Some(path) => serializer.serialize_some(&path.to_string_lossy()),
        None => serializer.serialize_none(),
    }
}

/// Platform-specific candidate discovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectPlatform {
    Windows,
    Linux,
    MacOs,
}

fn current_platform() -> DetectPlatform {
    if cfg!(target_os = "windows") {
        DetectPlatform::Windows
    } else if cfg!(target_os = "macos") {
        DetectPlatform::MacOs
    } else {
        DetectPlatform::Linux
    }
}

fn source_rank(source: InstallSource) -> u8 {
    match source {
        InstallSource::Uninstall => 5,
        InstallSource::Manifest => 4,
        InstallSource::SteamPath => 3,
        InstallSource::WellKnown => 2,
        InstallSource::EnvFallback => 1,
    }
}

fn install_source_for_root(source: SteamRootSource) -> InstallSource {
    match source {
        SteamRootSource::Registry => InstallSource::SteamPath,
        SteamRootSource::Env => InstallSource::EnvFallback,
        SteamRootSource::WellKnown => InstallSource::WellKnown,
    }
}

fn candidate_key(platform: DetectPlatform, path: &Path) -> String {
    let text = path.to_string_lossy();
    if matches!(platform, DetectPlatform::Windows | DetectPlatform::MacOs) {
        text.to_lowercase()
    } else {
        text.into_owned()
    }
}

/// True when `path` contains at least one existing packages directory.
pub(crate) fn game_dir_has_packages(path: &Path) -> bool {
    path.is_dir()
        && directories::candidate_packages_dirs(path)
            .into_iter()
            .any(|candidate| candidate.is_dir())
}

fn validate_candidate(path: &Path) -> (bool, Option<usize>, Option<DetectWarning>) {
    if !path.exists() {
        return (false, None, Some(DetectWarning::DriveMissing));
    }

    let in_steam_layout = steam_library::library_root_from_game_dir(path).is_some();
    if path.is_dir() {
        let packages_dirs: Vec<PathBuf> = directories::candidate_packages_dirs(path)
            .into_iter()
            .filter(|candidate| candidate.is_dir())
            .collect();
        if !packages_dirs.is_empty() {
            let package_count = packages_dirs
                .iter()
                .map(|dir| directories::count_subdirs(dir))
                .sum();
            return (true, Some(package_count), None);
        }
    }

    let reason = if in_steam_layout {
        DetectWarning::NotInstalled
    } else {
        DetectWarning::NotASteamLayout
    };
    (false, None, Some(reason))
}

fn normalize_macos_app(path: PathBuf) -> PathBuf {
    let is_app = path.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .eq_ignore_ascii_case("RunningWithRifles.app")
    });
    if is_app {
        if let Some(parent) = path.parent() {
            return parent.to_path_buf();
        }
    }
    path
}

fn normalize_candidate_path(platform: DetectPlatform, path: PathBuf) -> PathBuf {
    let path = if platform == DetectPlatform::MacOs {
        normalize_macos_app(path)
    } else {
        path
    };
    steam_library::normalize_existing_path(&path)
}

fn uninstall_install_location(registry: &dyn RegistryReader) -> Option<String> {
    let keys = [UNINSTALL_KEY, WOW6432_UNINSTALL_KEY];
    for key in keys {
        for view in [RegView::Default, RegView::View64, RegView::View32] {
            if let Some(raw) = registry.read_string(Hive::Hklm, view, key, "InstallLocation") {
                let trimmed = raw.trim().trim_matches('"').trim();
                if !trimmed.is_empty() {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    None
}

fn parse_state_flags(raw: &str) -> Option<u64> {
    let trimmed = raw.trim();
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        u64::from_str_radix(hex, 16).ok()
    } else {
        trimmed.parse::<u64>().ok()
    }
}

fn manifest_installdir(text: &str) -> String {
    steam_library::acf_value(text, "installdir")
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "RunningWithRifles".to_string())
}

fn libraries_for_root(platform: DetectPlatform, root: &Path) -> Vec<PathBuf> {
    let bottle_root = if platform == DetectPlatform::MacOs {
        steam_library::bottle_root_from_steam_root(root)
    } else {
        None
    };
    steam_library::library_roots_with_bottle(root, bottle_root.as_deref())
}

struct Candidate {
    path: PathBuf,
    source: InstallSource,
    steam_root: Option<PathBuf>,
    library_root: Option<PathBuf>,
    state_flags: Option<u64>,
}

fn merge_candidates(platform: DetectPlatform, candidates: Vec<Candidate>) -> Vec<Candidate> {
    let mut merged: Vec<Candidate> = Vec::new();
    for candidate in candidates {
        let key = candidate_key(platform, &candidate.path);
        if let Some(existing) = merged
            .iter_mut()
            .find(|existing| candidate_key(platform, &existing.path) == key)
        {
            if source_rank(candidate.source) > source_rank(existing.source) {
                let old = std::mem::replace(existing, candidate);
                if existing.steam_root.is_none() {
                    existing.steam_root = old.steam_root;
                }
                if existing.library_root.is_none() {
                    existing.library_root = old.library_root;
                }
                if existing.state_flags.is_none() {
                    existing.state_flags = old.state_flags;
                }
            } else {
                if existing.steam_root.is_none() {
                    existing.steam_root = candidate.steam_root;
                }
                if existing.library_root.is_none() {
                    existing.library_root = candidate.library_root;
                }
                if existing.state_flags.is_none() {
                    existing.state_flags = candidate.state_flags;
                }
            }
        } else {
            merged.push(candidate);
        }
    }
    merged
}

/// Testable detection core with injected platform, registry and environment.
pub(crate) fn detect_with(
    platform: DetectPlatform,
    registry: &dyn RegistryReader,
    env: &SteamEnv,
) -> Vec<DetectedInstall> {
    let roots = match platform {
        DetectPlatform::Windows => steam_library::filter_existing_steam_roots(
            steam_library::windows_steam_roots(registry, env),
        ),
        DetectPlatform::Linux => {
            steam_library::filter_existing_steam_roots(steam_library::linux_steam_roots(env))
        }
        DetectPlatform::MacOs => {
            steam_library::filter_existing_steam_roots(steam_library::macos_steam_roots(env))
        }
    };

    let mut candidates: Vec<Candidate> = Vec::new();

    if let Some(raw) = uninstall_install_location(registry) {
        let path = normalize_candidate_path(platform, PathBuf::from(raw));
        let library_root = steam_library::library_root_from_game_dir(&path)
            .map(|root| steam_library::normalize_existing_path(&root));
        candidates.push(Candidate {
            path,
            source: InstallSource::Uninstall,
            steam_root: None,
            library_root,
            state_flags: None,
        });
    }

    let mut library_to_root: Vec<(String, PathBuf)> = Vec::new();
    for root in &roots {
        for library in libraries_for_root(platform, &root.path) {
            let normalized_library = steam_library::normalize_existing_path(&library);
            let library_key = candidate_key(platform, &normalized_library);
            if !library_to_root
                .iter()
                .any(|(existing, _)| existing == &library_key)
            {
                library_to_root.push((library_key, root.path.clone()));
            }

            let manifest_path = normalized_library
                .join("steamapps")
                .join(format!("appmanifest_{RWR_APP_ID}.acf"));
            if let Ok(text) = fs::read_to_string(&manifest_path) {
                let installdir = manifest_installdir(&text);
                let state_flags = steam_library::acf_value(&text, "StateFlags")
                    .and_then(|raw| parse_state_flags(&raw));
                let game_path = normalize_candidate_path(
                    platform,
                    normalized_library
                        .join("steamapps")
                        .join("common")
                        .join(&installdir),
                );
                let library_root = steam_library::library_root_from_game_dir(&game_path)
                    .map(|root| steam_library::normalize_existing_path(&root))
                    .or_else(|| Some(normalized_library.clone()));
                candidates.push(Candidate {
                    path: game_path,
                    source: InstallSource::Manifest,
                    steam_root: Some(root.path.clone()),
                    library_root,
                    state_flags,
                });
            } else {
                let probe = normalized_library
                    .join("steamapps")
                    .join("common")
                    .join("RunningWithRifles");
                if probe.is_dir() {
                    let game_path = normalize_candidate_path(platform, probe);
                    let library_root = steam_library::library_root_from_game_dir(&game_path)
                        .map(|root| steam_library::normalize_existing_path(&root))
                        .or_else(|| Some(normalized_library.clone()));
                    candidates.push(Candidate {
                        path: game_path,
                        source: install_source_for_root(root.source),
                        steam_root: Some(root.path.clone()),
                        library_root,
                        state_flags: None,
                    });
                }
            }
        }
    }

    let mut merged = merge_candidates(platform, candidates);

    for candidate in &mut merged {
        if candidate.source == InstallSource::Uninstall && candidate.steam_root.is_none() {
            if let Some(library_root) = &candidate.library_root {
                let key = candidate_key(platform, library_root);
                if let Some((_, root)) = library_to_root
                    .iter()
                    .find(|(existing, _)| existing == &key)
                {
                    candidate.steam_root = Some(root.clone());
                }
            }
        }
    }

    let mut installs: Vec<DetectedInstall> = merged
        .into_iter()
        .map(|candidate| {
            let (valid, package_count, reason) = validate_candidate(&candidate.path);
            DetectedInstall {
                path: candidate.path,
                source: candidate.source,
                steam_root: candidate.steam_root,
                library_root: candidate.library_root,
                valid,
                package_count,
                state_flags: candidate.state_flags,
                reason,
            }
        })
        .collect();

    installs.sort_by(|a, b| {
        b.valid
            .cmp(&a.valid)
            .then_with(|| source_rank(b.source).cmp(&source_rank(a.source)))
            .then_with(|| a.path.cmp(&b.path))
    });
    installs
}

/// Detect Running With Rifles installations on the current machine.
pub fn detect_rwr_installs() -> Vec<DetectedInstall> {
    detect_with(
        current_platform(),
        platform_registry(),
        &SteamEnv::current(),
    )
}

#[tauri::command]
pub async fn detect_rwr_install() -> Vec<DetectedInstall> {
    tauri::async_runtime::spawn_blocking(detect_rwr_installs)
        .await
        .unwrap_or_default()
}

#[cfg(test)]
mod tests;
