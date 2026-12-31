use super::*;
use crate::rext::installer::BACKUPS_REL;
use crate::rext::pe::tests::managed_exe_fixture;
use crate::rext::state::{read_plugins_yaml, write_plugins_yaml};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};
use tempfile::TempDir;

const SHA_EXE: &str = "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec";
const DLL: &[u8] = b"MZ\x90\x00 synthetic command layer payload";
const CONFIG: &[u8] = b"# default config\nkey: default\n";

/// All writes happen inside a `std::env::temp_dir()` sandbox.
fn sandbox() -> TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    assert!(
        dir.path().starts_with(std::env::temp_dir()),
        "test sandbox escaped temp_dir: {:?}",
        dir.path()
    );
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, bytes).expect("write fixture");
}

fn sha_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn game_sandbox() -> (TempDir, PathBuf) {
    let dir = sandbox();
    let game = dir.path().join("game");
    fs::create_dir_all(&game).expect("game dir");
    (dir, game)
}

fn core_manifest(version: &str, compat: &str) -> String {
    let sha = sha_hex(b"MZ-core");
    format!(
        "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: {version}\n\
             rextcoreCompatVersion: {compat}\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA_EXE}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
    )
}

fn install_core(game: &Path) {
    let core = game.join("RExtPlugins/RExtCore");
    write(
        &core.join("manifest.yaml"),
        core_manifest("1.2.2", "1.0.0").as_bytes(),
    );
    write(&core.join("RExtCore.dll"), b"MZ-core");
    // A managed game EXE: without one the core derives `broken`
    // (spec §8.5).
    write(&game.join("rwr_game.exe"), &managed_exe_fixture());
}

/// Installed core whose declared game build is the EXE on disk, so the
/// core reads as `disabled` (pristine build, no backup required).
fn install_disabled_core(game: &Path) {
    let exe = managed_exe_fixture();
    let exe_sha = sha_hex(&exe);
    let sha = sha_hex(b"MZ-core");
    let manifest = format!(
        "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: 1.2.2\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {exe_sha}\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             \x20   rwr_game.exe:\n\
             \x20     patchedSectionFingerprint: null\n\
             \x20     writes: []\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
    );
    let core = game.join("RExtPlugins/RExtCore");
    write(&core.join("manifest.yaml"), manifest.as_bytes());
    write(&core.join("RExtCore.dll"), b"MZ-core");
    write(&game.join("rwr_game.exe"), &exe);
}

fn installed_plugin_manifest(
    name: &str,
    version: &str,
    dependencies: &[(String, String)],
) -> String {
    let sha = sha_hex(b"MZ");
    let mut text = format!(
        "schemaVersion: 1\n\
             kind: plugin\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: {name}.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA_EXE}\n"
    );
    if !dependencies.is_empty() {
        text.push_str("dependencies:\n");
        for (dependency, range) in dependencies {
            text.push_str(&format!("  {dependency}: '{range}'\n"));
        }
    }
    text.push_str(&format!(
        "files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{name}.dll\n\
             \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
    ));
    text
}

fn install_fixture_plugin(
    game: &Path,
    name: &str,
    version: &str,
    dependencies: &[(String, String)],
) {
    let dir = plugin_dir(game, name);
    write(
        &dir.join("manifest.yaml"),
        installed_plugin_manifest(name, version, dependencies).as_bytes(),
    );
    write(&dir.join(format!("{name}.dll")), b"MZ");
}

struct PackageSpec {
    name: String,
    version: String,
    dll: Vec<u8>,
    config: Option<(String, Vec<u8>)>,
    preview: Option<(String, Vec<u8>)>,
    dependencies: Vec<(String, String)>,
}

impl PackageSpec {
    fn plugin(name: &str, version: &str) -> Self {
        Self {
            name: name.to_string(),
            version: version.to_string(),
            dll: DLL.to_vec(),
            config: None,
            preview: None,
            dependencies: Vec::new(),
        }
    }

    fn dependency(mut self, name: &str, range: &str) -> Self {
        self.dependencies
            .push((name.to_string(), range.to_string()));
        self
    }

    fn with_config(mut self, file: &str, bytes: &[u8]) -> Self {
        self.config = Some((file.to_string(), bytes.to_vec()));
        self
    }

    fn with_preview(mut self, file: &str, bytes: &[u8]) -> Self {
        self.preview = Some((file.to_string(), bytes.to_vec()));
        self
    }

    fn manifest_yaml(&self) -> String {
        let dll_sha = sha_hex(&self.dll);
        let name = &self.name;
        let mut text = format!(
            "schemaVersion: 1\n\
                 kind: plugin\n\
                 name: {name}\n\
                 version: {version}\n\
                 rextcoreCompatVersion: 1.0.0\n\
                 entryDll: {name}.dll\n\
                 originalInfo:\n\
                 \x20 rwr_game.exe:\n\
                 \x20   originalExeSha256: {SHA_EXE}\n\
                 files:\n\
                 \x20 plugin:\n\
                 \x20 - path: payload/plugin/{name}.dll\n\
                 \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
                 \x20   sha256: {dll_sha}\n",
            version = self.version,
        );
        match &self.config {
            Some((file, bytes)) => text.push_str(&format!(
                "  config:\n\
                     \x20 - path: payload/config/{file}\n\
                     \x20   target: RExtPlugins/Configs/{name}/{file}\n\
                     \x20   sha256: {sha}\n\
                     \x20 gameFiles: []\n",
                sha = sha_hex(bytes),
            )),
            None => text.push_str("  gameFiles: []\n  config: []\n"),
        }
        if !self.dependencies.is_empty() {
            text.push_str("dependencies:\n");
            for (name, range) in &self.dependencies {
                text.push_str(&format!("  {name}: '{range}'\n"));
            }
        }
        if let Some((file, _)) = &self.preview {
            text.push_str(&format!("preview: {file}\n"));
        }
        text
    }

    fn zip_entries(&self) -> Vec<(String, Vec<u8>)> {
        let mut entries = vec![
            (
                "manifest.yaml".to_string(),
                self.manifest_yaml().into_bytes(),
            ),
            (
                format!("payload/plugin/{}.dll", self.name),
                self.dll.clone(),
            ),
        ];
        if let Some((file, bytes)) = &self.config {
            entries.push((format!("payload/config/{file}"), bytes.clone()));
        }
        if let Some((file, bytes)) = &self.preview {
            entries.push((file.clone(), bytes.clone()));
        }
        entries
    }
}

/// Build an in-memory `.rextpkg` archive, so preview extraction tests do
/// not need a package on disk.
fn zip_bytes(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut buffer = std::io::Cursor::new(Vec::new());
    let mut zip = zip::ZipWriter::new(&mut buffer);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        zip.start_file(name, options).expect("zip entry");
        zip.write_all(bytes).expect("write zip entry");
    }
    zip.finish().expect("finish zip");
    buffer.into_inner()
}

fn write_package(path: &Path, spec: &PackageSpec) {
    write(path, &zip_bytes(&spec.zip_entries()));
}

fn package_path(sandbox: &Path, spec: &PackageSpec) -> PathBuf {
    let path = sandbox.join(format!("{}-{}.rextpkg", spec.name, spec.version));
    write_package(&path, spec);
    path
}

/// Minimal valid `kind: core` Workshop package (spec §6.3).
fn write_core_package(path: &Path) {
    let dll = b"MZ-core-package";
    let manifest = format!(
        "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: 2.0.0\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {sha_exe}\n\
             \x20   gameVersionLabel: 1.98.1\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             \x20   rwr_game.exe:\n\
             \x20     patchedSectionFingerprint: null\n\
             \x20     writes:\n\
             \x20     - foa: 4096\n\
             \x20       bytes: aw==\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n",
        sha_exe = SHA_EXE,
        sha = sha_hex(dll),
    );
    let file = fs::File::create(path).expect("create core package");
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    zip.start_file("manifest.yaml", options).expect("zip entry");
    zip.write_all(manifest.as_bytes()).expect("write manifest");
    zip.start_file("payload/plugin/RExtCore.dll", options)
        .expect("zip entry");
    zip.write_all(dll).expect("write dll");
    zip.finish().expect("finish zip");
}

fn plugin_dir(game: &Path, name: &str) -> PathBuf {
    game.join(format!("RExtPlugins/SubPlugins/{name}"))
}

fn config_dir(game: &Path, name: &str) -> PathBuf {
    game.join(format!("RExtPlugins/Configs/{name}"))
}

fn defaults_dir(game: &Path, name: &str) -> PathBuf {
    game.join(format!("RExtPlugins/.rext-manager/defaults/{name}"))
}

fn plugins_yaml_path(game: &Path) -> PathBuf {
    game.join("RExtPlugins/plugins.yaml")
}

fn assert_file(path: &Path, expected: &[u8]) {
    assert_eq!(
        fs::read(path).expect("read fixture"),
        expected,
        "unexpected content at {}",
        path.display()
    );
}

fn assert_absent(path: &Path) {
    assert!(!path.exists(), "unexpected path {}", path.display());
}

/// Full game-directory snapshot (paths plus file hashes), including the
/// manager directory so the lock test detects any side effect.
fn snapshot(root: &Path) -> BTreeMap<String, Option<String>> {
    fn walk(root: &Path, current: &Path, entries: &mut BTreeMap<String, Option<String>>) {
        let Ok(dir) = fs::read_dir(current) else {
            return;
        };
        for entry in dir.flatten() {
            let path = entry.path();
            let relative = path
                .strip_prefix(root)
                .expect("walk below root")
                .to_string_lossy()
                .replace('\\', "/");
            match fs::symlink_metadata(&path) {
                Ok(metadata) if metadata.is_dir() => {
                    entries.insert(format!("{relative}/"), None);
                    walk(root, &path, entries);
                }
                Ok(_) => {
                    entries.insert(
                        relative,
                        Some(sha_hex(&fs::read(&path).unwrap_or_default())),
                    );
                }
                Err(_) => {}
            }
        }
    }
    let mut entries = BTreeMap::new();
    walk(root, root, &mut entries);
    entries
}

/// Test-only override for the real `tasklist` probe. The lock serializes
/// tests that flip the switch; `Drop` always restores "not running".
struct GameRunningGuard {
    _lock: MutexGuard<'static, ()>,
}

impl GameRunningGuard {
    fn enter(running: bool) -> Self {
        let lock = TEST_GAME_STATE_LOCK
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        TEST_GAME_RUNNING.store(running, Ordering::SeqCst);
        Self { _lock: lock }
    }
}

impl Drop for GameRunningGuard {
    fn drop(&mut self) {
        TEST_GAME_RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Serializes tests that drive the shared [`GAME_PROBE_CACHE`].
static GAME_PROBE_CACHE_TEST_LOCK: Mutex<()> = Mutex::new(());

/// Run `body` against an empty probe cache.
fn with_empty_probe_cache<R>(body: impl FnOnce() -> R) -> R {
    let _lock = GAME_PROBE_CACHE_TEST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    *game_probe_cache() = None;
    body()
}

fn assert_view_round_trip<T>(view: &T, keys: &[&str])
where
    T: Serialize + serde::de::DeserializeOwned + std::fmt::Debug + PartialEq,
{
    let json = serde_json::to_value(view).expect("serialize view");
    for key in keys {
        assert!(json.get(*key).is_some(), "missing camelCase key {key}");
    }
    let parsed: T = serde_json::from_value(json).expect("deserialize view");
    assert_eq!(&parsed, view);
}

#[cfg(target_os = "windows")]
fn long_running_command() -> Command {
    let mut command = Command::new("ping");
    command.args(["-n", "30", "127.0.0.1"]);
    command
}

#[cfg(not(target_os = "windows"))]
fn long_running_command() -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", "sleep 30"]);
    command
}

#[test]
fn rext_game_running_blocks_every_mutation_without_side_effects() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");
    let package = package_path(dir.path(), &PackageSpec::plugin("Gamma", "1.0.0"));
    let before = snapshot(&game);

    let attempts: Vec<(&str, Result<(), SerializedError>)> = vec![
        (
            "install",
            install_rext(&game, &package, false, true).map(|_| ()),
        ),
        (
            "install and enable",
            install_rext(&game, &package, true, true).map(|_| ()),
        ),
        ("enable", enable_rext(&game, "Beta", true).map(|_| ())),
        (
            "disable",
            disable_rext(&game, "Alpha", false, true).map(|_| ()),
        ),
        (
            "cascade disable",
            disable_rext(&game, "Alpha", true, true).map(|_| ()),
        ),
        (
            "uninstall",
            uninstall_rext(&game, "Beta", false, false, true).map(|_| ()),
        ),
    ];

    for (label, attempt) in attempts {
        let error = attempt.expect_err(&format!("{label} must be blocked"));
        assert_eq!(error.code, "rext.game_running", "{label}");
        assert_eq!(error.spec_ref, "§9.2", "{label}");
        assert_eq!(snapshot(&game), before, "{label} changed the game tree");
    }
}

#[test]
fn rext_install_installs_without_enabling() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let package = package_path(
        dir.path(),
        &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
    );

    let result = install_rext(&game, &package, false, false).expect("install");

    assert_eq!(result.install.name, "Alpha");
    assert_eq!(result.install.version, "1.0.0");
    assert_eq!(result.install.status, "installed");
    assert!(result.enable.is_none());
    assert_file(&plugin_dir(&game, "Alpha").join("Alpha.dll"), DLL);
    assert_file(&config_dir(&game, "Alpha").join("alpha.yaml"), CONFIG);
    assert_eq!(
        result.install.config_installed,
        vec!["RExtPlugins/Configs/Alpha/alpha.yaml".to_string()]
    );
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        Vec::<String>::new()
    );
    assert!(
        crate::rext::installer::manager_dir(&game).is_dir(),
        "management root must be <game>/RExtPlugins/.rext-manager"
    );

    let json = serde_json::to_value(&result).expect("serialize install view");
    assert!(json["install"].get("installedDir").is_some());
    assert!(json["install"].get("configInstalled").is_some());
    assert!(json.get("enable").is_none(), "enable step omitted");
    let round_trip: InstallView = serde_json::from_value(json).expect("deserialize install view");
    assert_eq!(round_trip, result);
}

#[test]
fn rext_install_and_enable_adds_plugin_to_plugins_yaml() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

    let result = install_rext(&game, &package, true, false).expect("install and enable");

    let enable = result.enable.as_ref().expect("enable step");
    assert!(result.enable_error.is_none());
    assert_eq!(result.install.name, "Alpha");
    assert_eq!(enable.name, "Alpha");
    assert_eq!(enable.status, "enabled");
    assert_eq!(enable.enabled, vec!["Alpha".to_string()]);
    assert!(enable.changed);
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        vec!["Alpha".to_string()]
    );

    let json = serde_json::to_value(&result).expect("serialize install view");
    assert!(json["install"].get("installedDir").is_some());
    assert!(json["enable"].get("changed").is_some());
    let round_trip: InstallView = serde_json::from_value(json).expect("deserialize install view");
    assert_eq!(round_trip, result);
}

// TC-IE-003 (command layer): a failing enable step keeps the install and
// crosses the boundary as a structured `enableError` instead of an error.
#[test]
fn rext_install_and_enable_reports_partial_success_in_view() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Base", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Mid",
        "1.0.0",
        &[("Base".to_string(), ">=1.0.0".to_string())],
    );
    fs::remove_file(plugin_dir(&game, "Base").join("Base.dll")).expect("break Base");
    let package = package_path(
        dir.path(),
        &PackageSpec::plugin("Top", "1.0.0").dependency("Mid", ">=1.0.0"),
    );

    let result = install_rext(&game, &package, true, false).expect("install succeeds");

    assert_eq!(result.install.name, "Top");
    assert_eq!(result.install.status, "installed");
    assert!(result.enable.is_none(), "the target must not be enabled");
    let error = result
        .enable_error
        .as_ref()
        .expect("structured enable failure");
    assert_eq!(error.code, "installer.dependency_unreadable");
    assert_eq!(error.spec_ref, "§9.8");
    assert!(!error.message.is_empty());
    assert!(
        read_plugins_yaml(&plugins_yaml_path(&game))
            .expect("plugins.yaml")
            .is_empty(),
        "the target stays out of plugins.yaml when the enable step fails"
    );

    let json = serde_json::to_value(&result).expect("serialize install view");
    assert!(json.get("enable").is_none(), "enable step omitted");
    assert_eq!(
        json["enableError"]["code"],
        "installer.dependency_unreadable"
    );
    assert!(json["enableError"]["message"].as_str().is_some());
    let round_trip: InstallView = serde_json::from_value(json).expect("deserialize install view");
    assert_eq!(round_trip, result);
}

#[test]
fn rext_enable_appends_to_existing_plugins_yaml() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()]).expect("plugins.yaml");

    let result = enable_rext(&game, "Beta", false).expect("enable");

    assert_eq!(result.name, "Beta");
    assert_eq!(result.status, "enabled");
    assert_eq!(
        result.enabled,
        vec!["Alpha".to_string(), "Beta".to_string()]
    );
    assert!(result.changed);
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        vec!["Alpha".to_string(), "Beta".to_string()]
    );

    let view = scan_rext(&game, &[], &[]).expect("scan");
    let alpha = view
        .plugins
        .iter()
        .find(|plugin| plugin.name == "Alpha")
        .expect("Alpha");
    let beta = view
        .plugins
        .iter()
        .find(|plugin| plugin.name == "Beta")
        .expect("Beta");
    assert_eq!(alpha.order, Some(1));
    assert_eq!(beta.order, Some(2));
    assert_view_round_trip(&result, &["name", "status", "enabled", "changed"]);
}

#[test]
fn rext_enable_is_idempotent_for_enabled_plugin() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()]).expect("plugins.yaml");
    let yaml = fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml");
    let before = snapshot(&game);

    let result = enable_rext(&game, "alpha", false).expect("idempotent enable");

    assert_eq!(result.name, "Alpha");
    assert_eq!(result.status, "enabled");
    assert_eq!(result.enabled, vec!["Alpha".to_string()]);
    assert!(!result.changed);
    assert_eq!(
        fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml"),
        yaml
    );
    assert_eq!(snapshot(&game), before, "idempotent enable wrote files");
}

#[test]
fn rext_disable_is_idempotent_for_disabled_plugin() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write_plugins_yaml(&plugins_yaml_path(&game), &["Beta".to_string()]).expect("plugins.yaml");
    let yaml = fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml");
    let before = snapshot(&game);

    for cascade in [false, true] {
        let result = disable_rext(&game, "Alpha", cascade, false).expect("idempotent disable");

        assert_eq!(result.name, "Alpha");
        assert_eq!(result.status, "installed");
        assert_eq!(result.enabled, vec!["Beta".to_string()]);
        assert!(result.cascaded.is_empty());
        assert!(result.removed.is_empty());
        assert!(!result.changed);
        assert_eq!(
            fs::read(plugins_yaml_path(&game)).expect("read plugins.yaml"),
            yaml
        );
        assert_eq!(snapshot(&game), before, "idempotent disable wrote files");
    }
}

#[test]
fn rext_disable_removes_only_the_requested_plugin() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let result = disable_rext(&game, "Alpha", false, false).expect("disable");

    assert_eq!(result.name, "Alpha");
    assert_eq!(result.status, "installed");
    assert_eq!(result.enabled, vec!["Beta".to_string()]);
    assert!(result.cascaded.is_empty());
    assert_eq!(result.removed, vec!["Alpha".to_string()]);
    assert!(result.changed);
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        vec!["Beta".to_string()]
    );
    assert!(plugin_dir(&game, "Alpha").is_dir(), "code must be kept");
    assert_view_round_trip(
        &result,
        &[
            "name", "status", "enabled", "cascaded", "removed", "changed",
        ],
    );
}

#[test]
fn rext_disable_cascades_to_enabled_dependents() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let result = disable_rext(&game, "Alpha", true, false).expect("cascade disable");

    assert_eq!(result.enabled, Vec::<String>::new());
    assert_eq!(result.cascaded, vec!["Beta".to_string()]);
    assert_eq!(
        result.removed,
        vec!["Beta".to_string(), "Alpha".to_string()]
    );
    assert!(result.changed);
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        Vec::<String>::new()
    );
    assert_view_round_trip(
        &result,
        &[
            "name", "status", "enabled", "cascaded", "removed", "changed",
        ],
    );
}

#[test]
fn rext_uninstall_keeps_user_config_by_default() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let package = package_path(
        dir.path(),
        &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
    );
    install_rext(&game, &package, false, false).expect("install");

    let result = uninstall_rext(&game, "Alpha", false, false, false).expect("uninstall");

    assert_eq!(result.name, "Alpha");
    assert!(result.removed_config_dir.is_none());
    assert_eq!(
        result.retained_config_dir.as_deref(),
        Some(config_dir(&game, "Alpha").display().to_string().as_str())
    );
    assert_absent(&plugin_dir(&game, "Alpha"));
    assert_absent(&defaults_dir(&game, "Alpha"));
    assert!(result.removed_defaults_dir.is_some());
    assert_file(&config_dir(&game, "Alpha").join("alpha.yaml"), CONFIG);

    let json = serde_json::to_value(&result).expect("serialize uninstall view");
    assert!(json.get("removedPluginDir").is_some());
    assert!(json.get("retainedConfigDir").is_some());
    assert!(json.get("removedConfigDir").is_none());
    let round_trip: UninstallReportView =
        serde_json::from_value(json).expect("deserialize uninstall view");
    assert_eq!(round_trip, result);
}

#[test]
fn rext_uninstall_removes_config_on_request() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let package = package_path(
        dir.path(),
        &PackageSpec::plugin("Alpha", "1.0.0").with_config("alpha.yaml", CONFIG),
    );
    install_rext(&game, &package, false, false).expect("install");

    let result = uninstall_rext(&game, "Alpha", true, false, false).expect("uninstall");

    assert_eq!(
        result.removed_config_dir.as_deref(),
        Some(config_dir(&game, "Alpha").display().to_string().as_str())
    );
    assert!(result.retained_config_dir.is_none());
    assert_absent(&plugin_dir(&game, "Alpha"));
    assert_absent(&config_dir(&game, "Alpha"));

    assert_view_round_trip(
        &result,
        &["name", "removedPluginDir", "removedConfigDir", "txid"],
    );
}

// TC-UN-008 (command layer): `force = true` cascades the enabled
// dependents through the command view.
#[test]
fn rext_uninstall_force_cascades_enabled_dependents() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let error = uninstall_rext(&game, "Alpha", false, false, false)
        .expect_err("enabled dependent blocks the uninstall");
    assert_eq!(error.code, "installer.dependents_enabled");

    let result = uninstall_rext(&game, "Alpha", false, true, false).expect("forced cascade");
    assert_eq!(result.name, "Alpha");
    assert_eq!(result.cascaded, vec!["Beta".to_string()]);
    assert_absent(&plugin_dir(&game, "Alpha"));
    assert_absent(&plugin_dir(&game, "Beta"));
    assert!(read_plugins_yaml(&plugins_yaml_path(&game))
        .expect("plugins.yaml")
        .is_empty());
    assert_view_round_trip(&result, &["name", "cascaded", "removedPluginDir", "txid"]);
}

#[test]
fn rext_errors_are_serialized_with_code_and_camel_case_spec_ref() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let error = enable_rext(&game, "Alpha", true).expect_err("game running");
    let value = serde_json::to_value(&error).expect("serialize error");
    let object = value.as_object().expect("error object");
    assert_eq!(
        object.get("code").and_then(|value| value.as_str()),
        Some("rext.game_running")
    );
    assert_eq!(
        object.get("specRef").and_then(|value| value.as_str()),
        Some("§9.2")
    );
    assert!(object
        .get("message")
        .and_then(|value| value.as_str())
        .is_some_and(|message| !message.is_empty()));
    assert!(!object.contains_key("spec_ref"), "camelCase keys only");
    assert!(
        !object.contains_key("details"),
        "the lock error carries no payload"
    );
    let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize error");
    assert_eq!(round_trip, error);

    // Dependency blockers carry structured details for the UI; the message
    // must not leak Rust enum names or source chains.
    let error = disable_rext(&game, "Alpha", false, false).expect_err("required by Beta");
    assert_eq!(error.code, "installer.required_by_enabled");
    assert_eq!(error.spec_ref, "§9.10");
    assert!(!error.message.contains("RequiredByEnabled"));
    let value = serde_json::to_value(&error).expect("serialize details");
    assert_eq!(value["details"]["name"], "Alpha");
    assert_eq!(value["details"]["dependents"][0], "Beta");
    let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize details");
    assert_eq!(round_trip, error);

    let no_core = game_sandbox();
    let package = package_path(dir.path(), &PackageSpec::plugin("Gamma", "1.0.0"));
    let error =
        install_rext(no_core.1.as_path(), &package, false, false).expect_err("missing core");
    assert_eq!(error.code, "installer.core_not_installed");
    assert_eq!(error.spec_ref, "§9.8");
    assert!(!error.message.contains("CoreNotInstalled"));
    let value = serde_json::to_value(&error).expect("serialize installer error");
    assert_eq!(
        value.get("specRef").and_then(|value| value.as_str()),
        Some("§9.8")
    );
}

#[test]
fn rext_missing_game_dir_returns_structured_errors() {
    let dir = sandbox();
    let missing = dir.path().join("missing-game");
    let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

    let error = scan_rext(&missing, &[], &[]).expect_err("scan must fail");
    assert_eq!(error.code, "scanner.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");

    let attempts = [
        install_rext(&missing, &package, false, false).map(|_| ()),
        enable_rext(&missing, "Alpha", false).map(|_| ()),
        disable_rext(&missing, "Alpha", false, false).map(|_| ()),
        uninstall_rext(&missing, "Alpha", false, false, false).map(|_| ()),
    ];
    for attempt in attempts {
        let error = attempt.expect_err("missing game dir must fail");
        assert_eq!(error.code, "state.game_dir_missing");
        assert_eq!(error.spec_ref, "§9.2");
        assert!(error.message.contains("missing-game"));
    }

    let empty = Path::new("");
    let error = scan_rext(empty, &[], &[]).expect_err("empty scan path");
    assert_eq!(error.code, "scanner.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");
    assert_eq!(error.message, "game directory is not configured");
    let error = install_rext(empty, &package, false, false).expect_err("empty install path");
    assert_eq!(error.code, "state.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");
    assert_eq!(error.message, "game directory is not configured");
    let error = enable_rext(empty, "Alpha", false).expect_err("empty enable path");
    assert_eq!(error.code, "state.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");
    assert_eq!(error.message, "game directory is not configured");

    // Guard order: an unconfigured directory wins over the running lock.
    let error = enable_rext(empty, "Alpha", true).expect_err("guard order");
    assert_eq!(error.code, "state.game_dir_missing");

    let whitespace = Path::new("   ");
    let error = scan_rext(whitespace, &[], &[]).expect_err("whitespace scan path");
    assert_eq!(error.code, "scanner.game_dir_missing");

    let relative = Path::new("relative/game");
    let error = scan_rext(relative, &[], &[]).expect_err("relative scan path");
    assert_eq!(error.code, "rext.game_dir_invalid");
    assert_eq!(error.spec_ref, "§9.2");
    let error = install_rext(relative, &package, false, false).expect_err("relative install path");
    assert_eq!(error.code, "rext.game_dir_invalid");
    assert_eq!(error.spec_ref, "§9.2");

    #[cfg(target_os = "windows")]
    assert!(
        ensure_game_dir_configured(Path::new(r"\\server\share\game"), "state.game_dir_missing")
            .is_ok(),
        "UNC paths must be accepted"
    );
}

#[test]
fn rext_scan_merges_installed_and_workshop_views() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write_plugins_yaml(&plugins_yaml_path(&game), &["Alpha".to_string()]).expect("plugins.yaml");

    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write_package(
        &workshop.join("Alpha-1.1.0.rextpkg"),
        &PackageSpec::plugin("Alpha", "1.1.0"),
    );
    write(&workshop.join("Broken.rextpkg"), b"not a zip archive");

    let view = scan_rext(&game, std::slice::from_ref(&workshop), &[]).expect("scan");

    let core = view.core.as_ref().expect("core view");
    // The fixture game EXE is a managed modification (spec §8.5).
    assert_eq!(core.status, "active");
    assert_eq!(core.name.as_deref(), Some("RExtCore"));
    assert_eq!(core.version.as_deref(), Some("1.2.2"));
    assert_eq!(core.rextcore_compat_version.as_deref(), Some("1.0.0"));
    assert!(core.broken_reasons.is_empty());
    assert_eq!(view.enabled, vec!["Alpha".to_string()]);

    let alpha = view
        .plugins
        .iter()
        .find(|plugin| plugin.name == "Alpha")
        .expect("Alpha");
    assert_eq!(alpha.status, "enabled");
    assert_eq!(alpha.order, Some(1));
    assert_eq!(alpha.version.as_deref(), Some("1.0.0"));
    let beta = view
        .plugins
        .iter()
        .find(|plugin| plugin.name == "Beta")
        .expect("Beta");
    assert_eq!(beta.status, "installed");
    assert_eq!(beta.order, None);

    assert_eq!(view.available.len(), 1);
    let package = &view.available[0];
    assert_eq!(package.name, "Alpha");
    assert_eq!(package.version, "1.1.0");
    assert_eq!(package.rextcore_compat_version, "1.0.0");
    assert!(package.compatible);
    assert!(package.needs_update);

    assert_eq!(view.incompatible.len(), 1);
    assert_eq!(view.incompatible[0].name, "Broken.rextpkg");
    assert_eq!(view.incompatible[0].error.code, "package.zip");
    assert_eq!(view.incompatible[0].error.spec_ref, "§3.2");
    assert!(view.warnings.is_empty());

    let json = serde_json::to_value(&view).expect("serialize scan view");
    assert!(json["available"][0].get("rextcoreCompatVersion").is_some());
    assert!(json["available"][0].get("needsUpdate").is_some());
    assert!(json["plugins"][0].get("brokenReasons").is_some());
    let round_trip: ScanView = serde_json::from_value(json).expect("deserialize scan view");
    assert_eq!(round_trip, view);

    let without_workshop = scan_rext(&game, &[], &[]).expect("scan without workshop");
    assert!(without_workshop.available.is_empty());
    assert!(without_workshop.incompatible.is_empty());
    assert_eq!(without_workshop.enabled, vec!["Alpha".to_string()]);

    let empty_workshop = scan_rext(&game, &[PathBuf::from("")], &[])
        .expect("empty workshop path means not configured");
    assert!(empty_workshop.available.is_empty());
    assert!(empty_workshop.incompatible.is_empty());
}

/// `rext_package_kind` routes the file dialog: plugin packages report
/// `plugin`, core packages report `core`, and a corrupt file fails with
/// the structured package error instead of a generic message (spec §3).
#[test]
fn rext_package_kind_detects_core_and_plugin() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));
    let plugin_path = package_path(&workshop, &PackageSpec::plugin("Alpha", "1.0.0"));
    let core_path = workshop.join("RExtCore-2.0.0.rextpkg");

    assert_eq!(
        package_kind_blocking(plugin_path.display().to_string()).expect("plugin kind"),
        "plugin"
    );
    assert_eq!(
        package_kind_blocking(core_path.display().to_string()).expect("core kind"),
        "core"
    );
    let corrupt = workshop.join("corrupt.rextpkg");
    write(&corrupt, b"not a zip archive");
    let error = package_kind_blocking(corrupt.display().to_string()).expect_err("corrupt package");
    assert!(
        error.code.starts_with("package."),
        "unexpected code {}",
        error.code
    );
}

/// The backups entry is only offered once the directory exists; before the
/// first core install it maps to a structured error (spec §9.12).
#[test]
fn backups_dir_reports_missing_directory() {
    let (_dir, game) = game_sandbox();

    let error = backups_dir(&game.to_string_lossy()).expect_err("missing backups folder");

    assert_eq!(error.code, "rext.backups_missing");
    assert_eq!(error.spec_ref, "§9.12");
}

#[test]
fn backups_dir_resolves_existing_directory() {
    let (_dir, game) = game_sandbox();
    fs::create_dir_all(game.join(BACKUPS_REL)).expect("backups dir");

    let path = backups_dir(&game.to_string_lossy()).expect("existing backups folder");

    assert_eq!(path, game.join(BACKUPS_REL));
    // Regression: BACKUPS_REL embeds forward slashes and Path::join keeps
    // them; Explorer opens the user profile for such mixed-separator
    // command line arguments. The shell-facing path must be native.
    #[cfg(windows)]
    assert!(
        !path.to_string_lossy().contains('/'),
        "mixed separators leak to Explorer: {}",
        path.display()
    );
}

/// `native_separators` rebuilds the path from components, so embedded
/// forward slashes become platform separators (unit-level, platform
/// independent via the string form).
#[test]
fn native_separators_rebuilds_embedded_forward_slashes() {
    let mixed = if cfg!(windows) {
        std::path::PathBuf::from("C:\\game").join("RExtPlugins/.rext-manager/backups")
    } else {
        std::path::PathBuf::from("/game").join("RExtPlugins/.rext-manager/backups")
    };
    let rebuilt = native_separators(&mixed);
    let text = rebuilt.to_string_lossy();
    let separator = std::path::MAIN_SEPARATOR_STR;
    assert!(
        !text.contains('/') || separator == "/",
        "forward slash survived normalization: {text}"
    );
    assert_eq!(
        Path::new(text.as_ref()),
        mixed,
        "components must be preserved"
    );
}

/// Retention keeps `limit` candidates and removes the oldest first. The
/// list is ordered by the supplied modification times, not by directory
/// name (transaction ids are not sortable), and only `excess` entries are
/// touched (TASK #2).
#[test]
fn prune_oldest_removes_oldest_candidates_and_respects_limit() {
    let dir = sandbox();
    let oldest = dir.path().join("oldest");
    let middle = dir.path().join("middle");
    let newest = dir.path().join("newest");
    for path in [&oldest, &middle, &newest] {
        fs::create_dir_all(path).expect("candidate dir");
        write(&path.join("payload.bin"), b"backup");
    }
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000);
    let candidates = vec![
        (newest.clone(), base + Duration::from_secs(20)),
        (oldest.clone(), base),
        (middle.clone(), base + Duration::from_secs(10)),
    ];

    let (pruned, failed) = prune_oldest(&candidates, 2);

    assert!(failed.is_empty(), "unexpected failures: {failed:?}");
    assert_eq!(pruned, vec![oldest.display().to_string()]);
    assert!(!oldest.exists(), "the oldest backup must be removed");
    assert!(middle.exists(), "the remaining limit must be honored");
    assert!(newest.exists(), "the newest backup must survive");
}

/// A candidate that cannot be deleted is reported and skipped; the pass
/// still prunes the rest instead of failing as a whole (TASK #2).
#[test]
fn prune_oldest_skips_failed_removals_and_continues() {
    let dir = sandbox();
    let missing = dir.path().join("missing");
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    fs::create_dir_all(&old).expect("old dir");
    fs::create_dir_all(&new).expect("new dir");
    let base = SystemTime::UNIX_EPOCH + Duration::from_secs(5_000);
    let candidates = vec![
        (missing.clone(), base),
        (old.clone(), base + Duration::from_secs(1)),
        (new.clone(), base + Duration::from_secs(2)),
    ];

    let (pruned, failed) = prune_oldest(&candidates, 1);

    assert_eq!(failed, vec![missing.display().to_string()]);
    assert_eq!(pruned, vec![old.display().to_string()]);
    assert!(!old.exists(), "the next oldest must still be pruned");
    assert!(new.exists(), "the newest backup must survive");
}

/// `backups/original/` (pristine EXE baseline) and `backups/game-files/`
/// (overwritten game files restored on uninstall) are never transaction
/// candidates, and the name match is case-insensitive (TASK #2).
#[test]
fn prune_backups_excludes_protected_directories() {
    let (_dir, game) = game_sandbox();
    let backups = game.join(BACKUPS_REL);
    for name in ["tx-a", "tx-b", "tx-c"] {
        fs::create_dir_all(backups.join(name)).expect("transaction dir");
    }
    fs::create_dir_all(backups.join("Original")).expect("original dir");
    fs::create_dir_all(backups.join("game-files")).expect("game files dir");

    let report = prune_backups(&game.to_string_lossy(), 1).expect("prune report");

    assert!(report.failed.is_empty(), "unexpected failures: {report:?}");
    assert_eq!(report.pruned.len(), 2, "only the excess must be pruned");
    assert_eq!(report.remaining, 1);
    assert!(
        backups.join("Original").is_dir(),
        "the original baseline must never be pruned"
    );
    assert!(
        backups.join("game-files").is_dir(),
        "persistent game-file backups must never be pruned"
    );
    assert_eq!(
        fs::read_dir(&backups).expect("backups dir").count(),
        3,
        "one transaction dir plus the two protected dirs must remain"
    );
}

/// A limit below 1 is clamped to 1: a misconfigured value must never wipe
/// every transaction backup, including the one just written (TASK #2).
#[test]
fn prune_backups_clamps_zero_limit_to_one() {
    let (_dir, game) = game_sandbox();
    let backups = game.join(BACKUPS_REL);
    for name in ["tx-a", "tx-b", "tx-c"] {
        fs::create_dir_all(backups.join(name)).expect("transaction dir");
    }

    let report = prune_backups(&game.to_string_lossy(), 0).expect("prune report");

    assert!(report.failed.is_empty(), "unexpected failures: {report:?}");
    assert_eq!(report.pruned.len(), 2, "limit 0 must behave like limit 1");
    assert_eq!(report.remaining, 1);
    assert_eq!(
        fs::read_dir(&backups).expect("backups dir").count(),
        1,
        "exactly one transaction dir must remain"
    );
}

/// A game directory that never ran a mutation has no backups root; the
/// prune is a no-op instead of an error (TASK #2).
#[test]
fn prune_backups_reports_zero_when_backups_missing() {
    let (_dir, game) = game_sandbox();

    let report = prune_backups(&game.to_string_lossy(), 20).expect("zero report");
    assert_eq!(
        report,
        PruneReport {
            pruned: Vec::new(),
            failed: Vec::new(),
            remaining: 0,
        }
    );
}

/// The public Tauri command returns the same zero report through the
/// serialization boundary (TASK #2).
#[test]
fn rext_prune_backups_reports_zero_when_backups_missing() {
    let (_dir, game) = game_sandbox();

    let report =
        tauri::async_runtime::block_on(rext_prune_backups(game.to_string_lossy().to_string(), 20))
            .expect("zero report");

    assert_eq!(
        report,
        PruneReport {
            pruned: Vec::new(),
            failed: Vec::new(),
            remaining: 0,
        }
    );
    assert!(!game.join(BACKUPS_REL).exists());
}

/// Preview extraction from an in-memory archive: the manifest `preview`
/// file becomes a base64 PNG data URL (spec §3.2).
#[test]
fn rext_package_preview_encodes_declared_thumbnail() {
    use base64::Engine;

    let spec = PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", b"PNGDATA");
    let package = crate::rext::package::validate_package_reader(std::io::Cursor::new(zip_bytes(
        &spec.zip_entries(),
    )))
    .expect("valid in-memory package");

    let data_url = preview_data_url(&package).expect("declared preview");

    let encoded = base64::engine::general_purpose::STANDARD.encode(b"PNGDATA");
    assert_eq!(data_url, format!("data:image/png;base64,{encoded}"));
    assert_eq!(preview_mime("THUMB.JPEG"), "image/jpeg");
    assert_eq!(preview_mime("preview"), "image/png");
}

/// End-to-end preview command: a package on disk with a small thumbnail
/// comes back as a PNG data URL (spec §3.2).
#[test]
fn rext_package_preview_returns_data_url_from_package_file() {
    use base64::Engine;

    let (dir, _game) = game_sandbox();
    let path = package_path(
        dir.path(),
        &PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", b"PNGDATA"),
    );

    let data_url = package_preview_blocking(path.display().to_string())
        .map_err(SerializedError::from)
        .expect("preview command")
        .expect("declared preview");
    let encoded = data_url
        .strip_prefix("data:image/png;base64,")
        .expect("png data URL");
    let decoded = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .expect("base64 payload");

    assert_eq!(decoded, b"PNGDATA");
}

#[test]
fn rext_package_preview_is_none_without_declared_preview() {
    let (dir, _game) = game_sandbox();
    let path = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));

    let preview = package_preview_blocking(path.display().to_string())
        .map_err(SerializedError::from)
        .expect("preview command");

    assert_eq!(preview, None);
}

/// A preview above the 5 MB display cap is skipped before extraction, so
/// it can never inflate into a huge data URL in the webview.
#[test]
fn rext_package_preview_skips_oversized_thumbnail() {
    let (dir, _game) = game_sandbox();
    let oversized = vec![0u8; 6 * 1024 * 1024];
    let path = package_path(
        dir.path(),
        &PackageSpec::plugin("Alpha", "1.0.0").with_preview("preview.png", &oversized),
    );

    let preview = package_preview_blocking(path.display().to_string())
        .map_err(SerializedError::from)
        .expect("fail-soft preview");

    assert_eq!(preview, None);
}

/// A declared preview whose archive entry is missing is fail-soft, so the
/// row renders without a thumbnail instead of an error banner.
#[test]
fn rext_package_preview_is_none_when_declared_file_is_missing() {
    let (dir, _game) = game_sandbox();
    let spec = PackageSpec::plugin("Alpha", "1.0.0");
    let mut manifest = spec.manifest_yaml();
    manifest.push_str("preview: preview.png\n");
    let entries = vec![
        ("manifest.yaml".to_string(), manifest.into_bytes()),
        (
            format!("payload/plugin/{}.dll", spec.name),
            spec.dll.clone(),
        ),
    ];
    let path = dir.path().join("missing-preview.rextpkg");
    write(&path, &zip_bytes(&entries));

    let preview = package_preview_blocking(path.display().to_string())
        .map_err(SerializedError::from)
        .expect("fail-soft preview");

    assert_eq!(preview, None);
}

#[test]
fn rext_scan_lists_core_package_with_kind() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));

    let view = scan_rext(&game, std::slice::from_ref(&workshop), &[]).expect("scan");
    let core_row = view
        .available
        .iter()
        .find(|package| package.name == "RExtCore")
        .expect("core package row");
    assert_eq!(core_row.kind, "core");
    // The plugin-compat gate does not apply to core packages.
    assert!(core_row.compatible);
    assert_eq!(core_row.version, "2.0.0");
}

#[test]
fn rext_scan_derives_steam_workshop_when_unset() {
    let (dir, _game) = game_sandbox();
    // Fake Steam layout: <steamapps>/common/<installdir> plus the app
    // manifest and a Workshop item holding one package at its first
    // level (spec §9.2, auto-detected layout).
    let steamapps = dir.path().join("steamapps");
    let game = steamapps.join("common").join("game");
    fs::create_dir_all(&game).expect("fake game dir");
    install_core(&game);
    write(
        &steamapps.join("appmanifest_336640.acf"),
        b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
    );
    let item = steamapps.join("workshop").join("content").join("336640");
    fs::create_dir_all(&item).expect("workshop content dir");
    let item_dir = item.join("111111");
    fs::create_dir_all(&item_dir).expect("workshop item dir");
    write_core_package(&item_dir.join("RExtCore-2.0.0.rextpkg"));
    // An item without a first-level package is not scanned as a
    // Workshop directory; a nested package is out of scope.
    let empty_item = item.join("222222");
    fs::create_dir_all(empty_item.join("payload/plugin")).expect("empty item dir");
    write(&empty_item.join("payload/plugin/x.dll"), b"MZ");

    let view = scan_rext(&game, &[], &[]).expect("scan derives the workshop");
    let core_row = view
        .available
        .iter()
        .find(|package| package.name == "RExtCore")
        .expect("derived core package");
    assert_eq!(core_row.kind, "core");
    assert_eq!(core_row.workshop_item_id.as_deref(), Some("111111"));

    // An unrecognised game layout degrades to the no-workshop scan.
    let (dir2, game2) = game_sandbox();
    install_core(&game2);
    let outside = scan_rext(&game2, &[], &[]).expect("scan without steam layout");
    assert!(outside.available.is_empty());
    let _ = dir2;
}

#[test]
fn rext_scan_manual_directory_reports_no_workshop_item_id() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let item = dir
        .path()
        .join("steamapps")
        .join("workshop")
        .join("content")
        .join("336640")
        .join("123456");
    fs::create_dir_all(&item).expect("item dir");
    write_core_package(&item.join("RExtCore-2.0.0.rextpkg"));

    let view = scan_rext(&game, std::slice::from_ref(&item), &[]).expect("scan");
    let row = view
        .available
        .iter()
        .find(|package| package.name == "RExtCore")
        .expect("configured core package");
    assert_eq!(
        row.workshop_item_id, None,
        "a manually configured scan directory has no Workshop item identity"
    );
}

#[test]
fn rext_scan_with_workshop_disabled_reads_installed_state_only() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write_core_package(&workshop.join("RExtCore-2.0.0.rextpkg"));

    let disabled = scan_rext_with(&game, std::slice::from_ref(&workshop), &[], false)
        .expect("installed-only scan");
    assert!(disabled.available.is_empty());
    assert!(disabled.incompatible.is_empty());
    assert!(disabled.core.is_some());
    assert_eq!(disabled.plugins.len(), 1);
    assert_eq!(disabled.plugins[0].name, "Alpha");

    let enabled =
        scan_rext(&game, std::slice::from_ref(&workshop), &[]).expect("scan with workshop enabled");
    assert_eq!(enabled.available.len(), 1);
}

#[test]
fn rext_set_order_permutes_enabled_list() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let ordered = set_plugins_order(
        &game,
        &["Beta".to_string(), "Alpha".to_string()],
        false,
        false,
    )
    .expect("reorder");
    assert_eq!(
        ordered.enabled,
        vec!["Beta".to_string(), "Alpha".to_string()]
    );
    let stored = read_plugins_yaml(&plugins_yaml_path(&game)).expect("read back");
    assert_eq!(stored, vec!["Beta".to_string(), "Alpha".to_string()]);

    // Name-conflict matching keeps the stored casing of the enabled
    // member.
    let ordered = set_plugins_order(
        &game,
        &["beta".to_string(), "ALPHA".to_string()],
        false,
        false,
    )
    .expect("reorder with different casing");
    assert_eq!(
        ordered.enabled,
        vec!["Beta".to_string(), "Alpha".to_string()]
    );

    let mismatch =
        set_plugins_order(&game, &["Beta".to_string()], false, false).expect_err("length mismatch");
    assert_eq!(mismatch.code, "state.order_mismatch");
    let unknown = set_plugins_order(
        &game,
        &["Beta".to_string(), "Gamma".to_string()],
        false,
        false,
    )
    .expect_err("unknown member");
    assert_eq!(unknown.code, "state.order_unknown_plugin");
    let running = set_plugins_order(
        &game,
        &["Beta".to_string(), "Alpha".to_string()],
        false,
        true,
    )
    .expect_err("game running");
    assert_eq!(running.code, "rext.game_running");
}

// TC-ORD-002: a submitted order that loads a dependent before its
// dependency is rejected with the conflicting pairs unless forced.
#[test]
fn rext_set_order_rejects_dependency_violation_unless_forced() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Base", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Top",
        "1.0.0",
        &[("Base".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Base".to_string(), "Top".to_string()],
    )
    .expect("plugins.yaml");

    let error = set_plugins_order(
        &game,
        &["Top".to_string(), "Base".to_string()],
        false,
        false,
    )
    .expect_err("dependent before dependency");
    assert_eq!(error.code, "order.dependency_conflict");
    assert_eq!(error.spec_ref, "§5.2");
    let details = error.details.as_ref().expect("structured pairs");
    assert_eq!(details["pairs"][0]["dependent"], "Top");
    assert_eq!(details["pairs"][0]["dependency"], "Base");
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml untouched"),
        vec!["Base".to_string(), "Top".to_string()]
    );

    let forced = set_plugins_order(&game, &["Top".to_string(), "Base".to_string()], true, false)
        .expect("force accepts the order");
    assert_eq!(forced.enabled, vec!["Top".to_string(), "Base".to_string()]);
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("forced order stored"),
        vec!["Top".to_string(), "Base".to_string()]
    );

    // An order that keeps dependencies first stays accepted.
    let ordered = set_plugins_order(
        &game,
        &["Base".to_string(), "Top".to_string()],
        false,
        false,
    )
    .expect("valid order");
    assert_eq!(ordered.enabled, vec!["Base".to_string(), "Top".to_string()]);
}

// TC-ORD-003 (CP-A-04): a diamond order that keeps every dependency first
// is accepted even though it is not the stored order.
#[test]
fn rext_set_order_accepts_diamond_dependency_order() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "Gamma",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "Delta",
        "1.0.0",
        &[
            ("Beta".to_string(), ">=1.0.0".to_string()),
            ("Gamma".to_string(), ">=1.0.0".to_string()),
        ],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &[
            "Alpha".to_string(),
            "Beta".to_string(),
            "Gamma".to_string(),
            "Delta".to_string(),
        ],
    )
    .expect("plugins.yaml");

    let ordered = set_plugins_order(
        &game,
        &[
            "Alpha".to_string(),
            "Gamma".to_string(),
            "Beta".to_string(),
            "Delta".to_string(),
        ],
        false,
        false,
    )
    .expect("diamond order keeps every dependency first");
    assert_eq!(
        ordered.enabled,
        vec![
            "Alpha".to_string(),
            "Gamma".to_string(),
            "Beta".to_string(),
            "Delta".to_string()
        ]
    );
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml"),
        ordered.enabled
    );
}

// TC-ORD-004 (CP-A-05): reversing a chain reports the direct and the
// inherited (transitive) inversion pairs.
#[test]
fn rext_set_order_lists_transitive_dependency_pairs() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "Gamma",
        "1.0.0",
        &[("Beta".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()],
    )
    .expect("plugins.yaml");

    let error = set_plugins_order(
        &game,
        &["Gamma".to_string(), "Beta".to_string(), "Alpha".to_string()],
        false,
        false,
    )
    .expect_err("reversed chain");
    assert_eq!(error.code, "order.dependency_conflict");
    assert_eq!(error.spec_ref, "§5.2");
    let details = error.details.as_ref().expect("structured pairs");
    let pairs = details["pairs"].as_array().expect("pairs array");
    let lists = |dependent: &str, dependency: &str| {
        pairs.iter().any(|pair| {
            pair["dependent"].as_str() == Some(dependent)
                && pair["dependency"].as_str() == Some(dependency)
        })
    };
    assert!(lists("Gamma", "Beta"), "direct pair missing: {pairs:?}");
    assert!(
        lists("Gamma", "Alpha"),
        "transitive pair missing: {pairs:?}"
    );
    assert!(lists("Beta", "Alpha"), "direct pair missing: {pairs:?}");
    assert_eq!(
        read_plugins_yaml(&plugins_yaml_path(&game)).expect("plugins.yaml untouched"),
        vec!["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()]
    );
}

#[test]
fn rext_scan_reports_broken_plugin_reasons_camel_case() {
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    fs::remove_file(plugin_dir(&game, "Alpha").join("Alpha.dll")).expect("remove entry dll");

    let view = scan_rext(&game, &[], &[]).expect("scan");
    let alpha = view
        .plugins
        .iter()
        .find(|plugin| plugin.name == "Alpha")
        .expect("Alpha");
    assert_eq!(alpha.status, "broken");
    assert!(!alpha.broken_reasons.is_empty());
    assert_eq!(alpha.broken_reasons[0].code, "state.entry_dll_missing");
    assert_eq!(alpha.broken_reasons[0].spec_ref, "§9.1");

    let json = serde_json::to_value(&view).expect("serialize broken view");
    assert!(json["plugins"][0]["brokenReasons"][0]
        .get("specRef")
        .is_some());
    let round_trip: ScanView = serde_json::from_value(json).expect("deserialize broken view");
    assert_eq!(round_trip, view);
}

#[test]
fn rext_scan_downgrades_invalid_workshop_dir_to_warning() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    let workshop_file = dir.path().join("workshop-file");
    write(&workshop_file, b"not a directory");

    let view =
        scan_rext(&game, std::slice::from_ref(&workshop_file), &[]).expect("scan must not fail");

    assert!(view.available.is_empty());
    assert!(view.incompatible.is_empty());
    assert_eq!(view.plugins.len(), 1);
    let warning = view
        .warnings
        .iter()
        .find(|warning| warning.code == "scanner.workshop_dir_not_directory")
        .expect("invalid workshop warning");
    assert_eq!(warning.spec_ref, "§9.2");
    assert!(!warning.message.is_empty());
}

#[test]
fn rext_scan_merges_packages_across_multiple_workshop_dirs() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    let dir1 = dir.path().join("workshop-a");
    let dir2 = dir.path().join("workshop-b");
    fs::create_dir_all(&dir1).expect("workshop dir 1");
    fs::create_dir_all(&dir2).expect("workshop dir 2");
    write_package(
        &dir1.join("Alpha-1.1.0.rextpkg"),
        &PackageSpec::plugin("Alpha", "1.1.0"),
    );
    write_package(
        &dir2.join("Alpha-1.2.0.rextpkg"),
        &PackageSpec::plugin("Alpha", "1.2.0"),
    );
    write_package(
        &dir2.join("Beta-1.0.0.rextpkg"),
        &PackageSpec::plugin("Beta", "1.0.0"),
    );

    let view = scan_rext(&game, &[dir1.clone(), dir2.clone()], &[]).expect("scan");

    assert_eq!(view.available.len(), 2);
    let alpha = view
        .available
        .iter()
        .find(|package| package.name == "Alpha")
        .expect("Alpha available");
    assert_eq!(alpha.version, "1.2.0");
    assert!(alpha.needs_update);
    assert_eq!(Path::new(&alpha.path), dir2.join("Alpha-1.2.0.rextpkg"));
    let beta = view
        .available
        .iter()
        .find(|package| package.name == "Beta")
        .expect("Beta available");
    assert_eq!(beta.version, "1.0.0");
    assert!(!beta.needs_update);
    assert_eq!(Path::new(&beta.path), dir2.join("Beta-1.0.0.rextpkg"));

    assert_eq!(view.plugins.len(), 1);
    let installed_alpha = &view.plugins[0];
    assert_eq!(installed_alpha.name, "Alpha");
    assert_eq!(installed_alpha.version.as_deref(), Some("1.0.0"));
    assert!(view.incompatible.is_empty());
    assert!(view.warnings.is_empty());
}

#[test]
fn rext_scan_derived_workshops_collapse_duplicate_plugin() {
    let (dir, _game) = game_sandbox();
    let steamapps = dir.path().join("steamapps");
    let game = steamapps.join("common").join("game");
    fs::create_dir_all(&game).expect("fake game dir");
    install_core(&game);
    write(
        &steamapps.join("appmanifest_336640.acf"),
        b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
    );
    let content = steamapps.join("workshop").join("content").join("336640");
    // Two items ship the same plugin (a resubscribed or renamed item):
    // the derived scan must show one row at the highest version (§9.2).
    for (item, version) in [("111111", "1.1.0"), ("222222", "1.2.0")] {
        let item_dir = content.join(item);
        fs::create_dir_all(&item_dir).expect("workshop item dir");
        write_package(
            &item_dir.join(format!("Alpha-{version}.rextpkg")),
            &PackageSpec::plugin("Alpha", version),
        );
    }

    let view = scan_rext(&game, &[], &[]).expect("scan derives the workshop");

    assert_eq!(view.available.len(), 1);
    assert_eq!(view.available[0].name, "Alpha");
    assert_eq!(view.available[0].version, "1.2.0");
    assert_eq!(
        Path::new(&view.available[0].path),
        content.join("222222").join("Alpha-1.2.0.rextpkg")
    );
}

#[test]
fn rext_scan_manual_dirs_win_over_steam_derivation() {
    let (dir, _game) = game_sandbox();
    let steamapps = dir.path().join("steamapps");
    let game = steamapps.join("common").join("game");
    fs::create_dir_all(&game).expect("fake game dir");
    install_core(&game);
    write(
        &steamapps.join("appmanifest_336640.acf"),
        b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n\t\"bytes\"\t\t\"1\"\n}\n",
    );
    // The derived Steam item carries a package that must stay invisible
    // while a manual list is configured (TASK decision D1).
    let derived_item = steamapps
        .join("workshop")
        .join("content")
        .join("336640")
        .join("111111");
    fs::create_dir_all(&derived_item).expect("derived item dir");
    write_package(
        &derived_item.join("Derived-1.0.0.rextpkg"),
        &PackageSpec::plugin("Derived", "1.0.0"),
    );
    let manual = dir.path().join("manual-workshop");
    fs::create_dir_all(&manual).expect("manual workshop dir");
    write_package(
        &manual.join("Manual-1.0.0.rextpkg"),
        &PackageSpec::plugin("Manual", "1.0.0"),
    );

    let view = scan_rext(&game, &[manual], &[]).expect("scan manual list");

    assert_eq!(view.available.len(), 1);
    assert_eq!(view.available[0].name, "Manual");
}

#[test]
fn rext_scan_hides_disabled_workshop_items() {
    let (dir, _game) = game_sandbox();
    let steamapps = dir.path().join("steamapps");
    let game = steamapps.join("common").join("game");
    fs::create_dir_all(&game).expect("fake game dir");
    install_core(&game);
    write(
        &steamapps.join("appmanifest_336640.acf"),
        b"\"AppState\"\n{\n\t\"installdir\"\t\t\"game\"\n}\n",
    );
    let content = steamapps.join("workshop").join("content").join("336640");
    for (item, name) in [("111111", "Kept"), ("222222", "Hidden")] {
        let item_dir = content.join(item);
        fs::create_dir_all(&item_dir).expect("workshop item dir");
        write_package(
            &item_dir.join(format!("{name}-1.0.0.rextpkg")),
            &PackageSpec::plugin(name, "1.0.0"),
        );
    }

    let all = scan_rext(&game, &[], &[]).expect("scan derives everything");
    assert_eq!(all.available.len(), 2);

    // A removed item stays on disk but is no longer offered.
    let filtered =
        scan_rext(&game, &[], &["222222".to_string()]).expect("scan with a disabled item");
    assert_eq!(filtered.available.len(), 1);
    assert_eq!(filtered.available[0].name, "Kept");
    assert!(content
        .join("222222")
        .join("Hidden-1.0.0.rextpkg")
        .is_file());
}

#[test]
fn rext_scan_warns_on_invalid_dir_and_scans_valid_dirs() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    let workshop_file = dir.path().join("workshop-file");
    write(&workshop_file, b"not a directory");
    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write_package(
        &workshop.join("Beta-1.0.0.rextpkg"),
        &PackageSpec::plugin("Beta", "1.0.0"),
    );

    let second_file = dir.path().join("workshop-file-2");
    write(&second_file, b"also not a directory");
    let view =
        scan_rext(&game, &[workshop_file, second_file, workshop], &[]).expect("scan must not fail");

    assert_eq!(view.available.len(), 1);
    assert_eq!(view.available[0].name, "Beta");
    assert_eq!(view.available[0].version, "1.0.0");
    assert_eq!(view.plugins.len(), 1);
    assert_eq!(view.plugins[0].name, "Alpha");
    assert!(view.incompatible.is_empty());
    // One warning per invalid entry, each naming its own path (§9.2).
    let warnings: Vec<_> = view
        .warnings
        .iter()
        .filter(|warning| warning.code == "scanner.workshop_dir_not_directory")
        .collect();
    assert_eq!(warnings.len(), 2);
    assert!(warnings.iter().all(|warning| warning.spec_ref == "§9.2"));
    assert!(warnings
        .iter()
        .any(|warning| warning.message.contains("workshop-file-2")));
}

#[test]
fn rext_scan_deduplicates_configured_workshop_dirs() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let workshop = dir.path().join("workshop");
    fs::create_dir_all(&workshop).expect("workshop dir");
    write(&workshop.join("Broken.rextpkg"), b"not a zip archive");
    write_package(
        &workshop.join("Alpha-1.0.0.rextpkg"),
        &PackageSpec::plugin("Alpha", "1.0.0"),
    );

    let view = scan_rext(&game, &[workshop.clone(), workshop], &[]).expect("scan");

    assert_eq!(view.available.len(), 1);
    assert_eq!(view.available[0].name, "Alpha");
    assert_eq!(view.incompatible.len(), 1);
    assert_eq!(view.incompatible[0].name, "Broken.rextpkg");
    assert!(view.warnings.is_empty());
}

#[test]
fn rext_invalid_inputs_are_structured_without_panicking() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

    let empty_package = Path::new("");
    let missing_package = dir.path().join("missing.rextpkg");
    for package in [empty_package, missing_package.as_path()] {
        let error = install_rext(&game, package, false, false).expect_err("invalid package");
        assert_eq!(error.code, "package.io");
        assert_eq!(error.spec_ref, "§3.2");
        assert!(!error.message.is_empty());
    }

    for name in ["", "Alpha/Beta", "Missing"] {
        let expected = if name == "Missing" {
            "installer.plugin_not_installed"
        } else {
            "installer.invalid_name"
        };
        let attempts = [
            enable_rext(&game, name, false).map(|_| ()),
            disable_rext(&game, name, false, false).map(|_| ()),
            uninstall_rext(&game, name, false, false, false).map(|_| ()),
        ];
        for attempt in attempts {
            let error = attempt.expect_err("invalid plugin name must be structured");
            assert_eq!(error.code, expected, "name {name:?}");
            assert!(!error.spec_ref.is_empty());
            assert!(!error.message.is_empty());
        }
    }
}

#[test]
fn rext_game_check_platform_classification() {
    assert!(platform_supports_game_process_detection("windows"));
    assert!(platform_supports_game_process_detection("Windows"));
    assert!(!platform_supports_game_process_detection("linux"));
    assert!(!platform_supports_game_process_detection("macos"));
}

#[test]
fn rext_game_check_timeout_kills_and_fails_closed() {
    let mut command = long_running_command();
    let started = Instant::now();

    let error = run_process_with_timeout(&mut command, Duration::from_millis(250))
        .expect_err("long process must time out");
    let elapsed = started.elapsed();

    assert_eq!(error.code, "rext.game_check_failed");
    assert_eq!(error.spec_ref, "§9.2");
    assert!(
        error.message.contains("did not finish"),
        "unexpected message: {}",
        error.message
    );
    assert!(
        elapsed < Duration::from_secs(5),
        "child was not killed and reaped: {elapsed:?}"
    );
}

#[test]
fn rext_tasklist_output_detects_only_the_game_image() {
    assert!(tasklist_reports_game(
        "\"rwr_game.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
    ));
    assert!(tasklist_reports_game(
        "rwr_game.exe    4321 Console            1    123,456 K\n"
    ));
    assert!(tasklist_reports_game(
        "\"RWR_GAME.EXE\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
    ));
    assert!(!tasklist_reports_game(
        "\"rwr_game.exe,foo.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
    ));
    assert!(!tasklist_reports_game(
        "INFO: No tasks are running which match the specified criteria.\n"
    ));
    assert!(!tasklist_reports_game(
        "\"rwr.exe\",\"4321\",\"Console\",\"1\",\"123,456 K\"\n"
    ));
    assert!(!tasklist_reports_game(""));
}

#[test]
fn rext_probe_cache_reuses_a_result_inside_the_ttl() {
    with_empty_probe_cache(|| {
        let ttl = Duration::from_secs(3);
        let start = Instant::now();
        let mut probes = 0;

        let first = probe_game_running_cached(start, ttl, || {
            probes += 1;
            Ok(false)
        })
        .expect("first probe");
        assert!(!first);
        assert_eq!(probes, 1);

        let second = probe_game_running_cached(start + Duration::from_secs(2), ttl, || {
            probes += 1;
            Ok(true)
        })
        .expect("second call inside the TTL");

        assert!(!second, "the cached answer must win inside the TTL");
        assert_eq!(probes, 1, "the second call must not probe again");
    });
}

#[test]
fn rext_probe_cache_reprobes_once_the_ttl_expired() {
    with_empty_probe_cache(|| {
        let ttl = Duration::from_secs(3);
        let start = Instant::now();
        let mut probes = 0;

        probe_game_running_cached(start, ttl, || {
            probes += 1;
            Ok(false)
        })
        .expect("first probe");

        let refreshed = probe_game_running_cached(start + ttl, ttl, || {
            probes += 1;
            Ok(true)
        })
        .expect("expired entry must probe again");

        assert!(refreshed);
        assert_eq!(probes, 2, "an entry exactly one TTL old is stale");
    });
}

#[test]
fn rext_probe_cache_stores_both_running_states() {
    with_empty_probe_cache(|| {
        let ttl = Duration::from_secs(3);
        let start = Instant::now();

        for running in [false, true] {
            probe_cache_store(start, running);
            assert_eq!(probe_cache_lookup(start, ttl), Some(running));
            assert_eq!(
                probe_cache_lookup(start + Duration::from_millis(1), ttl),
                Some(running)
            );
            assert_eq!(
                probe_cache_lookup(start + ttl, ttl),
                None,
                "entry must expire"
            );
        }
    });
}

#[test]
fn rext_probe_cache_does_not_cache_failures() {
    with_empty_probe_cache(|| {
        let ttl = Duration::from_secs(3);
        let start = Instant::now();

        let error = probe_game_running_cached(start, ttl, || {
            Err(SerializedError::new(
                "rext.game_check_failed",
                "§9.2",
                "tasklist timed out",
            ))
        })
        .expect_err("a probe failure surfaces");
        assert_eq!(error.code, "rext.game_check_failed");
        assert_eq!(
            probe_cache_lookup(start, ttl),
            None,
            "a transient failure must never be cached"
        );
    });
}

#[test]
fn rext_mutation_reports_the_probe_and_apply_steps() {
    let _idle = GameRunningGuard::enter(false);
    let (_dir, game) = game_sandbox();
    let mut steps: Vec<String> = Vec::new();

    let game_running = run_mutation(
        |step| steps.push(step.to_string()),
        &game.to_string_lossy(),
        |game_dir, game_running| {
            assert_eq!(game_dir, game.as_path());
            Ok(game_running)
        },
    )
    .expect("the gate hands the resolved directory to the command core");

    assert!(!game_running);
    assert_eq!(
        steps,
        vec!["game-check".to_string(), "mutating".to_string()]
    );
}

#[test]
fn rext_mutation_gate_enforces_game_running_lock() {
    let _running = GameRunningGuard::enter(true);
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

    let error = run_mutation(
        |_| {},
        &game.to_string_lossy(),
        |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
    )
    .expect_err("public wrapper must block while the game is running");

    assert_eq!(error.code, "rext.game_running");
    assert_eq!(error.spec_ref, "§9.2");
}

#[test]
fn rext_public_scan_wrapper_ignores_game_running_lock() {
    let _running = GameRunningGuard::enter(true);
    let (_dir, game) = game_sandbox();
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);

    let view = scan_rext(Path::new(&game), &[], &[])
        .expect("scan must not be blocked by the running lock");

    assert_eq!(view.plugins.len(), 1);
    assert_eq!(view.plugins[0].status, "installed");
}

#[test]
fn rext_mutation_gate_validates_game_dir_before_lock() {
    let _running = GameRunningGuard::enter(true);

    let error = run_mutation(
        |_| {},
        "",
        |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
    )
    .expect_err("empty path");
    assert_eq!(error.code, "state.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");

    let error = run_mutation(
        |_| {},
        "relative/game",
        |game_dir, game_running| enable_rext(game_dir, "Alpha", game_running),
    )
    .expect_err("relative path");
    assert_eq!(error.code, "rext.game_dir_invalid");
    assert_eq!(error.spec_ref, "§9.2");
}

// TC-CMD-001: the five core commands are blocked by the game-running lock
// with zero side effects (spec §9.2 step 7).
#[test]
fn rext_core_commands_blocked_by_game_running_lock() {
    let (dir, game) = game_sandbox();
    install_core(&game);
    let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));
    // A valid same-baseline update package: only the lock can reject it.
    let update_package = dir.path().join("RExtCore-2.0.0.rextpkg");
    write_core_package(&update_package);
    let before = snapshot(&game);

    let attempts: Vec<(&str, Result<(), SerializedError>)> = vec![
        (
            "install core",
            install_core_rext(&game, &package, true).map(|_| ()),
        ),
        ("enable core", enable_core_rext(&game, true).map(|_| ())),
        ("disable core", disable_core_rext(&game, true).map(|_| ())),
        (
            "uninstall core",
            uninstall_core_rext(&game, true, true).map(|_| ()),
        ),
        (
            "update core",
            update_core_rext(&game, &update_package, true).map(|_| ()),
        ),
    ];

    for (label, attempt) in attempts {
        let error = attempt.expect_err(&format!("{label} must be blocked"));
        assert_eq!(error.code, "rext.game_running", "{label}");
        assert_eq!(error.spec_ref, "§9.2", "{label}");
    }
    assert_eq!(
        snapshot(&game),
        before,
        "lock attempt changed the game tree"
    );
}

// TC-CMD-003: lifecycle errors serialize with code / specRef / camelCase
// details and no Rust type names.
#[test]
fn rext_lifecycle_errors_are_serialized_with_code_and_details() {
    let (_dir, game) = game_sandbox();

    let error = uninstall_core_rext(&game, false, false).expect_err("no core installed");
    assert_eq!(error.code, "installer.core_not_installed");
    assert_eq!(error.spec_ref, "§9.8");
    assert!(!error.message.contains("CoreNotInstalled"));
    let value = serde_json::to_value(&error).expect("serialize");
    assert_eq!(
        value.get("specRef").and_then(|value| value.as_str()),
        Some("§9.8")
    );
    assert!(!value.as_object().unwrap().contains_key("spec_ref"));
    let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize");
    assert_eq!(round_trip, error);

    // Enabled dependents block an uninstall with a structured payload.
    install_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");
    let error = uninstall_rext(&game, "Alpha", false, false, false)
        .expect_err("enabled dependent blocks the uninstall");
    assert_eq!(error.code, "installer.dependents_enabled");
    assert_eq!(error.spec_ref, "§9.12");
    assert!(!error.message.contains("DependentsEnabled"));
    let value = serde_json::to_value(&error).expect("serialize details");
    assert_eq!(value["details"]["name"], "Alpha");
    assert_eq!(value["details"]["dependents"][0], "Beta");
    let round_trip: SerializedError = serde_json::from_value(value).expect("deserialize details");
    assert_eq!(round_trip, error);
}

// TC-CMD-006 (CP-A-18 command layer): one core disable cascades an enabled
// dependency chain and leaves plugins.yaml empty.
#[test]
fn rext_disable_core_cascades_enabled_dependency_chain() {
    let (_dir, game) = game_sandbox();
    install_disabled_core(&game);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Beta",
        "1.0.0",
        &[("Alpha".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &plugins_yaml_path(&game),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");

    let result = disable_core_rext(&game, false).expect("disable cascades");

    assert_eq!(result.status, "disabled");
    assert!(read_plugins_yaml(&plugins_yaml_path(&game))
        .expect("plugins.yaml")
        .is_empty());
    let scan = scan_rext(&game, &[], &[]).expect("scan");
    for name in ["Alpha", "Beta"] {
        let plugin = scan
            .plugins
            .iter()
            .find(|plugin| plugin.name == name)
            .unwrap_or_else(|| panic!("{name} missing from the scan"));
        assert_eq!(
            plugin.status, "installed",
            "{name} must be disabled but kept"
        );
    }
}

// TC-CMD-004: an unconfigured game directory wins over the running lock
// for the core commands too.
#[test]
fn rext_core_mutation_gate_validates_game_dir_before_lock() {
    let _running = GameRunningGuard::enter(true);

    let error = run_mutation(|_| {}, "", enable_core_rext).expect_err("empty path");
    assert_eq!(error.code, "state.game_dir_missing");
    assert_eq!(error.spec_ref, "§9.2");

    let error =
        run_mutation(|_| {}, "relative/game", disable_core_rext).expect_err("relative path");
    assert_eq!(error.code, "rext.game_dir_invalid");
    assert_eq!(error.spec_ref, "§9.2");

    let error = run_mutation(
        |_| {},
        "",
        |game_dir, game_running| uninstall_core_rext(game_dir, false, game_running),
    )
    .expect_err("empty path");
    assert_eq!(error.code, "state.game_dir_missing");

    let error = run_mutation(
        |_| {},
        "",
        |game_dir, game_running| {
            install_core_rext(game_dir, Path::new("package.rextpkg"), game_running)
        },
    )
    .expect_err("empty path");
    assert_eq!(error.code, "state.game_dir_missing");
}

/// The scan view crosses serde_json; u128 would fail at runtime
/// ("u128 is not supported") despite compiling fine.
#[test]
fn scan_view_serializes_available_package_modified_ms() {
    let view = ScanView {
        core: None,
        plugins: Vec::new(),
        enabled: Vec::new(),
        available: vec![AvailablePackageView {
            name: "Alpha".to_string(),
            kind: "plugin".to_string(),
            version: "1.0.0".to_string(),
            rextcore_compat_version: "1.0.0".to_string(),
            compatible: true,
            needs_update: false,
            path: "C:/p.rextpkg".to_string(),
            entry_dll: "Alpha.dll".to_string(),
            description: Some(crate::rext::manifest::ManifestDescription::Localized(
                std::collections::BTreeMap::from([
                    ("en".to_string(), "Alpha plugin".to_string()),
                    ("zh-CN".to_string(), "阿尔法插件".to_string()),
                ]),
            )),
            dependencies: vec!["CoreDep".to_string()],
            modified_ms: 1_700_000_000_000,
            workshop_item_id: Some("123456".to_string()),
        }],
        incompatible: Vec::new(),
        warnings: Vec::new(),
    };
    let json = serde_json::to_string(&view).expect("scan view must serialize");
    assert!(json.contains("\"dependencies\":[\"CoreDep\"]"), "{json}");
    assert!(json.contains("\"modifiedMs\":1700000000000"), "{json}");
    assert!(json.contains("\"workshopItemId\":\"123456\""), "{json}");
    assert!(json.contains("\"zh-CN\":\"阿尔法插件\""), "{json}");
}

#[test]
fn workshop_item_id_requires_the_subscribed_layout() {
    // `<lib>/steamapps/workshop/content/270150/<item>/Pkg.rextpkg`.
    let subscribed = Path::new("C:/lib/steamapps/workshop/content/270150/987654/Pkg.rextpkg");
    assert_eq!(
        workshop_item_id_of(subscribed).as_deref(),
        Some("987654"),
        "a subscribed item is removable as a unit"
    );

    // A package nested one level deeper still belongs to that item.
    let nested = Path::new("C:/lib/steamapps/workshop/content/270150/987654/sub/Pkg.rextpkg");
    assert_eq!(workshop_item_id_of(nested).as_deref(), Some("987654"));

    // A manually configured Workshop folder has no item id: removing it as
    // a unit would hide an unrelated directory.
    let manual = Path::new("D:/my-plugins/Alpha-1.0.0.rextpkg");
    assert_eq!(workshop_item_id_of(manual), None);
    let wrong_layout = Path::new("D:/workshop/other/12345/Alpha-1.0.0.rextpkg");
    assert_eq!(workshop_item_id_of(wrong_layout), None);
}
