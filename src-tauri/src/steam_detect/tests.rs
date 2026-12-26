use super::*;
use crate::steam_library::{self, SteamEnv, RWR_APP_ID};
use crate::steam_registry::{Hive, RegView, RegistryReader};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

struct FakeRegistry {
    values: HashMap<(u8, u8, String, String), String>,
}

impl FakeRegistry {
    fn new() -> Self {
        Self {
            values: HashMap::new(),
        }
    }

    fn set(&mut self, hive: Hive, key: &str, value: &str, data: &str) {
        self.set_view(hive, RegView::Default, key, value, data);
    }

    fn set_view(&mut self, hive: Hive, view: RegView, key: &str, value: &str, data: &str) {
        self.values.insert(
            (
                hive_id(hive),
                view_id(view),
                normalize_key(key),
                value.to_lowercase(),
            ),
            data.to_string(),
        );
    }
}

fn hive_id(hive: Hive) -> u8 {
    match hive {
        Hive::Hkcu => 0,
        Hive::Hklm => 1,
    }
}

fn view_id(view: RegView) -> u8 {
    match view {
        RegView::Default => 0,
        RegView::View32 => 32,
        RegView::View64 => 64,
    }
}

fn normalize_key(key: &str) -> String {
    key.trim_matches('\\').replace('/', "\\").to_lowercase()
}

impl RegistryReader for FakeRegistry {
    fn read_string(&self, hive: Hive, view: RegView, key: &str, value: &str) -> Option<String> {
        let exact = (
            hive_id(hive),
            view_id(view),
            normalize_key(key),
            value.to_lowercase(),
        );
        if let Some(found) = self.values.get(&exact) {
            return Some(found.clone());
        }
        if view != RegView::Default {
            let default = (
                hive_id(hive),
                view_id(RegView::Default),
                normalize_key(key),
                value.to_lowercase(),
            );
            return self.values.get(&default).cloned();
        }
        None
    }
}

fn norm(path: &Path) -> PathBuf {
    steam_library::normalize_existing_path(path)
}

fn write_game_packages(game_dir: &Path, packages: &[&str]) {
    let packages_dir = game_dir.join("media").join("packages");
    for name in packages {
        let package = packages_dir.join(name);
        fs::create_dir_all(&package).unwrap();
        fs::write(package.join("package_config.xml"), b"x").unwrap();
    }
}

fn manifest(installdir_key: &str, installdir: &str, state_flags: Option<&str>) -> String {
    let mut text = format!(
        "\"AppState\"\n{{\n\t\"appid\"\t\t\"{}\"\n\t\"{}\"\t\t\"{}\"\n",
        RWR_APP_ID, installdir_key, installdir
    );
    if let Some(flags) = state_flags {
        text.push_str(&format!("\t\"StateFlags\"\t\t\"{}\"\n", flags));
    }
    text.push_str("}\n");
    text
}

fn write_manifest(library: &Path, body: &str) {
    let steamapps = library.join("steamapps");
    fs::create_dir_all(&steamapps).unwrap();
    fs::write(
        steamapps.join(format!("appmanifest_{RWR_APP_ID}.acf")),
        body,
    )
    .unwrap();
}

const UNINSTALL_KEY: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\Steam App 270150";

#[test]
fn uninstall_only_candidate_is_valid_with_package_count() {
    let tmp = TempDir::new().unwrap();
    let library = tmp.path().join("SteamLibrary");
    let game = library
        .join("steamapps")
        .join("common")
        .join("RunningWithRifles");
    write_game_packages(&game, &["Alpha", "Beta"]);

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &game.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    let found = &installs[0];
    assert_eq!(found.path, norm(&game));
    assert_eq!(found.source, InstallSource::Uninstall);
    assert!(found.valid);
    assert_eq!(found.package_count, Some(2));
    assert_eq!(found.reason, None);
    assert_eq!(found.library_root, Some(norm(&library)));
    assert_eq!(found.steam_root, None);
}

#[test]
fn steam_path_forward_slash_lowercase_is_normalized() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("Steam");
    write_manifest(
        &root,
        &manifest("installdir", "RunningWithRifles", Some("4")),
    );
    let game = root
        .join("steamapps")
        .join("common")
        .join("RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let raw_root = root.to_string_lossy().replace('\\', "/");
    let raw_root = if cfg!(windows) {
        raw_root.to_lowercase()
    } else {
        raw_root
    };
    let mut registry = FakeRegistry::new();
    registry.set(Hive::Hkcu, r"Software\Valve\Steam", "SteamPath", &raw_root);

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    let found = &installs[0];
    assert_eq!(found.path, norm(&game));
    assert_eq!(found.source, InstallSource::Manifest);
    assert_eq!(found.steam_root, Some(norm(&root)));
    assert_eq!(found.library_root, Some(norm(&root)));
    assert!(found.valid);
    assert_eq!(found.package_count, Some(1));
    assert_eq!(found.state_flags, Some(4));
}

#[test]
fn manifest_without_game_dir_reports_drive_missing() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join(".local/share/Steam");
    write_manifest(&root, &manifest("installdir", "RunningWithRifles", None));

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    let found = &installs[0];
    assert_eq!(
        found.path,
        norm(&root).join("steamapps/common/RunningWithRifles")
    );
    assert_eq!(found.source, InstallSource::Manifest);
    assert!(!found.valid);
    assert_eq!(found.reason, Some(DetectWarning::DriveMissing));
    assert_eq!(found.package_count, None);
}

#[test]
fn multiple_candidates_sort_valid_then_source_then_path() {
    let tmp = TempDir::new().unwrap();

    let uninstall_library = tmp.path().join("zlibrary");
    let uninstall_game = uninstall_library.join("steamapps/common/RunningWithRifles");
    write_game_packages(&uninstall_game, &["U"]);

    let steam_root = tmp.path().join("steam");
    write_manifest(
        &steam_root,
        &manifest("installdir", "RunningWithRifles", None),
    );
    let steam_game = steam_root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&steam_game, &["S"]);

    let lib_a = tmp.path().join("lib-a");
    write_manifest(&lib_a, &manifest("installdir", "RunningWithRifles", None));
    let game_a = lib_a.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game_a, &["A"]);
    fs::write(
        steam_root.join("steamapps/libraryfolders.vdf"),
        format!(
            "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\" \"{}\"\n\t}}\n}}\n",
            lib_a.display()
        ),
    )
    .unwrap();

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hkcu,
        r"Software\Valve\Steam",
        "SteamPath",
        &steam_root.to_string_lossy(),
    );
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &uninstall_game.to_string_lossy(),
    );

    let env = SteamEnv::empty();
    let first = detect_with(DetectPlatform::Windows, &registry, &env);
    let second = detect_with(DetectPlatform::Windows, &registry, &env);
    assert_eq!(first, second, "ordering must be deterministic");

    let paths: Vec<PathBuf> = first.iter().map(|item| item.path.clone()).collect();
    assert_eq!(
        paths,
        vec![norm(&uninstall_game), norm(&game_a), norm(&steam_game)]
    );
    assert!(first.iter().all(|item| item.valid));
    assert_eq!(first[0].source, InstallSource::Uninstall);
    assert_eq!(first[1].source, InstallSource::Manifest);
    assert_eq!(first[2].source, InstallSource::Manifest);
}

#[test]
fn duplicate_paths_keep_higher_source_and_fill_metadata() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("Steam");
    write_manifest(
        &root,
        &manifest("installdir", "RunningWithRifles", Some("4")),
    );
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hkcu,
        r"Software\Valve\Steam",
        "SteamPath",
        &root.to_string_lossy(),
    );
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &game.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1, "duplicate path merged");
    let merged = &installs[0];
    assert_eq!(merged.path, norm(&game));
    assert_eq!(merged.source, InstallSource::Uninstall);
    assert_eq!(merged.steam_root, Some(norm(&root)));
    assert_eq!(merged.state_flags, Some(4));
    assert!(merged.valid);
}

#[test]
fn direct_probe_without_manifest_uses_root_source() {
    let tmp = TempDir::new().unwrap();

    let reg_root = tmp.path().join("reg/Steam");
    let reg_game = reg_root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&reg_game, &["Base"]);

    let env_root = tmp.path().join("pf86/Steam");
    let env_game = env_root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&env_game, &["Base"]);

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hkcu,
        r"Software\Valve\Steam",
        "SteamPath",
        &reg_root.to_string_lossy(),
    );
    let env = SteamEnv {
        program_files_x86: Some(tmp.path().join("pf86")),
        ..SteamEnv::empty()
    };

    let installs = detect_with(DetectPlatform::Windows, &registry, &env);
    let by_path = |path: &Path| {
        installs
            .iter()
            .find(|item| item.path == norm(path))
            .unwrap()
    };
    assert_eq!(by_path(&reg_game).source, InstallSource::SteamPath);
    assert_eq!(by_path(&env_game).source, InstallSource::EnvFallback);
    assert!(by_path(&reg_game).valid);
    assert!(by_path(&env_game).valid);
    assert_eq!(
        installs[0].path,
        norm(&reg_game),
        "SteamPath outranks EnvFallback"
    );
    assert_eq!(installs[1].path, norm(&env_game));
}

#[test]
fn macos_native_candidate_uses_base_dir_and_bundle_packages() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join("Library/Application Support/Steam");
    write_manifest(
        &root,
        &manifest(
            "installdir",
            "RunningWithRifles/RunningWithRifles.app",
            None,
        ),
    );
    let base = root.join("steamapps/common/RunningWithRifles");
    let package = base.join("RunningWithRifles.app/Contents/Resources/media/packages/Base");
    fs::create_dir_all(&package).unwrap();

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::MacOs, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    let found = &installs[0];
    assert_eq!(found.path, norm(&base));
    assert_eq!(found.source, InstallSource::Manifest);
    assert!(found.valid);
    assert_eq!(found.package_count, Some(1));
    assert_eq!(found.library_root, Some(norm(&root)));
}

#[test]
fn macos_uninstall_app_path_is_normalized_to_base_dir() {
    let tmp = TempDir::new().unwrap();
    let library = tmp.path().join("SteamLibrary");
    let base = library.join("steamapps/common/RunningWithRifles");
    let package = base.join("RunningWithRifles.app/Contents/Resources/media/packages/Base");
    fs::create_dir_all(&package).unwrap();
    let app_path = base.join("RunningWithRifles.app");

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &app_path.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::MacOs, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&base));
    assert_eq!(installs[0].source, InstallSource::Uninstall);
    assert!(installs[0].valid);
}

#[test]
fn macos_lowercase_app_path_with_trailing_slash_is_normalized_to_base_dir() {
    let tmp = TempDir::new().unwrap();
    let library = tmp.path().join("SteamLibrary");
    let base = library.join("steamapps/common/RunningWithRifles");
    let package = base.join("RunningWithRifles.app/Contents/Resources/media/packages/Base");
    fs::create_dir_all(&package).unwrap();
    let app_path = format!("{}/", base.join("runningwithrifles.app").display());

    let mut registry = FakeRegistry::new();
    registry.set(Hive::Hklm, UNINSTALL_KEY, "InstallLocation", &app_path);

    let installs = detect_with(DetectPlatform::MacOs, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&base));
    assert_eq!(installs[0].source, InstallSource::Uninstall);
    assert!(installs[0].valid);
    assert_eq!(installs[0].package_count, Some(1));
}

#[test]
fn legacy_flat_vdf_library_is_discovered() {
    let legacy = "\"libraryfolders\"\n{\n\t\"TimeNextStatsReport\"\t\"12345\"\n\t\"ContentStatsID\"\t\"-1\"\n\t\"1\"\t\"E:\\\\Gry\\\\Steam\"\n}\n";
    assert_eq!(
        steam_library::parse_libraryfolders_paths(legacy),
        vec![PathBuf::from(r"E:\Gry\Steam")]
    );

    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join(".local/share/Steam");
    let legacy_library = tmp.path().join("LegacyLibrary");
    write_manifest(
        &legacy_library,
        &manifest("installdir", "RunningWithRifles", None),
    );
    let game = legacy_library.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);
    fs::create_dir_all(root.join("steamapps")).unwrap();
    fs::write(
        root.join("steamapps/libraryfolders.vdf"),
        format!(
            "\"libraryfolders\"\n{{\n\t\"TimeNextStatsReport\"\t\"12345\"\n\t\"1\"\t\"{}\"\n}}\n",
            legacy_library.display()
        ),
    )
    .unwrap();

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert!(installs[0].valid);
}

#[test]
fn manifest_installdir_key_is_case_insensitive() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join(".local/share/Steam");
    write_manifest(&root, &manifest("InstallDir", "RunningWithRifles", None));
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert!(installs[0].valid);
    assert_eq!(installs[0].package_count, Some(1));
}

#[test]
fn linux_flatpak_root_is_detected() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam");
    write_manifest(&root, &manifest("installdir", "RunningWithRifles", None));
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert_eq!(installs[0].steam_root, Some(norm(&root)));
    assert!(installs[0].valid);
}

#[test]
fn linux_snap_root_is_detected() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let snap_data = tmp.path().join("snap-data");
    let root = snap_data.join("steam/common/.local/share/Steam");
    write_manifest(&root, &manifest("installdir", "RunningWithRifles", None));
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let env = SteamEnv {
        home: Some(home.clone()),
        snap_user_data: Some(snap_data),
        ..SteamEnv::empty()
    };
    let fallback_env = SteamEnv {
        home: Some(home.clone()),
        ..SteamEnv::empty()
    };
    assert!(steam_library::linux_steam_roots(&fallback_env)
        .iter()
        .any(|root| { root.path == home.join("snap/steam/common/.local/share/Steam") }));

    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert_eq!(installs[0].steam_root, Some(norm(&root)));
    assert!(installs[0].valid);
}

#[test]
fn crossover_drive_mapping_and_bottle_library() {
    let tmp = TempDir::new().unwrap();
    let bottle = tmp.path().join("Bottle");
    assert_eq!(
        steam_library::map_windows_drive_path(&bottle, Path::new(r"D:\SteamLibrary")),
        Some(bottle.join("dosdevices").join("d:").join("SteamLibrary"))
    );
    assert_eq!(
        steam_library::map_windows_drive_path(&bottle, Path::new(r"C:\Program Files\Steam")),
        Some(bottle.join("drive_c").join("Program Files").join("Steam"))
    );
    assert_eq!(
        steam_library::map_windows_drive_path(&bottle, Path::new("/native")),
        None
    );

    let home = tmp.path().join("home");
    let bottle_dir = home.join("Library/Application Support/CrossOver/Bottles/MyBottle");
    let root = bottle_dir.join("drive_c/Program Files (x86)/Steam");
    write_manifest(&root, &manifest("installdir", "RunningWithRifles", None));
    let c_library = bottle_dir.join("drive_c/SteamLibrary");
    write_manifest(
        &c_library,
        &manifest("installdir", "RunningWithRifles", None),
    );
    let lib_game = c_library.join("steamapps/common/RunningWithRifles");
    write_game_packages(&lib_game, &["Base"]);
    fs::write(
        root.join("steamapps/libraryfolders.vdf"),
        "\"libraryfolders\"\n{\n\t\"1\"\n\t{\n\t\t\"path\" \"C:\\\\SteamLibrary\"\n\t}\n}\n",
    )
    .unwrap();

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::MacOs, &FakeRegistry::new(), &env);
    let valid: Vec<&DetectedInstall> = installs.iter().filter(|item| item.valid).collect();
    assert_eq!(valid.len(), 1);
    assert_eq!(valid[0].path, norm(&lib_game));
    assert_eq!(valid[0].library_root, Some(norm(&c_library)));
    assert_eq!(valid[0].steam_root, Some(norm(&root)));
    let invalid = installs.iter().find(|item| !item.valid).unwrap();
    assert_eq!(invalid.reason, Some(DetectWarning::DriveMissing));
}

#[test]
fn manifest_state_flags_are_parsed_dec_and_hex() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let root = home.join(".local/share/Steam");
    write_manifest(
        &root,
        &manifest("installdir", "RunningWithRifles", Some("4")),
    );
    let root_game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&root_game, &["Base"]);

    let library = tmp.path().join("lib");
    write_manifest(
        &library,
        &manifest("installdir", "RunningWithRifles", Some("0x202")),
    );
    let library_game = library.join("steamapps/common/RunningWithRifles");
    write_game_packages(&library_game, &["Base"]);
    fs::write(
        root.join("steamapps/libraryfolders.vdf"),
        format!(
            "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\" \"{}\"\n\t}}\n}}\n",
            library.display()
        ),
    )
    .unwrap();

    let env = SteamEnv {
        home: Some(home),
        ..SteamEnv::empty()
    };
    let installs = detect_with(DetectPlatform::Linux, &FakeRegistry::new(), &env);
    assert_eq!(installs.len(), 2);
    let by_path = |path: &Path| {
        installs
            .iter()
            .find(|item| item.path == norm(path))
            .unwrap()
    };
    assert_eq!(by_path(&root_game).state_flags, Some(4));
    assert_eq!(by_path(&library_game).state_flags, Some(0x202));
    assert!(
        installs.iter().all(|item| item.valid),
        "StateFlags is not a validity gate"
    );
}

#[test]
fn validation_reasons_distinguish_layout_and_missing_packages() {
    let tmp = TempDir::new().unwrap();
    let standalone = tmp.path().join("Standalone");
    fs::create_dir_all(&standalone).unwrap();
    assert!(steam_library::game_library_roots(&standalone).is_empty());

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &standalone.to_string_lossy(),
    );
    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    assert!(!installs[0].valid);
    assert_eq!(installs[0].reason, Some(DetectWarning::NotASteamLayout));

    let tmp2 = TempDir::new().unwrap();
    let game = tmp2.path().join("lib/steamapps/common/RunningWithRifles");
    fs::create_dir_all(&game).unwrap();
    let mut registry2 = FakeRegistry::new();
    registry2.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &game.to_string_lossy(),
    );
    let installs2 = detect_with(DetectPlatform::Windows, &registry2, &SteamEnv::empty());
    assert_eq!(installs2.len(), 1);
    assert!(!installs2[0].valid);
    assert_eq!(installs2[0].reason, Some(DetectWarning::NotInstalled));
}

#[test]
fn valid_candidates_sort_before_invalid_uninstall() {
    let tmp = TempDir::new().unwrap();
    let missing_library = tmp.path().join("MissingSteamLibrary");
    let missing_game = missing_library.join("steamapps/common/RunningWithRifles");

    let root = tmp.path().join("Steam");
    write_manifest(
        &root,
        &manifest("installdir", "RunningWithRifles", Some("4")),
    );
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let mut registry = FakeRegistry::new();
    registry.set(
        Hive::Hkcu,
        r"Software\Valve\Steam",
        "SteamPath",
        &root.to_string_lossy(),
    );
    registry.set(
        Hive::Hklm,
        UNINSTALL_KEY,
        "InstallLocation",
        &missing_game.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 2);
    assert_eq!(installs[0].path, norm(&game));
    assert_eq!(installs[0].source, InstallSource::Manifest);
    assert!(installs[0].valid);
    assert_eq!(installs[1].path, missing_game);
    assert_eq!(installs[1].source, InstallSource::Uninstall);
    assert!(!installs[1].valid);
    assert_eq!(installs[1].reason, Some(DetectWarning::DriveMissing));
}

#[test]
fn source_rank_matches_credibility_order() {
    assert!(source_rank(InstallSource::Uninstall) > source_rank(InstallSource::Manifest));
    assert!(source_rank(InstallSource::Manifest) > source_rank(InstallSource::SteamPath));
    assert!(source_rank(InstallSource::SteamPath) > source_rank(InstallSource::WellKnown));
    assert!(source_rank(InstallSource::WellKnown) > source_rank(InstallSource::EnvFallback));
}

#[test]
fn uninstall_key_in_explicit_64bit_view_is_found() {
    let tmp = TempDir::new().unwrap();
    let game = tmp
        .path()
        .join("SteamLibrary/steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let mut registry = FakeRegistry::new();
    registry.set_view(
        Hive::Hklm,
        RegView::View64,
        UNINSTALL_KEY,
        "InstallLocation",
        &game.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert_eq!(installs[0].source, InstallSource::Uninstall);
    assert!(installs[0].valid);
}

#[test]
fn steam_root_in_explicit_32bit_view_is_found() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("Steam");
    write_manifest(
        &root,
        &manifest("installdir", "RunningWithRifles", Some("4")),
    );
    let game = root.join("steamapps/common/RunningWithRifles");
    write_game_packages(&game, &["Base"]);

    let mut registry = FakeRegistry::new();
    registry.set_view(
        Hive::Hklm,
        RegView::View32,
        r"SOFTWARE\Valve\Steam",
        "InstallPath",
        &root.to_string_lossy(),
    );

    let installs = detect_with(DetectPlatform::Windows, &registry, &SteamEnv::empty());
    assert_eq!(installs.len(), 1);
    assert_eq!(installs[0].path, norm(&game));
    assert_eq!(installs[0].source, InstallSource::Manifest);
    assert_eq!(installs[0].steam_root, Some(norm(&root)));
    assert!(installs[0].valid);
}
