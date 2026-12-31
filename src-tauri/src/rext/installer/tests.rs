use super::*;
use crate::rext::pe::tests::{
    build_pe, icon_resources, managed_exe_fixture, reloc_section_bytes, resource_blob, TestSection,
};
use crate::rext::pe::{PeImage, EXCLUDED_SECTION};
use crate::rext::state::{read_plugins_yaml, write_plugins_yaml};
use base64::Engine;
use tempfile::TempDir;

const SHA_EXE: &str = "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec";
const SHA_EXE_OTHER: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const DLL: &[u8] = b"MZ\x90\x00 synthetic installer payload";
const DLL_OTHER: &[u8] = b"MZ\x90\x00 second synthetic installer payload";
const CONFIG: &[u8] = b"# default config\nkey: default\n";
const USER_CONFIG: &[u8] = b"# user config\nkey: user\n";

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

fn core_manifest(version: &str, compat: &str, original_sha: &str) -> String {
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
             \x20   originalExeSha256: {original_sha}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {sha}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
    )
}

fn install_core(game: &Path, version: &str, compat: &str, original_sha: &str) {
    let core = game.join("RExtPlugins/RExtCore");
    write(
        &core.join("manifest.yaml"),
        core_manifest(version, compat, original_sha).as_bytes(),
    );
    write(&core.join("RExtCore.dll"), b"MZ-core");
    // A managed game EXE: without one the core derives `broken`
    // (spec §8.5).
    write(&game.join("rwr_game.exe"), &managed_exe_fixture());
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
    let dir = game.join(format!("RExtPlugins/SubPlugins/{name}"));
    write(
        &dir.join("manifest.yaml"),
        installed_plugin_manifest(name, version, dependencies).as_bytes(),
    );
    write(&dir.join(format!("{name}.dll")), b"MZ");
}

struct PackageSpec {
    name: String,
    version: String,
    compat: String,
    original_sha: String,
    entry_dll: String,
    dll: Vec<u8>,
    private_files: Vec<(String, String, Vec<u8>)>,
    dependencies: Vec<(String, String)>,
    conflicts: Vec<(String, String)>,
    config_files: Vec<(String, Vec<u8>)>,
    game_files: Vec<(String, Vec<u8>)>,
}

impl PackageSpec {
    fn plugin(name: &str, version: &str) -> Self {
        Self {
            name: name.to_string(),
            version: version.to_string(),
            compat: "1.0.0".to_string(),
            original_sha: SHA_EXE.to_string(),
            entry_dll: format!("{name}.dll"),
            dll: DLL.to_vec(),
            private_files: Vec::new(),
            dependencies: Vec::new(),
            conflicts: Vec::new(),
            config_files: Vec::new(),
            game_files: Vec::new(),
        }
    }

    fn config(mut self, file: &str, bytes: &[u8]) -> Self {
        self.config_files.push((file.to_string(), bytes.to_vec()));
        self
    }

    fn dependency(mut self, name: &str, range: &str) -> Self {
        self.dependencies
            .push((name.to_string(), range.to_string()));
        self
    }

    fn conflict(mut self, name: &str, range: &str) -> Self {
        self.conflicts.push((name.to_string(), range.to_string()));
        self
    }

    fn private(mut self, file: &str, bytes: &[u8]) -> Self {
        self.private_files
            .push((file.to_string(), file.to_string(), bytes.to_vec()));
        self
    }

    /// Private payload whose install target is nested below the plugin
    /// directory, e.g. source `nested.dll` -> `SubPlugins/<name>/sub/nested.dll`.
    fn private_target(mut self, source: &str, target_rest: &str, bytes: &[u8]) -> Self {
        self.private_files
            .push((source.to_string(), target_rest.to_string(), bytes.to_vec()));
        self
    }

    fn original_sha(mut self, sha: &str) -> Self {
        self.original_sha = sha.to_string();
        self
    }

    fn compat(mut self, compat: &str) -> Self {
        self.compat = compat.to_string();
        self
    }

    fn dll(mut self, bytes: &[u8]) -> Self {
        self.dll = bytes.to_vec();
        self
    }

    fn game_file(mut self, target: &str, bytes: &[u8]) -> Self {
        self.game_files.push((target.to_string(), bytes.to_vec()));
        self
    }

    fn plugin_files(&self) -> Vec<(String, String, Vec<u8>)> {
        let mut files = vec![(
            format!("payload/plugin/{}", self.entry_dll),
            format!("RExtPlugins/SubPlugins/{}/{}", self.name, self.entry_dll),
            self.dll.clone(),
        )];
        for (source, target_rest, bytes) in &self.private_files {
            files.push((
                format!("payload/plugin/{source}"),
                format!("RExtPlugins/SubPlugins/{}/{target_rest}", self.name),
                bytes.clone(),
            ));
        }
        files
    }

    fn config_files_with_targets(&self) -> Vec<(String, String, Vec<u8>)> {
        self.config_files
            .iter()
            .map(|(file, bytes)| {
                (
                    format!("payload/config/{file}"),
                    format!("RExtPlugins/Configs/{}/{file}", self.name),
                    bytes.clone(),
                )
            })
            .collect()
    }

    fn manifest_yaml(&self) -> String {
        let mut text = format!(
            "schemaVersion: 1\n\
                 kind: plugin\n\
                 name: {name}\n\
                 version: {version}\n\
                 rextcoreCompatVersion: {compat}\n\
                 entryDll: {entry_dll}\n\
                 originalInfo:\n\
                 \x20 rwr_game.exe:\n\
                 \x20   originalExeSha256: {original_sha}\n",
            name = self.name,
            version = self.version,
            compat = self.compat,
            entry_dll = self.entry_dll,
            original_sha = self.original_sha,
        );
        if !self.conflicts.is_empty() {
            text.push_str("conflicts:\n");
            for (name, range) in &self.conflicts {
                text.push_str(&format!("  - name: {name}\n    version: '{range}'\n"));
            }
        }
        if !self.dependencies.is_empty() {
            text.push_str("dependencies:\n");
            for (name, range) in &self.dependencies {
                text.push_str(&format!("  {name}: '{range}'\n"));
            }
        }
        text.push_str("files:\n  plugin:\n");
        for (path, target, bytes) in self.plugin_files() {
            text.push_str(&format!(
                "  - path: {path}\n    target: {target}\n    sha256: {}\n",
                sha_hex(&bytes)
            ));
        }
        if self.game_files.is_empty() {
            text.push_str("  gameFiles: []\n");
        } else {
            text.push_str("  gameFiles:\n");
            for (target, bytes) in &self.game_files {
                text.push_str(&format!(
                    "  - path: payload/game_files/{target}\n    target: {target}\n    sha256: {}\n",
                    sha_hex(bytes)
                ));
            }
        }
        if self.config_files.is_empty() {
            text.push_str("  config: []\n");
        } else {
            text.push_str("  config:\n");
            for (path, target, bytes) in self.config_files_with_targets() {
                text.push_str(&format!(
                    "  - path: {path}\n    target: {target}\n    sha256: {}\n",
                    sha_hex(&bytes)
                ));
            }
        }
        text
    }

    fn zip_entries(&self) -> Vec<(String, Vec<u8>)> {
        let mut entries = vec![(
            "manifest.yaml".to_string(),
            self.manifest_yaml().into_bytes(),
        )];
        for (path, _, bytes) in self
            .plugin_files()
            .into_iter()
            .chain(self.config_files_with_targets())
        {
            entries.push((path, bytes));
        }
        for (target, bytes) in &self.game_files {
            entries.push((format!("payload/game_files/{target}"), bytes.clone()));
        }
        entries
    }
}

fn write_package(path: &Path, spec: &PackageSpec) {
    let file = fs::File::create(path).expect("create package");
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in spec.zip_entries() {
        zip.start_file(name, options).expect("zip entry");
        zip.write_all(&bytes).expect("write zip entry");
    }
    zip.finish().expect("finish zip");
}

fn package_path(sandbox: &Path, spec: &PackageSpec) -> PathBuf {
    let path = sandbox.join(format!("{}-{}.rextpkg", spec.name, spec.version));
    write_package(&path, spec);
    path
}

fn plugin_dir(game: &Path, name: &str) -> PathBuf {
    game.join(format!("RExtPlugins/SubPlugins/{name}"))
}

fn config_dir(game: &Path, name: &str) -> PathBuf {
    game.join(format!("RExtPlugins/Configs/{name}"))
}

fn defaults_dir(game: &Path, name: &str, version: &str) -> PathBuf {
    game.join(format!(
        "RExtPlugins/.rext-manager/defaults/{name}/{version}"
    ))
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

fn staging_entries(game: &Path) -> usize {
    fs::read_dir(manager_dir(game).join("staging"))
        .map(|entries| entries.count())
        .unwrap_or(0)
}

/// Payload tree snapshot (paths plus file hashes), excluding the manager
/// directory whose journal/backups are deliberately kept after a failure.
fn snapshot_payload_tree(game: &Path) -> BTreeMap<String, Option<String>> {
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
            if relative.starts_with("RExtPlugins/.rext-manager") {
                continue;
            }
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
    walk(game, game, &mut entries);
    entries
}

fn journal_entries(game: &Path) -> Vec<Journal> {
    let Ok(entries) = fs::read_dir(manager_dir(game).join("journal")) else {
        return Vec::new();
    };
    entries
        .filter_map(|entry| entry.ok())
        .map(|entry| {
            let bytes = fs::read(entry.path()).expect("read journal");
            serde_json::from_slice(&bytes).expect("parse journal")
        })
        .collect()
}

fn prepare_installed_chain(game: &Path, sandbox: &Path) {
    install_core(game, "1.2.2", "1.0.0", SHA_EXE);
    let utf8 = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
    install_subplugin(game, &package_path(sandbox, &utf8)).expect("install UTF8Ext");
    let ime = PackageSpec::plugin("IMExt", "1.2.2")
        .dependency("UTF8Ext", ">=1.2.2")
        .config("imext_config.yaml", CONFIG);
    install_subplugin(game, &package_path(sandbox, &ime)).expect("install IMExt");
}

/// Makes a target fail its commit: read-only file on Windows, read-only
/// parent directory (so the same-volume temp file cannot be created) on
/// Unix.
fn make_unwritable(target: &Path) {
    #[cfg(windows)]
    {
        let mut permissions = fs::metadata(target).expect("target metadata").permissions();
        permissions.set_readonly(true);
        fs::set_permissions(target, permissions).expect("mark read-only");
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let parent = target.parent().expect("target parent");
        fs::set_permissions(parent, fs::Permissions::from_mode(0o555))
            .expect("mark parent read-only");
    }
}

fn restore_writable(target: &Path) {
    #[cfg(windows)]
    {
        // Windows read-only is an attribute, not a permission mode.
        #[allow(clippy::permissions_set_readonly_false)]
        {
            if let Ok(metadata) = fs::metadata(target) {
                let mut permissions = metadata.permissions();
                if permissions.readonly() {
                    permissions.set_readonly(false);
                    let _ = fs::set_permissions(target, permissions);
                }
            }
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(parent) = target.parent() {
            let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o755));
        }
    }
}

#[test]
fn rext_installer_installs_dependency_chain() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

    let utf8 = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .config("utf8ext_config.yaml", CONFIG)
        .private("UTF8Ext.extra.dll", DLL_OTHER);
    let utf8_path = package_path(dir.path(), &utf8);
    let report = install_subplugin(&game, &utf8_path).expect("install UTF8Ext");
    assert_eq!(report.name, "UTF8Ext");
    assert_eq!(report.version, StrictVersion::new(1, 2, 2));
    assert_eq!(report.status, PluginStatus::Installed);
    assert_eq!(
        report.config_installed,
        vec!["RExtPlugins/Configs/UTF8Ext/utf8ext_config.yaml".to_string()]
    );
    assert!(report.config_preserved.is_empty());

    let installed = plugin_dir(&game, "UTF8Ext");
    for (_, target, bytes) in utf8.plugin_files() {
        let relative = target
            .strip_prefix("RExtPlugins/SubPlugins/UTF8Ext/")
            .expect("plugin target");
        assert_file(&installed.join(relative), &bytes);
        assert_eq!(
            sha_hex(&fs::read(installed.join(relative)).expect("read installed")),
            sha_hex(&bytes)
        );
    }
    let installed_manifest = fs::read(installed.join("manifest.yaml")).expect("manifest");
    assert_eq!(
        parse_manifest_bytes(&installed_manifest).expect("installed manifest"),
        {
            let spec = &utf8;
            parse_manifest_bytes(&spec.manifest_yaml().into_bytes()).expect("package manifest")
        }
    );
    assert_file(
        &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
        CONFIG,
    );
    assert_file(
        &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
        CONFIG,
    );
    assert!(game.join("RExtPlugins/Logs/UTF8Ext").is_dir());
    assert_absent(&game.join(PLUGINS_YAML_REL));
    assert_eq!(staging_entries(&game), 0);

    let ime = PackageSpec::plugin("IMExt", "1.2.2")
        .dependency("UTF8Ext", ">=1.2.2")
        .config("imext_config.yaml", CONFIG);
    let ime_path = package_path(dir.path(), &ime);
    let ime_report = install_subplugin(&game, &ime_path).expect("install IMExt");
    assert_eq!(ime_report.status, PluginStatus::Installed);
    assert_file(&plugin_dir(&game, "IMExt").join("IMExt.dll"), &ime.dll);
    assert_file(
        &defaults_dir(&game, "IMExt", "1.2.2").join("imext_config.yaml"),
        CONFIG,
    );

    let view = read_installed_view(&game).expect("installed view");
    assert!(view.enabled.is_empty());
    assert_eq!(view.plugins.len(), 2);
    for name in ["UTF8Ext", "IMExt"] {
        assert_eq!(
            view.plugin(name).expect("installed plugin").status,
            PluginStatus::Installed
        );
        assert!(view
            .plugin(name)
            .expect("installed plugin")
            .broken_reasons
            .is_empty());
    }
}

#[test]
fn rext_installer_preserves_existing_config() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    write(
        &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
        USER_CONFIG,
    );

    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install UTF8Ext");

    assert!(report.config_installed.is_empty());
    assert_eq!(
        report.config_preserved,
        vec!["RExtPlugins/Configs/UTF8Ext/utf8ext_config.yaml".to_string()]
    );
    assert_file(
        &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
        USER_CONFIG,
    );
    assert_file(
        &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
        CONFIG,
    );
}

fn parse_single_yaml_document(text: &str) -> Yaml {
    let documents = YamlLoader::load_from_str(text).expect("parse yaml");
    assert_eq!(documents.len(), 1, "expected exactly one YAML document");
    documents.into_iter().next().expect("document")
}

#[test]
fn rext_installer_backfills_missing_config_key() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "Backfill").join("config.yaml");
    write(&target, b"# user\nuser_key: mine\n");

    let spec = PackageSpec::plugin("Backfill", "1.2.2").config(
        "config.yaml",
        b"# default\nuser_key: default\nextra: backfilled\n",
    );
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install Backfill");

    assert!(report.config_installed.is_empty());
    assert_eq!(
        report.config_merged,
        vec!["RExtPlugins/Configs/Backfill/config.yaml".to_string()]
    );
    assert!(report.config_preserved.is_empty());
    let text = fs::read_to_string(&target).expect("read merged config");
    let document = parse_single_yaml_document(&text);
    assert_eq!(document["user_key"], Yaml::String("mine".to_string()));
    assert_eq!(document["extra"], Yaml::String("backfilled".to_string()));
}

#[test]
fn rext_installer_keeps_config_when_structure_matches() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "Complete").join("config.yaml");
    let user = b"alpha: mine\nbeta: also-mine\n";
    write(&target, user);

    let spec = PackageSpec::plugin("Complete", "1.2.2")
        .config("config.yaml", b"alpha: default\nbeta: default\n");
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install Complete");

    assert!(report.config_merged.is_empty());
    assert_eq!(
        report.config_preserved,
        vec!["RExtPlugins/Configs/Complete/config.yaml".to_string()]
    );
    assert_file(&target, user);

    // No backfill means no rewrite: quoted scalars keep their exact bytes
    // and are never normalized through the emitter.
    let quoted_target = config_dir(&game, "Quoted").join("config.yaml");
    let quoted = b"alpha: \"true\"\nspeed: \"077\"\n";
    write(&quoted_target, quoted);
    let quoted_spec = PackageSpec::plugin("Quoted", "1.2.2")
        .config("config.yaml", b"alpha: default\nspeed: default\n");
    let quoted_path = package_path(dir.path(), &quoted_spec);
    let quoted_report = install_subplugin(&game, &quoted_path).expect("install Quoted");
    assert!(quoted_report.config_merged.is_empty());
    assert_eq!(
        quoted_report.config_preserved,
        vec!["RExtPlugins/Configs/Quoted/config.yaml".to_string()]
    );
    assert_file(&quoted_target, quoted);
}

#[test]
fn rext_installer_handles_unparseable_and_empty_config() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

    let broken_target = config_dir(&game, "Broken").join("config.yaml");
    let broken = b"alpha: [unterminated\n";
    write(&broken_target, broken);
    let broken_spec =
        PackageSpec::plugin("Broken", "1.2.2").config("config.yaml", b"alpha: default\n");
    let broken_path = package_path(dir.path(), &broken_spec);
    let broken_report = install_subplugin(&game, &broken_path).expect("install Broken");
    assert!(broken_report.config_merged.is_empty());
    assert_eq!(
        broken_report.config_preserved,
        vec!["RExtPlugins/Configs/Broken/config.yaml".to_string()]
    );
    assert_file(&broken_target, broken);

    let multi_target = config_dir(&game, "MultiDoc").join("config.yaml");
    let multi = b"alpha: mine\n---\nbeta: other\n";
    write(&multi_target, multi);
    let multi_spec = PackageSpec::plugin("MultiDoc", "1.2.2")
        .config("config.yaml", b"alpha: default\nbeta: default\n");
    let multi_path = package_path(dir.path(), &multi_spec);
    let multi_report = install_subplugin(&game, &multi_path).expect("install MultiDoc");
    assert!(multi_report.config_merged.is_empty());
    assert_eq!(
        multi_report.config_preserved,
        vec!["RExtPlugins/Configs/MultiDoc/config.yaml".to_string()]
    );
    assert_file(&multi_target, multi);

    let empty_target = config_dir(&game, "EmptyDoc").join("config.yaml");
    let empty = b"---\n";
    write(&empty_target, empty);
    let empty_spec =
        PackageSpec::plugin("EmptyDoc", "1.2.2").config("config.yaml", b"alpha: default\n");
    let empty_path = package_path(dir.path(), &empty_spec);
    let empty_report = install_subplugin(&game, &empty_path).expect("install EmptyDoc");
    assert_eq!(
        empty_report.config_merged,
        vec!["RExtPlugins/Configs/EmptyDoc/config.yaml".to_string()]
    );
    assert!(empty_report.config_preserved.is_empty());
    let text = fs::read_to_string(&empty_target).expect("read backfilled config");
    let document = parse_single_yaml_document(&text);
    assert_eq!(document["alpha"], Yaml::String("default".to_string()));
}

#[test]
fn rext_installer_backfills_nested_config_and_keeps_user_sequences() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "Nested").join("config.yaml");
    write(&target, b"nested:\n  kept: mine\nlist:\n  - mine\n");

    let spec = PackageSpec::plugin("Nested", "1.2.2").config(
        "config.yaml",
        b"nested:\n  added: default\n  kept: default\nlist:\n  - default\n",
    );
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install Nested");

    assert_eq!(
        report.config_merged,
        vec!["RExtPlugins/Configs/Nested/config.yaml".to_string()]
    );
    let text = fs::read_to_string(&target).expect("read merged config");
    let document = parse_single_yaml_document(&text);
    assert_eq!(document["nested"]["kept"], Yaml::String("mine".to_string()));
    assert_eq!(
        document["nested"]["added"],
        Yaml::String("default".to_string())
    );
    assert_eq!(document["list"][0], Yaml::String("mine".to_string()));
    assert_eq!(document["list"].as_vec().expect("sequence").len(), 1);
}

#[test]
fn rext_installer_preserves_non_yaml_config() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "Binary").join("settings.cfg");
    let user = b"user=1\n";
    write(&target, user);

    let spec = PackageSpec::plugin("Binary", "1.2.2").config("settings.cfg", b"default=1\n");
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install Binary");

    assert!(report.config_merged.is_empty());
    assert_eq!(
        report.config_preserved,
        vec!["RExtPlugins/Configs/Binary/settings.cfg".to_string()]
    );
    assert_file(&target, user);
}

#[test]
fn rext_installer_config_merge_is_idempotent_across_reinstall() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target_rel = "RExtPlugins/Configs/Idem/config.yaml".to_string();
    let target = config_dir(&game, "Idem").join("config.yaml");
    let spec = PackageSpec::plugin("Idem", "1.2.2").config("config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);

    let first = install_subplugin(&game, &path).expect("first install");
    assert_eq!(first.config_installed, vec![target_rel.clone()]);
    assert!(first.config_merged.is_empty());

    let uninstall = uninstall_subplugin(&game, "Idem", false, false).expect("uninstall");
    assert_eq!(
        uninstall.retained_config_dir,
        Some(config_dir(&game, "Idem"))
    );

    let second = install_subplugin(&game, &path).expect("second install");
    assert_eq!(second.config_preserved, vec![target_rel.clone()]);
    assert!(second.config_merged.is_empty());
    assert_file(&target, CONFIG);

    let third = install_subplugin(&game, &path).expect("third install");
    assert_eq!(third.config_preserved, vec![target_rel]);
    assert!(third.config_merged.is_empty());
    assert_file(&target, CONFIG);
}

#[test]
fn rext_installer_merge_writes_once_then_preserves() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "Once").join("config.yaml");
    write(&target, b"user_key: mine\n");

    let spec = PackageSpec::plugin("Once", "1.2.2")
        .config("config.yaml", b"user_key: default\nextra: default\n");
    let path = package_path(dir.path(), &spec);

    let first = install_subplugin(&game, &path).expect("first reinstall");
    assert_eq!(
        first.config_merged,
        vec!["RExtPlugins/Configs/Once/config.yaml".to_string()]
    );
    let after_merge = fs::read(&target).expect("read merged config");
    let document =
        parse_single_yaml_document(std::str::from_utf8(&after_merge).expect("merged utf8"));
    assert_eq!(document["extra"], Yaml::String("default".to_string()));

    let second = install_subplugin(&game, &path).expect("second reinstall");
    assert!(second.config_merged.is_empty());
    assert_eq!(
        second.config_preserved,
        vec!["RExtPlugins/Configs/Once/config.yaml".to_string()]
    );
    assert_file(&target, &after_merge);
}

#[test]
fn rext_installer_merge_keeps_non_string_keys() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = config_dir(&game, "NumericKey").join("config.yaml");
    write(&target, b"1: mine\n");

    let spec = PackageSpec::plugin("NumericKey", "1.2.2")
        .config("config.yaml", b"1: default\nadded: backfilled\n");
    let path = package_path(dir.path(), &spec);
    let report = install_subplugin(&game, &path).expect("install NumericKey");

    assert_eq!(
        report.config_merged,
        vec!["RExtPlugins/Configs/NumericKey/config.yaml".to_string()]
    );
    let text = fs::read_to_string(&target).expect("read merged config");
    let document = parse_single_yaml_document(&text);
    let map = document.as_hash().expect("mapping");
    assert_eq!(
        map.get(&Yaml::Integer(1)),
        Some(&Yaml::String("mine".to_string()))
    );
    assert_eq!(
        map.get(&Yaml::String("added".to_string())),
        Some(&Yaml::String("backfilled".to_string()))
    );
}

#[test]
fn rext_installer_enables_in_dependency_order_and_disables_one() {
    let (dir, game) = game_sandbox();
    prepare_installed_chain(&game, dir.path());

    let utf8 = enable_subplugin(&game, "UTF8Ext").expect("enable UTF8Ext");
    assert_eq!(utf8.enabled, vec!["UTF8Ext".to_string()]);
    assert!(utf8.changed);
    let repeated = enable_subplugin(&game, "UTF8Ext").expect("enable again");
    assert!(!repeated.changed);
    assert_eq!(repeated.enabled, vec!["UTF8Ext".to_string()]);
    let ime = enable_subplugin(&game, "IMExt").expect("enable IMExt");
    assert_eq!(
        ime.enabled,
        vec!["UTF8Ext".to_string(), "IMExt".to_string()]
    );
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["UTF8Ext".to_string(), "IMExt".to_string()]
    );

    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("UTF8Ext").expect("UTF8Ext").status,
        PluginStatus::Enabled
    );
    assert_eq!(
        view.plugin("IMExt").expect("IMExt").status,
        PluginStatus::Enabled
    );

    let disable = disable_subplugin(&game, "IMExt", false).expect("disable IMExt");
    assert_eq!(disable.enabled, vec!["UTF8Ext".to_string()]);
    assert!(disable.cascaded.is_empty());
    assert!(disable.changed);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["UTF8Ext".to_string()]
    );
    let text = fs::read_to_string(game.join(PLUGINS_YAML_REL)).expect("read text");
    let utf8_offset = text.find("- UTF8Ext").expect("UTF8Ext entry");
    assert!(!text.contains("- IMExt"));
    assert!(utf8_offset > 0);
}

#[test]
fn rext_installer_disable_blocks_dependents_and_cascades() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "B", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );
    enable_subplugin(&game, "B").expect("enable B");
    enable_subplugin(&game, "A").expect("enable A");
    let before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml before");

    let error = disable_subplugin(&game, "B", false).expect_err("dependent blocks");
    assert_eq!(error.code(), "installer.required_by_enabled");
    assert_eq!(error.spec_ref(), "§9.10");
    let InstallerError::RequiredByEnabled { dependents, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(dependents, &vec!["A".to_string()]);
    assert_eq!(
        fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml after block"),
        before
    );

    let report = disable_subplugin(&game, "B", true).expect("cascade disable B");
    assert_eq!(report.cascaded, vec!["A".to_string()]);
    assert_eq!(report.removed, vec!["A".to_string(), "B".to_string()]);
    assert!(report.enabled.is_empty());
    assert!(plugin_dir(&game, "A").is_dir());
    assert!(plugin_dir(&game, "B").is_dir());
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
}

#[test]
fn rext_installer_enable_auto_enables_installed_dependency() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
    install_fixture_plugin(
        &game,
        "IMExt",
        "1.2.2",
        &[("UTF8Ext".to_string(), ">=1.2.2".to_string())],
    );

    let report = enable_subplugin(&game, "IMExt").expect("enable IMExt");
    assert_eq!(report.name, "IMExt");
    assert_eq!(report.status, PluginStatus::Enabled);
    assert_eq!(
        report.enabled,
        vec!["UTF8Ext".to_string(), "IMExt".to_string()]
    );
    assert!(report.changed);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["UTF8Ext".to_string(), "IMExt".to_string()]
    );
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("UTF8Ext").expect("UTF8Ext").status,
        PluginStatus::Enabled
    );
    assert_eq!(
        view.plugin("IMExt").expect("IMExt").status,
        PluginStatus::Enabled
    );

    let yaml_before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml before");
    let repeated = enable_subplugin(&game, "IMExt").expect("enable again");
    assert!(!repeated.changed);
    assert_eq!(repeated.enabled, report.enabled);
    assert_eq!(
        fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml after"),
        yaml_before,
        "idempotent enable must not rewrite plugins.yaml"
    );
}

#[test]
fn rext_installer_enable_auto_enables_transitive_chain() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "A", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "B",
        "1.0.0",
        &[("A".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "C",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );

    let report = enable_subplugin(&game, "C").expect("enable C");
    assert_eq!(report.name, "C");
    assert_eq!(report.status, PluginStatus::Enabled);
    assert_eq!(
        report.enabled,
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    );
    assert!(report.changed);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    );
    let view = read_installed_view(&game).expect("view");
    for name in ["A", "B", "C"] {
        assert_eq!(
            view.plugin(name).expect("plugin").status,
            PluginStatus::Enabled,
            "{name} must be enabled"
        );
    }
}

#[test]
fn rext_installer_enable_auto_enables_partially_enabled_chain() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "A", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "B",
        "1.0.0",
        &[("A".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "C",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );
    enable_subplugin(&game, "A").expect("enable A");

    let report = enable_subplugin(&game, "C").expect("enable C");
    assert_eq!(report.name, "C");
    assert_eq!(report.status, PluginStatus::Enabled);
    assert_eq!(
        report.enabled,
        vec!["A".to_string(), "B".to_string(), "C".to_string()]
    );
    assert!(report.changed);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["A".to_string(), "B".to_string(), "C".to_string()],
        "already enabled A is kept once, then B and C are added"
    );
    let view = read_installed_view(&game).expect("view");
    for name in ["A", "B", "C"] {
        assert_eq!(
            view.plugin(name).expect("plugin").status,
            PluginStatus::Enabled,
            "{name} must be enabled"
        );
    }
}

#[test]
fn rext_installer_enable_missing_dependency_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(
        &game,
        "X",
        "1.0.0",
        &[("Y".to_string(), ">=1.0.0".to_string())],
    );

    let error = enable_subplugin(&game, "X").expect_err("missing dependency");
    assert_eq!(error.code(), "installer.dependency_missing");
    assert_eq!(error.spec_ref(), "§9.8");
    let InstallerError::DependencyMissing { plugin, dependency } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "X");
    assert_eq!(dependency, "Y");
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_broken_dependency_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Y", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "X",
        "1.0.0",
        &[("Y".to_string(), ">=1.0.0".to_string())],
    );
    fs::remove_file(plugin_dir(&game, "Y").join("Y.dll")).expect("break Y");

    let error = enable_subplugin(&game, "X").expect_err("broken dependency");
    assert_eq!(error.code(), "installer.dependency_unreadable");
    assert_eq!(error.spec_ref(), "§9.8");
    let InstallerError::DependencyUnreadable {
        plugin, dependency, ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "X");
    assert_eq!(dependency, "Y");
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_unsatisfied_dependency_version_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Y", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "X",
        "1.0.0",
        &[("Y".to_string(), ">=2.0.0".to_string())],
    );

    let error = enable_subplugin(&game, "X").expect_err("version unsatisfied");
    assert_eq!(error.code(), "installer.dependency_version");
    assert_eq!(error.spec_ref(), "§7.4");
    let InstallerError::DependencyVersionUnsatisfied {
        plugin,
        dependency,
        required,
        installed,
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "X");
    assert_eq!(dependency, "Y");
    assert_eq!(required, ">=2.0.0");
    assert_eq!(*installed, StrictVersion::new(1, 0, 0));
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    assert_eq!(view.plugin("X").expect("X").status, PluginStatus::Installed);
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_validates_enabled_intermediate_dependency() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Base", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Mid",
        "1.0.0",
        &[("Base".to_string(), ">=2.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "Top",
        "1.0.0",
        &[("Mid".to_string(), ">=1.0.0".to_string())],
    );
    // `Mid` is already enabled, yet its own dependency constraint on the
    // disabled `Base 1.0.0` is unsatisfied; enabling `Top` must validate
    // every reachable node before writing anything.
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Mid".to_string()]).expect("plugins.yaml");

    let error = enable_subplugin(&game, "Top").expect_err("unsatisfied intermediate");
    assert_eq!(error.code(), "installer.dependency_version");
    let InstallerError::DependencyVersionUnsatisfied {
        plugin,
        dependency,
        required,
        installed,
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "Mid");
    assert_eq!(dependency, "Base");
    assert_eq!(required, ">=2.0.0");
    assert_eq!(*installed, StrictVersion::new(1, 0, 0));
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["Mid".to_string()],
        "nothing is enabled when a reachable node fails validation"
    );
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("Top").expect("Top").status,
        PluginStatus::Installed
    );
    assert_eq!(
        view.plugin("Base").expect("Base").status,
        PluginStatus::Installed
    );
}

#[test]
fn rext_installer_enable_cycle_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "B",
        "1.0.0",
        &[("A".to_string(), ">=1.0.0".to_string())],
    );

    let error = enable_subplugin(&game, "A").expect_err("dependency cycle");
    assert_eq!(error.code(), "installer.dependency_cycle");
    assert_eq!(error.spec_ref(), "§9.9");
    let InstallerError::DependencyCycle { plugins } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugins, &vec!["A".to_string(), "B".to_string()]);
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    assert_eq!(view.plugin("A").expect("A").status, PluginStatus::Installed);
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_conflict_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Other", "2.0.0", &[]);
    let manifest = PackageSpec::plugin("Target", "1.0.0")
        .conflict("Other", ">=2.0.0")
        .manifest_yaml();
    write(
        &plugin_dir(&game, "Target").join("manifest.yaml"),
        manifest.as_bytes(),
    );
    write(&plugin_dir(&game, "Target").join("Target.dll"), b"MZ");

    let error = enable_subplugin(&game, "Target").expect_err("conflict");
    assert_eq!(error.code(), "installer.conflict");
    assert_eq!(error.spec_ref(), "§7.4");
    let InstallerError::Conflict {
        plugin,
        conflicting,
        source,
        ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "Target");
    assert_eq!(conflicting, "Other");
    assert_eq!(*source, ConflictSource::PackageDeclares);
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("Target").expect("Target").status,
        PluginStatus::Installed
    );
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_conflicting_dependency_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "A", "1.0.0", &[]);
    install_fixture_plugin(&game, "Other", "2.0.0", &[]);
    let manifest = PackageSpec::plugin("B", "1.0.0")
        .dependency("A", ">=1.0.0")
        .conflict("Other", ">=2.0.0")
        .manifest_yaml();
    write(
        &plugin_dir(&game, "B").join("manifest.yaml"),
        manifest.as_bytes(),
    );
    write(&plugin_dir(&game, "B").join("B.dll"), b"MZ");
    install_fixture_plugin(
        &game,
        "X",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );

    let error = enable_subplugin(&game, "X").expect_err("dependency conflict");
    assert_eq!(error.code(), "installer.conflict");
    let InstallerError::Conflict {
        plugin,
        conflicting,
        ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "B");
    assert_eq!(conflicting, "Other");
    assert_absent(&game.join(PLUGINS_YAML_REL));
    let view = read_installed_view(&game).expect("view");
    for name in ["A", "B", "X"] {
        assert_eq!(
            view.plugin(name).expect("plugin").status,
            PluginStatus::Installed,
            "{name} must stay disabled"
        );
    }
    assert!(view.enabled.is_empty());
}

#[test]
fn rext_installer_enable_cycle_with_enabled_node_writes_nothing() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "B",
        "1.0.0",
        &[("A".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["A".to_string()]).expect("plugins.yaml");

    let error = enable_subplugin(&game, "B").expect_err("dependency cycle");
    assert_eq!(error.code(), "installer.dependency_cycle");
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["A".to_string()]
    );
}

// TC-UN-002: uninstalling an enabled plugin needs no prior disable; its
// `plugins.yaml` entry is dropped and the user configuration is kept.
#[test]
fn rext_installer_uninstall_enabled_plugin_drops_yaml_entry_and_keeps_config() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "B", "1.0.0", &[]);
    write(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
    write(
        &defaults_dir(&game, "B", "1.0.0").join("default.yaml"),
        CONFIG,
    );
    enable_subplugin(&game, "B").expect("enable B");

    let report = uninstall_subplugin(&game, "B", false, false).expect("uninstall enabled B");
    assert_eq!(report.name, "B");
    assert!(report.cascaded.is_empty());
    assert_absent(&plugin_dir(&game, "B"));
    assert!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty(),
        "the uninstall drops the enabled entry"
    );
    assert_file(&config_dir(&game, "B").join("user.yaml"), USER_CONFIG);
    let defaults_root = game.join(DEFAULTS_REL).join("B");
    assert_absent(&defaults_root);
    assert_eq!(report.removed_defaults_dir, Some(defaults_root));
    assert_eq!(report.removed_config_dir, None);
    assert_eq!(report.retained_config_dir, Some(config_dir(&game, "B")));
    assert_eq!(staging_entries(&game), 0);

    let error = uninstall_subplugin(&game, "B", false, false).expect_err("already removed");
    assert_eq!(error.code(), "installer.plugin_not_installed");
}

// TC-UN-003: enabled dependents block the uninstall with a structured
// list; `force` uninstalls them farthest-first, then the target.
#[test]
fn rext_installer_uninstall_force_cascades_enabled_dependents() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "C", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "B",
        "1.0.0",
        &[("C".to_string(), ">=1.0.0".to_string())],
    );
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );
    enable_subplugin(&game, "C").expect("enable C");
    enable_subplugin(&game, "B").expect("enable B");
    enable_subplugin(&game, "A").expect("enable A");
    write(&config_dir(&game, "A").join("user.yaml"), USER_CONFIG);
    write(&config_dir(&game, "C").join("user.yaml"), USER_CONFIG);

    let error = uninstall_subplugin(&game, "C", false, false).expect_err("dependent blocks");
    assert_eq!(error.code(), "installer.dependents_enabled");
    assert_eq!(error.spec_ref(), "§9.12");
    let InstallerError::DependentsEnabled { name, dependents } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(name, "C");
    assert_eq!(dependents, &vec!["B".to_string()]);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml untouched"),
        vec!["C".to_string(), "B".to_string(), "A".to_string()]
    );

    let report = uninstall_subplugin(&game, "C", true, true).expect("forced cascade");
    assert_eq!(report.name, "C");
    assert_eq!(report.cascaded, vec!["A".to_string(), "B".to_string()]);
    for name in ["A", "B", "C"] {
        assert_absent(&plugin_dir(&game, name));
    }
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
    // `remove_config` also applies to the cascaded dependents.
    assert_absent(&config_dir(&game, "C"));
    assert_absent(&config_dir(&game, "A"));
}

// TC-UN-005 (CP-A-11): a three-level cascade uninstalls farthest
// dependents first (Gamma, Beta, Alpha).
#[test]
fn rext_installer_uninstall_three_level_cascade_orders_dependents_first() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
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
    enable_subplugin(&game, "Alpha").expect("enable Alpha");
    enable_subplugin(&game, "Beta").expect("enable Beta");
    enable_subplugin(&game, "Gamma").expect("enable Gamma");

    let report = uninstall_subplugin(&game, "Alpha", false, true).expect("forced cascade");
    assert_eq!(report.name, "Alpha");
    assert_eq!(
        report.cascaded,
        vec!["Gamma".to_string(), "Beta".to_string()]
    );
    for name in ["Alpha", "Beta", "Gamma"] {
        assert_absent(&plugin_dir(&game, name));
    }
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
}

// TC-UN-006 (CP-A-14): `remove_config` also deletes the cascaded
// dependents' configuration directories.
#[test]
fn rext_installer_uninstall_force_remove_config_cascades_to_dependents() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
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
    enable_subplugin(&game, "Alpha").expect("enable Alpha");
    enable_subplugin(&game, "Beta").expect("enable Beta");
    enable_subplugin(&game, "Gamma").expect("enable Gamma");
    for name in ["Alpha", "Beta", "Gamma"] {
        write(&config_dir(&game, name).join("user.yaml"), USER_CONFIG);
    }

    let report = uninstall_subplugin(&game, "Alpha", true, true).expect("forced cascade");
    assert_eq!(
        report.cascaded,
        vec!["Gamma".to_string(), "Beta".to_string()]
    );
    for name in ["Alpha", "Beta", "Gamma"] {
        assert_absent(&plugin_dir(&game, name));
        assert_absent(&config_dir(&game, name));
    }
}

// TC-UN-004: installed but disabled dependents stay in place (the scan
// reports them); they neither block the uninstall nor get removed.
#[test]
fn rext_installer_uninstall_leaves_disabled_dependent_in_place() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "B", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0".to_string())],
    );

    let report = uninstall_subplugin(&game, "B", false, false).expect("uninstall B");
    assert!(report.cascaded.is_empty());
    assert_absent(&plugin_dir(&game, "B"));
    assert!(plugin_dir(&game, "A").is_dir(), "A is left installed");

    let error = enable_subplugin(&game, "A").expect_err("A lost its dependency");
    assert_eq!(error.code(), "installer.dependency_missing");
    let InstallerError::DependencyMissing { dependency, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(dependency, "B");
}

// TC-UN-007: an enabled plugin with an unreadable manifest has unknown
// dependency edges; a forced uninstall removes it instead of leaving a
// dangling enabled entry behind.
#[test]
fn rext_installer_uninstall_force_cascades_broken_enabled_dependent() {
    let (_dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    install_fixture_plugin(&game, "Beta", "1.0.0", &[]);
    write(
        &plugin_dir(&game, "Beta").join("manifest.yaml"),
        b"- not a manifest\n",
    );
    write_plugins_yaml(
        &game.join(PLUGINS_YAML_REL),
        &["Alpha".to_string(), "Beta".to_string()],
    )
    .expect("plugins.yaml");
    let view = read_installed_view(&game).expect("view");
    let beta = view.plugin("Beta").expect("Beta");
    assert_eq!(beta.status, PluginStatus::Broken);
    assert!(beta.manifest.is_none(), "the manifest must be unreadable");

    let error = uninstall_subplugin(&game, "Alpha", false, false)
        .expect_err("the unknown dependent blocks the uninstall");
    assert_eq!(error.code(), "installer.dependents_enabled");

    let report = uninstall_subplugin(&game, "Alpha", false, true).expect("forced cascade");
    assert_eq!(report.name, "Alpha");
    assert_eq!(report.cascaded, vec!["Beta".to_string()]);
    for name in ["Alpha", "Beta"] {
        assert_absent(&plugin_dir(&game, name));
    }
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
}

#[test]
fn rext_installer_install_preconditions_are_structured() {
    let (dir, game) = game_sandbox();
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("core missing");
    assert_eq!(error.code(), "installer.core_not_installed");
    assert_eq!(error.spec_ref(), "§9.8");
    assert_absent(&game.join(MANAGER_REL));

    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    fs::remove_file(game.join("RExtPlugins/RExtCore/RExtCore.dll")).expect("remove core dll");
    let error = install_subplugin(&game, &path).expect_err("core broken");
    assert_eq!(error.code(), "installer.core_unavailable");
    assert_absent(&game.join(MANAGER_REL));
}

#[test]
fn rext_installer_install_rejects_incompatible_core() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").compat("1.1.0");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("incompatible");
    assert_eq!(error.code(), "compat.core_mismatch");
    assert_eq!(error.spec_ref(), "§7.3");
    let InstallerError::Compat(source) = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(source.required, StrictVersion::new(1, 1, 0));
    assert_eq!(source.current, StrictVersion::new(1, 0, 0));
    assert_eq!(
        error.to_string(),
        "RExtCore compatibility mismatch: UTF8Ext, required=1.1.0, current=1.0.0"
    );
    assert_absent(&plugin_dir(&game, "UTF8Ext"));
    assert_absent(&game.join(MANAGER_REL));
}

#[test]
fn rext_installer_enable_checks_core_compatibility() {
    let (dir, game) = game_sandbox();
    prepare_installed_chain(&game, dir.path());
    // Downgrade the core compatibility baseline after the install.
    write(
        &game.join("RExtPlugins/RExtCore/manifest.yaml"),
        core_manifest("1.2.2", "2.0.0", SHA_EXE).as_bytes(),
    );

    let error = enable_subplugin(&game, "UTF8Ext").expect_err("incompatible core");
    assert_eq!(error.code(), "compat.core_mismatch");
    let InstallerError::Compat(source) = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(source.required, StrictVersion::new(1, 0, 0));
    assert_eq!(source.current, StrictVersion::new(2, 0, 0));
    assert_absent(&game.join(PLUGINS_YAML_REL));
}

#[test]
fn rext_installer_install_rejects_patch_level_core_mismatch() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.0.1", "1.0.1", SHA_EXE);
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").compat("1.0.2");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("patch baseline too high");
    let InstallerError::Compat(source) = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(source.required, StrictVersion::new(1, 0, 2));
    assert_eq!(source.current, StrictVersion::new(1, 0, 1));
    assert_eq!(error.spec_ref(), "§7.3");
}

#[test]
fn rext_installer_install_rejects_original_exe_mismatch() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").original_sha(SHA_EXE_OTHER);
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("original exe mismatch");
    assert_eq!(error.code(), "installer.original_exe_mismatch");
    assert_eq!(error.spec_ref(), "§7.5");
    let InstallerError::OriginalExeMismatch {
        expected, declared, ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(expected.to_string(), SHA_EXE);
    assert_eq!(declared.to_string(), SHA_EXE_OTHER);
}

#[test]
fn rext_installer_install_checks_dependencies_and_names() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

    let missing = PackageSpec::plugin("IMExt", "1.2.2").dependency("UTF8Ext", ">=1.2.2");
    let path = package_path(dir.path(), &missing);
    let error = install_subplugin(&game, &path).expect_err("dependency missing");
    assert_eq!(error.code(), "installer.dependency_missing");

    install_fixture_plugin(&game, "UTF8Ext", "1.0.0", &[]);
    let error = install_subplugin(&game, &path).expect_err("version unsatisfied");
    assert_eq!(error.code(), "installer.dependency_version");
    let InstallerError::DependencyVersionUnsatisfied { installed, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(*installed, StrictVersion::new(1, 0, 0));

    install_fixture_plugin(&game, "Case", "1.0.0", &[]);
    let conflicting = PackageSpec::plugin("case", "1.0.0");
    let path = package_path(dir.path(), &conflicting);
    let error = install_subplugin(&game, &path).expect_err("name conflict");
    assert_eq!(error.code(), "installer.name_conflict");
    assert_eq!(error.spec_ref(), "§6.6");
    let InstallerError::NameConflict { installed, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(installed, "Case");
    let view = read_installed_view(&game).expect("installed view");
    assert!(view.plugins.iter().all(|plugin| plugin.name != "case"));
}

#[test]
fn rext_installer_install_checks_conflicts() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Other", "2.0.0", &[]);

    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").conflict("Other", ">=2.0.0");
    let path = package_path(dir.path(), &spec);
    let error = install_subplugin(&game, &path).expect_err("conflict");
    assert_eq!(error.code(), "installer.conflict");
    assert_eq!(error.spec_ref(), "§7.4");
    let InstallerError::Conflict { source, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(*source, ConflictSource::PackageDeclares);
    assert_absent(&plugin_dir(&game, "UTF8Ext"));
}

#[test]
fn rext_installer_install_checks_dependent_ranges() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(
        &game,
        "A",
        "1.0.0",
        &[("B".to_string(), ">=1.0.0 <2.0.0".to_string())],
    );

    let outside_version = PackageSpec::plugin("B", "2.0.0");
    let outside_path = package_path(dir.path(), &outside_version);
    let error = install_subplugin(&game, &outside_path).expect_err("dependent range broken");
    assert_eq!(error.code(), "installer.dependent_version");
    assert_eq!(error.spec_ref(), "§9.8");
    let InstallerError::DependentVersionUnsatisfied {
        dependent,
        required,
        version,
        ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(dependent, "A");
    assert_eq!(required, ">=1.0.0 <2.0.0");
    assert_eq!(*version, StrictVersion::new(2, 0, 0));
    assert_absent(&plugin_dir(&game, "B"));

    let allowed = PackageSpec::plugin("B", "1.5.0");
    install_subplugin(&game, &package_path(dir.path(), &allowed)).expect("range satisfied");
    assert!(plugin_dir(&game, "B").join("B.dll").is_file());

    // A reinstall of the same package is checked the same way and must not
    // replace the compatible installed version.
    let error = install_subplugin(&game, &outside_path).expect_err("reinstall out of range");
    assert_eq!(error.code(), "installer.dependent_version");
    let installed = parse_manifest_bytes(
        &fs::read(plugin_dir(&game, "B").join("manifest.yaml")).expect("manifest"),
    )
    .expect("installed manifest");
    assert_eq!(installed.version, StrictVersion::new(1, 5, 0));
}

#[test]
fn rext_installer_installs_game_files_and_backs_up_originals() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let target = "media/packages/vanilla/fonts/test.ttf";
    write(&game.join(target), USER_CONFIG);

    let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file(target, DLL_OTHER);
    let report =
        install_subplugin(&game, &package_path(dir.path(), &spec)).expect("gameFiles must install");

    assert_file(&game.join(target), DLL_OTHER);
    let installed = report
        .game_files
        .iter()
        .find(|file| file.target == target)
        .expect("game file report");
    let backup = installed.backup.as_ref().expect("original backed up");
    assert_file(backup, USER_CONFIG);

    // Uninstall restores the pre-install original (spec §9.12 step 3).
    let uninstall = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");
    assert_file(&game.join(target), USER_CONFIG);
    assert!(uninstall.game_files.iter().any(|outcome| {
        matches!(outcome, GameFileOutcome::Restored { target: restored, .. } if restored == target)
    }));
}

#[test]
fn rext_installer_rejects_reserved_game_files_target() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file("rwr_game.exe", DLL_OTHER);
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("reserved target rejected");
    assert_eq!(error.code(), "manifest.invalid_target");
    assert_eq!(error.spec_ref(), "§6.5");
    assert_absent(&game.join(MANAGER_REL));
}

#[test]
fn rext_installer_rejects_file_at_plugin_directory() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let occupied = plugin_dir(&game, "UTF8Ext");
    write(&occupied, b"user owned file");
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("file is not a directory target");
    assert_eq!(error.code(), "installer.target_conflict");
    assert_eq!(error.spec_ref(), "§9.3");
    assert_file(&occupied, b"user owned file");
    assert_absent(&game.join(MANAGER_REL));
}

#[test]
fn rext_installer_reinstall_backs_up_old_plugin_directory() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL)
        .config("utf8ext_config.yaml", CONFIG);
    install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

    let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL_OTHER)
        .config("utf8ext_config.yaml", DLL_OTHER);
    let report = install_subplugin(&game, &package_path(dir.path(), &second)).expect("reinstall");
    assert_eq!(report.status, PluginStatus::Installed);
    let backup_dir = report.backup_dir.expect("plugin directory backed up");
    assert_file(
        &backup_dir.join("RExtPlugins/SubPlugins/UTF8Ext/UTF8Ext.dll"),
        DLL,
    );
    assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL_OTHER);
    // The user configuration from the first install is preserved.
    assert_file(
        &config_dir(&game, "UTF8Ext").join("utf8ext_config.yaml"),
        CONFIG,
    );
    assert_file(
        &defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml"),
        DLL_OTHER,
    );
    assert_eq!(read_installed_view(&game).expect("view").plugins.len(), 1);
    assert_eq!(staging_entries(&game), 0);
}

#[test]
fn rext_installer_restore_backup_directory_is_exact_sync() {
    let dir = sandbox();
    let backup = dir.path().join("backup/Plugin");
    let target = dir.path().join("target/Plugin");
    write(&backup.join("keep.txt"), b"keep");
    write(&backup.join("nested/kept.bin"), b"kept");
    write(&target.join("keep.txt"), b"stale");
    write(&target.join("nested/kept.bin"), b"kept");
    write(&target.join("extra.txt"), b"extra");
    write(&target.join("nested/extra.bin"), b"extra");

    restore_backup(&backup, &target).expect("restore directory");

    assert_file(&target.join("keep.txt"), b"keep");
    assert_file(&target.join("nested/kept.bin"), b"kept");
    assert_absent(&target.join("extra.txt"));
    assert_absent(&target.join("nested/extra.bin"));
}

#[test]
fn rext_installer_backup_failure_cleans_orphan_backups() {
    let dir = sandbox();
    let game = dir.path().join("game");
    fs::create_dir_all(&game).expect("game dir");
    write(&game.join("keep.txt"), b"keep");
    fs::create_dir_all(game.join("old_dir")).expect("old dir");
    write(&game.join("old_dir/file.txt"), b"old");
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).expect("outside dir");
    if !try_symlink_dir(&outside, &game.join("old_dir/link")) {
        eprintln!("skipping backup failure test: cannot create directory link");
        return;
    }

    let mut transaction = Transaction::begin(&game).expect("begin");
    let staged = transaction
        .stage_bytes("payload.bin", b"new")
        .expect("stage");
    transaction
        .replace_file(
            "new.txt",
            &staged,
            Sha256Hex::parse(&sha_hex(b"new")).expect("sha"),
        )
        .expect("replace");
    transaction.delete_path("keep.txt").expect("delete keep");
    transaction.delete_path("old_dir").expect("delete old_dir");

    let error = transaction.commit().expect_err("backup must fail");
    assert_eq!(error.code(), "installer.io");
    assert_file(&game.join("keep.txt"), b"keep");
    assert_file(&game.join("old_dir/file.txt"), b"old");
    assert_absent(&game.join("new.txt"));
    assert_eq!(staging_entries(&game), 0);
    let backups = fs::read_dir(manager_dir(&game).join("backups"))
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(backups, 0, "orphan backup root must be removed");
}

#[test]
fn rext_installer_rollback_failure_keeps_journal() {
    let dir = sandbox();
    let game = dir.path().join("game");
    fs::create_dir_all(&game).expect("game dir");
    let transaction = Transaction::begin(&game).expect("begin");
    let journal = Journal {
        schema_version: JOURNAL_SCHEMA_VERSION,
        txid: transaction.txid().to_string(),
        status: JournalStatus::Prepared,
        created_dirs: Vec::new(),
        operations: vec![JournalOperation {
            target: "payload.txt".to_string(),
            kind: JournalKind::Replace,
            backup: Some("RExtPlugins/missing-backup.bin".to_string()),
            expected_sha256: None,
        }],
    };
    let journal_path = manager_dir(&game)
        .join("journal")
        .join(format!("{}.json", transaction.txid()));
    write(
        &journal_path,
        &serde_json::to_vec_pretty(&journal).expect("serialize journal"),
    );

    let cause = InstallerError::Io {
        context: "injected rollback failure".to_string(),
        message: "injected".to_string(),
    };
    let error = transaction.rollback_after_commit(cause);
    assert_eq!(error.code(), "installer.rollback");
    assert!(matches!(error, InstallerError::TransactionRollback { .. }));
    assert!(
        journal_path.is_file(),
        "failed rollback journal must be kept"
    );
    let journal: Journal =
        serde_json::from_slice(&fs::read(&journal_path).expect("journal")).expect("parse");
    assert_eq!(journal.status, JournalStatus::RollbackFailed);
}

#[test]
fn rext_installer_failed_commit_rolls_back_via_journal() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);

    let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
    write(&defaults_target, b"old native template\n");
    write(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
    make_unwritable(&defaults_target);
    let before = snapshot_payload_tree(&game);

    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);
    let error = install_subplugin(&game, &path).expect_err("injected failure");
    restore_writable(&defaults_target);
    assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "failed install must not change the payload tree"
    );
    assert_absent(&plugin_dir(&game, "UTF8Ext"));
    assert_absent(&config_dir(&game, "UTF8Ext"));
    assert_absent(&game.join("RExtPlugins/Logs/UTF8Ext"));
    assert_file(&defaults_target, b"old native template\n");
    assert_file(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
    assert_eq!(staging_entries(&game), 0);

    let journals = journal_entries(&game);
    assert!(
        journals.is_empty(),
        "successfully rolled back journal must be removed"
    );
    let backups: Vec<PathBuf> = fs::read_dir(manager_dir(&game).join("backups"))
        .expect("backups dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    assert_eq!(backups.len(), 1, "backups must be kept for inspection");
    let backup_root = &backups[0];
    assert!(
        backup_root.is_dir(),
        "backups must be kept for inspection: {}",
        backup_root.display()
    );
    assert_file(
        &backup_root.join("RExtPlugins/.rext-manager/defaults/UTF8Ext/1.2.2/utf8ext_config.yaml"),
        b"old native template\n",
    );

    // The game tree is usable afterwards: a retry succeeds.
    let report = install_subplugin(&game, &path).expect("retry after rollback");
    assert_eq!(report.status, PluginStatus::Installed);
    assert_file(&defaults_target, CONFIG);
}

#[test]
fn rext_installer_failed_reinstall_restores_previous_plugin() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL)
        .config("utf8ext_config.yaml", CONFIG);
    install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

    let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
    make_unwritable(&defaults_target);
    let before = snapshot_payload_tree(&game);

    let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL_OTHER)
        .config("utf8ext_config.yaml", DLL_OTHER);
    let error =
        install_subplugin(&game, &package_path(dir.path(), &second)).expect_err("injected failure");
    restore_writable(&defaults_target);
    assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "failed reinstall must restore the previous payload tree"
    );
    assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
    assert_file(&defaults_target, CONFIG);
    let view = read_installed_view(&game).expect("view");
    assert_eq!(view.plugins.len(), 1);
    assert_eq!(
        view.plugin("UTF8Ext").expect("plugin").status,
        PluginStatus::Installed
    );
    assert_eq!(staging_entries(&game), 0);
    let journals = journal_entries(&game);
    assert_eq!(journals.len(), 1, "only the first install journal remains");
    assert_eq!(journals[0].status, JournalStatus::Committed);
    let backups: Vec<PathBuf> = fs::read_dir(manager_dir(&game).join("backups"))
        .expect("backups dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    assert_eq!(backups.len(), 1, "failed reinstall backup must be kept");
    assert_file(
        &backups[0].join("RExtPlugins/SubPlugins/UTF8Ext/UTF8Ext.dll"),
        DLL,
    );
    assert_file(
        &backups[0].join("RExtPlugins/.rext-manager/defaults/UTF8Ext/1.2.2/utf8ext_config.yaml"),
        CONFIG,
    );
}

#[test]
fn rext_installer_failed_reinstall_removes_new_subdirectories() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let first = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL)
        .config("utf8ext_config.yaml", CONFIG);
    install_subplugin(&game, &package_path(dir.path(), &first)).expect("first install");

    let defaults_target = defaults_dir(&game, "UTF8Ext", "1.2.2").join("utf8ext_config.yaml");
    make_unwritable(&defaults_target);
    let before = snapshot_payload_tree(&game);

    // A private payload may install into a nested target; the new
    // subdirectory must disappear on rollback.
    let second = PackageSpec::plugin("UTF8Ext", "1.2.2")
        .dll(DLL_OTHER)
        .private_target("nested.dll", "sub/foo.dll", DLL_OTHER)
        .config("utf8ext_config.yaml", DLL_OTHER);
    let error =
        install_subplugin(&game, &package_path(dir.path(), &second)).expect_err("injected failure");
    restore_writable(&defaults_target);
    assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

    assert_absent(&plugin_dir(&game, "UTF8Ext").join("sub"));
    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "rollback must remove directories created by the failed reinstall"
    );
}

#[test]
fn rext_installer_install_and_enable_runs_enable_after_commit() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);

    let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
    assert_eq!(report.install.status, PluginStatus::Installed);
    assert!(report.enable_error.is_none());
    let enable = report.enable.expect("enable step");
    assert_eq!(enable.status, PluginStatus::Enabled);
    assert_eq!(enable.enabled, vec!["UTF8Ext".to_string()]);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["UTF8Ext".to_string()]
    );
    assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
}

// TC-IE-002: "install and enable" enables the installed dependency chain
// first, so a disabled dependency no longer blocks the enable step.
#[test]
fn rext_installer_install_and_enable_cascades_disabled_dependency() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "UTF8Ext", "1.2.2", &[]);
    let spec = PackageSpec::plugin("IMExt", "1.2.2")
        .dependency("UTF8Ext", ">=1.2.2")
        .config("imext_config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);

    let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
    assert!(report.enable_error.is_none());
    let enable = report.enable.expect("enable step");
    assert_eq!(enable.name, "IMExt");
    assert_eq!(enable.status, PluginStatus::Enabled);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["UTF8Ext".to_string(), "IMExt".to_string()],
        "the dependency loads before its dependent"
    );
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("UTF8Ext").expect("UTF8Ext").status,
        PluginStatus::Enabled
    );
    assert_eq!(
        view.plugin("IMExt").expect("IMExt").status,
        PluginStatus::Enabled
    );
}

// TC-IE-003: a dependency chain that cannot be enabled is reported as a
// partial success: the install stays, the target stays disabled.
#[test]
fn rext_installer_install_and_enable_reports_broken_dependency_partially() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    install_fixture_plugin(&game, "Base", "1.2.2", &[]);
    install_fixture_plugin(
        &game,
        "Mid",
        "1.2.2",
        &[("Base".to_string(), ">=1.2.2".to_string())],
    );
    fs::remove_file(plugin_dir(&game, "Base").join("Base.dll")).expect("break Base");
    let spec = PackageSpec::plugin("Top", "1.2.2")
        .dependency("Mid", ">=1.2.2")
        .config("top_config.yaml", CONFIG);
    let path = package_path(dir.path(), &spec);

    let report = install_and_enable_subplugin(&game, &path).expect("install succeeds");
    assert_eq!(report.install.status, PluginStatus::Installed);
    assert!(report.enable.is_none(), "the target must not be enabled");
    let error = report.enable_error.expect("structured enable failure");
    assert_eq!(error.code(), "installer.dependency_unreadable");
    assert_eq!(error.spec_ref(), "§9.8");
    let InstallerError::DependencyUnreadable {
        plugin, dependency, ..
    } = &error
    else {
        panic!("unexpected error {error:?}");
    };
    assert_eq!(plugin, "Mid");
    assert_eq!(dependency, "Base");

    // The install transaction committed before the enable step; only the
    // enable step failed, so the files stay installed.
    assert_file(&plugin_dir(&game, "Top").join("Top.dll"), DLL);
    assert_file(&config_dir(&game, "Top").join("top_config.yaml"), CONFIG);
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("Top").expect("Top").status,
        PluginStatus::Installed
    );
    assert!(!view.enabled.iter().any(|name| names_conflict(name, "Top")));
}

// TC-IE-004 (CP-A-21): a three-level chain is enabled dependency-first.
#[test]
fn rext_installer_install_and_enable_cascades_three_level_chain() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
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
    let spec = PackageSpec::plugin("Gamma", "1.0.0").dependency("Beta", ">=1.0.0");
    let path = package_path(dir.path(), &spec);

    let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
    assert!(report.enable_error.is_none());
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["Alpha".to_string(), "Beta".to_string(), "Gamma".to_string()]
    );
}

// TC-IE-005 (CP-A-22): a diamond chain ends in a valid topological order
// (Alpha first, Delta last, every dependency before its dependent).
#[test]
fn rext_installer_install_and_enable_cascades_diamond_chain() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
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
    let spec = PackageSpec::plugin("Delta", "1.0.0")
        .dependency("Beta", ">=1.0.0")
        .dependency("Gamma", ">=1.0.0");
    let path = package_path(dir.path(), &spec);

    let report = install_and_enable_subplugin(&game, &path).expect("install and enable");
    assert!(report.enable_error.is_none());
    let enabled = read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml");
    assert_eq!(enabled.len(), 4, "all four plugins enabled: {enabled:?}");
    assert_eq!(enabled.first().map(String::as_str), Some("Alpha"));
    assert_eq!(enabled.last().map(String::as_str), Some("Delta"));
    let position = |name: &str| {
        enabled
            .iter()
            .position(|entry| entry == name)
            .unwrap_or_else(|| panic!("{name} missing from {enabled:?}"))
    };
    assert!(position("Alpha") < position("Beta"));
    assert!(position("Alpha") < position("Gamma"));
    assert!(position("Beta") < position("Delta"));
    assert!(position("Gamma") < position("Delta"));
}

#[test]
fn rext_installer_plugins_yaml_write_failure_keeps_install() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2").config("utf8ext_config.yaml", CONFIG);
    install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install UTF8Ext");

    let plugins_yaml = game.join(PLUGINS_YAML_REL);
    write(&plugins_yaml, b"enabled: []\n");
    make_unwritable(&plugins_yaml);
    let error = enable_subplugin(&game, "UTF8Ext").expect_err("plugins.yaml locked");
    restore_writable(&plugins_yaml);

    assert_eq!(error.code(), "plugins_yaml.io");
    assert_eq!(error.spec_ref(), "§5.2");
    assert_eq!(
        fs::read(&plugins_yaml).expect("plugins.yaml"),
        b"enabled: []\n"
    );
    assert_file(&plugin_dir(&game, "UTF8Ext").join("UTF8Ext.dll"), DLL);
}

#[test]
fn rext_installer_rejects_symlinked_plugin_directory_when_supported() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let outside = game.parent().expect("sandbox").join("outside-plugin");
    fs::create_dir_all(&outside).expect("outside dir");
    let subplugins = game.join(SUBPLUGINS_REL);
    fs::create_dir_all(&subplugins).expect("subplugins dir");
    let plugin_dir = plugin_dir(&game, "UTF8Ext");
    if !try_symlink_dir(&outside, &plugin_dir) {
        eprintln!("skipping symlinked plugin directory test: cannot create directory link");
        return;
    }
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("symlink rejected");
    assert_eq!(error.code(), "installer.symlink_target");
    assert_absent(&outside.join("UTF8Ext.dll"));
    assert_absent(&outside.join("manifest.yaml"));
}

#[test]
fn rext_installer_rejects_symlinked_subplugins_when_supported() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let outside = game.parent().expect("sandbox").join("outside-subplugins");
    fs::create_dir_all(&outside).expect("outside dir");
    let subplugins = game.join(SUBPLUGINS_REL);
    if !try_symlink_dir(&outside, &subplugins) {
        eprintln!("skipping symlinked SubPlugins test: cannot create directory link");
        return;
    }
    let spec = PackageSpec::plugin("UTF8Ext", "1.2.2");
    let path = package_path(dir.path(), &spec);

    let error = install_subplugin(&game, &path).expect_err("symlink rejected");
    assert_eq!(error.code(), "installer.symlink_target");
    assert_absent(&outside.join("UTF8Ext"));
    assert_absent(&game.join(MANAGER_REL));
}

/// Directory symlinks need extra privileges on Windows; junctions are used
/// as an unprivileged fallback.
fn try_symlink_dir(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    {
        if std::os::windows::fs::symlink_dir(target, link).is_ok() {
            return true;
        }
        std::process::Command::new("cmd")
            .arg("/C")
            .arg("mklink")
            .arg("/J")
            .arg(link.display().to_string().replace('/', "\\"))
            .arg(target.display().to_string().replace('/', "\\"))
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map(|status| status.success())
            .unwrap_or(false)
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

// -----------------------------------------------------------------------
// CP4c fixtures: a synthetic original EXE and a synthetic RExtCore package
// (spec §8 / §9.4). Expected hashes are computed with independent SHA-256
// and a §8.3 encoder written from the spec text — never derived from the
// identify / fingerprint code under test.
// -----------------------------------------------------------------------

const CORE_DLL: &[u8] = b"MZ\x90\x00 synthetic RExtCore payload";
const CORE_DLL_V2: &[u8] = b"MZ\x90\x00 synthetic RExtCore payload v2";
const CORE_CONFIG: &[u8] = b"# RExtCore config\nkey: default\n";
const GAME_VERSION_LABEL: &str = "1.98.1";
/// Safe-to-patch area inside the fixture `.text` (raw 0x200..0x400).
const PATCH_FOA_FIRST: u64 = 0x280;
const PATCH_FOA_SECOND: u64 = 0x300;
/// `.rsrc` raw range of the fixture; the version write may relocate it.
const RSRC_RAW_START: usize = 0x800;
const RSRC_RAW_END: usize = 0xC00;

fn patch_writes_a() -> Vec<(u64, Vec<u8>)> {
    vec![
        (PATCH_FOA_FIRST, vec![0xDE, 0xAD, 0xBE, 0xEF]),
        (PATCH_FOA_SECOND, vec![0x11, 0x22, 0x33, 0x44, 0x55]),
    ]
}

fn patch_writes_b() -> Vec<(u64, Vec<u8>)> {
    vec![
        (PATCH_FOA_FIRST, vec![0x01, 0x02, 0x03, 0x04]),
        (PATCH_FOA_SECOND, vec![0xA5; 8]),
    ]
}

/// Three section synthetic PE (`.text`, `.rsrc`, `.reloc`).
fn original_exe_sections() -> Vec<TestSection> {
    let mut rsrc = resource_blob(0x2000, &icon_resources());
    assert!(rsrc.len() <= 0x400);
    rsrc.resize(0x400, 0);
    vec![
        TestSection {
            name: ".text",
            virtual_address: 0x1000,
            virtual_size: 0x200,
            raw_address: 0x200,
            raw_size: 0x200,
            data: vec![0x90; 0x200],
        },
        TestSection {
            name: ".rsrc",
            virtual_address: 0x2000,
            virtual_size: 0x400,
            raw_address: RSRC_RAW_START as u32,
            raw_size: 0x400,
            data: rsrc,
        },
        TestSection {
            name: ".reloc",
            virtual_address: 0x3000,
            virtual_size: 0x100,
            raw_address: 0x600,
            raw_size: 0x200,
            data: reloc_section_bytes(),
        },
    ]
}

fn patch_u32(target: &mut [u8], offset: usize, value: u32) {
    target[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// The synthetic pristine `rwr_game.exe`.
fn original_exe() -> Vec<u8> {
    let mut bytes = build_pe(&original_exe_sections(), false);
    // `build_pe` leaves the alignment fields zero; the §8.4 writer needs
    // them on the relocation path.
    patch_u32(&mut bytes, 0x58 + 32, 0x1000); // SectionAlignment
    patch_u32(&mut bytes, 0x58 + 36, 0x200); // FileAlignment
    patch_u32(&mut bytes, 0x58 + 56, 0x3fff); // SizeOfImage
    bytes
}

/// §8.3 fingerprint encoded straight from the spec text over the
/// non-`.rsrc` fixture sections.
fn reference_fingerprint(sections: &[TestSection]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"RWR-PATCHED-SECTIONS-v1\0");
    for section in sections {
        if section.name == ".rsrc" {
            continue;
        }
        let name = section.name.as_bytes();
        hasher.update((name.len() as u32).to_le_bytes());
        hasher.update(name);
        hasher.update(section.virtual_address.to_le_bytes());
        hasher.update(section.virtual_size.to_le_bytes());
        hasher.update(section.raw_address.to_le_bytes());
        hasher.update(section.raw_size.to_le_bytes());
        hasher.update(&section.data);
    }
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Fixture sections with `writes` applied (the expected post-patch state).
fn patched_sections(writes: &[(u64, Vec<u8>)]) -> Vec<TestSection> {
    let mut sections = original_exe_sections();
    let raw_address = sections[0].raw_address as usize;
    for (foa, bytes) in writes {
        let start = *foa as usize - raw_address;
        sections[0].data[start..start + bytes.len()].copy_from_slice(bytes);
    }
    sections
}

fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) {
    let file = fs::File::create(path).expect("create package");
    let mut zip = zip::ZipWriter::new(file);
    let options =
        zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for (name, bytes) in entries {
        zip.start_file(name.as_str(), options).expect("zip entry");
        zip.write_all(bytes).expect("write zip entry");
    }
    zip.finish().expect("finish zip");
}

/// One `patchInfo.replacements` entry for `exe` (spec §8.2).
fn replacement_yaml(exe: &str, writes: &[(u64, Vec<u8>)]) -> String {
    let mut yaml = format!("    {exe}:\n      patchedSectionFingerprint: null\n      writes:\n");
    for (foa, bytes) in writes {
        yaml.push_str(&format!(
            "      - foa: {foa}\n        bytes: {}\n",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ));
    }
    yaml
}

/// Synthetic `kind: core` package targeting the fixture EXE.
fn core_package(
    sandbox: &Path,
    label: &str,
    original_sha: &str,
    writes: &[(u64, Vec<u8>)],
) -> PathBuf {
    core_package_ex(
        sandbox,
        label,
        &CoreManifestSpec::core(original_sha, replacement_yaml("rwr_game.exe", writes)),
    )
}

/// Knobs of the synthetic `kind: core` package (spec §6.3).
struct CoreManifestSpec {
    name: String,
    entry_dll: String,
    version: String,
    compat: String,
    original_sha: String,
    /// Raw body under `patchInfo.replacements`.
    replacements_yaml: String,
    /// Declared `patchedSectionFingerprint` of the `rwr_game.exe` entry.
    prefill_fingerprint: String,
    /// `originalInfo.rwr_game.exe.gameVersionLabel`.
    game_version_label: String,
    /// Core payload DLL bytes.
    dll: Vec<u8>,
    /// Core native configuration bytes.
    config: Vec<u8>,
}

impl CoreManifestSpec {
    /// The RExtCore baseline the edge-case tests vary.
    fn core(original_sha: &str, replacements_yaml: String) -> Self {
        Self {
            name: "RExtCore".to_string(),
            entry_dll: "RExtCore.dll".to_string(),
            version: "1.2.2".to_string(),
            compat: "1.0.0".to_string(),
            original_sha: original_sha.to_string(),
            replacements_yaml,
            prefill_fingerprint: "null".to_string(),
            game_version_label: GAME_VERSION_LABEL.to_string(),
            dll: CORE_DLL.to_vec(),
            config: CORE_CONFIG.to_vec(),
        }
    }
}

/// Synthetic `kind: core` package with the identity / `patchInfo` knobs
/// the edge-case tests need (spec §6.3).
fn core_package_ex(sandbox: &Path, label: &str, spec: &CoreManifestSpec) -> PathBuf {
    let CoreManifestSpec {
        name,
        entry_dll,
        version,
        compat,
        original_sha,
        replacements_yaml,
        prefill_fingerprint,
        game_version_label,
        dll,
        config,
    } = spec;
    let manifest = format!(
        "schemaVersion: 1\n\
             kind: core\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: {compat}\n\
             entryDll: {entry_dll}\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {original_sha}\n\
             \x20   gameVersionLabel: {game_version_label}\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             {replacements_yaml}\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{entry_dll}\n\
             \x20   target: RExtPlugins/RExtCore/{entry_dll}\n\
             \x20   sha256: {}\n\
             \x20 gameFiles: []\n\
             \x20 config:\n\
             \x20 - path: payload/config/rextcore_config.yaml\n\
             \x20   target: RExtPlugins/Configs/{name}/rextcore_config.yaml\n\
             \x20   sha256: {}\n",
        sha_hex(dll),
        sha_hex(config),
    );
    let manifest = manifest.replace(
        "patchedSectionFingerprint: null",
        &format!("patchedSectionFingerprint: {prefill_fingerprint}"),
    );
    let path = sandbox.join(format!("RExtCore-{label}.rextpkg"));
    write_zip(
        &path,
        &[
            ("manifest.yaml".to_string(), manifest.into_bytes()),
            (format!("payload/plugin/{entry_dll}"), dll.clone()),
            (
                "payload/config/rextcore_config.yaml".to_string(),
                config.clone(),
            ),
        ],
    );
    path
}

/// Sandbox with a synthetic pristine `rwr_game.exe`; returns the EXE bytes
/// and its independently computed SHA-256.
fn game_with_original_exe() -> (TempDir, PathBuf, Vec<u8>, String) {
    let (dir, game) = game_sandbox();
    let exe = original_exe();
    write(&game.join(GAME_EXE_REL), &exe);
    let original_sha = sha_hex(&exe);
    (dir, game, exe, original_sha)
}

fn install_core_package(
    game: &Path,
    sandbox: &Path,
    label: &str,
    original_sha: &str,
    writes: &[(u64, Vec<u8>)],
) -> CoreInstallReport {
    let package = core_package(sandbox, label, original_sha, writes);
    install_rext_core(game, &package).expect("install RExtCore")
}

/// Byte-exact patch assertion: every write lands verbatim and no byte
/// outside a write changes — except the documented §8.4 version-write
/// surface (resource data directory, `.rsrc` section row and raw range),
/// which `add_version_resource` is allowed to update.
fn assert_patched_exe(exe: &[u8], original: &[u8], writes: &[(u64, Vec<u8>)]) {
    for (foa, bytes) in writes {
        let start = *foa as usize;
        assert_eq!(
            &exe[start..start + bytes.len()],
            bytes.as_slice(),
            "patch write at {foa:#x}"
        );
    }
    // Section table row of `.rsrc` (2nd row) and the resource data
    // directory of the optional header.
    const OPTIONAL_START: usize = 0x58;
    const RSRC_ROW_START: usize = OPTIONAL_START + 224 + 40;
    let resource_directory = OPTIONAL_START + 96 + 2 * 8;
    for (index, (before, after)) in original.iter().zip(exe).enumerate() {
        let version_write_surface = (RSRC_RAW_START..RSRC_RAW_END).contains(&index)
            || (resource_directory..resource_directory + 8).contains(&index)
            || (RSRC_ROW_START..RSRC_ROW_START + 40).contains(&index)
            || (OPTIONAL_START + 56..OPTIONAL_START + 60).contains(&index);
        if version_write_surface {
            continue;
        }
        let in_write = writes.iter().any(|(foa, bytes)| {
            (index as u64) >= *foa && (index as u64) < *foa + bytes.len() as u64
        });
        if in_write {
            continue;
        }
        assert_eq!(
            before, after,
            "byte {index:#x} outside a write must not change"
        );
    }
}

fn installed_core_manifest(game: &Path) -> Manifest {
    let bytes = fs::read(game.join(format!("{CORE_REL}/manifest.yaml"))).expect("manifest");
    parse_manifest_bytes(&bytes).expect("parse installed manifest")
}

fn backfilled_fingerprint(manifest: &Manifest) -> Option<String> {
    manifest
        .patch_info
        .as_ref()?
        .replacements
        .iter()
        .find(|(exe, _)| exe == GAME_EXE_REL)?
        .1
        .patched_section_fingerprint
        .map(|fingerprint| fingerprint.to_string())
}

/// Shipped-test-tree shape (RExt plugin test package 2.0.0): the EXE
/// digest differs from the declared `originalExeSha256`, but its §8.3
/// fingerprint equals the declared `patchedSectionFingerprint`. The whole
/// core lifecycle must work on that fingerprint basis.
#[test]
fn rext_core_lifecycle_accepts_declared_fingerprint_with_foreign_digest() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    // Writes inside the excluded `.rsrc` raw data (the fingerprint skips
    // that section entirely): like the real sample patch table, these
    // writes preserve the fingerprint, so the declared
    // `patchedSectionFingerprint` is valid for pristine and patched
    // alike.
    let fixture = PeImage::parse(&original).expect("parse fixture exe");
    let rsrc = fixture
        .sections()
        .iter()
        .find(|section| section.name == EXCLUDED_SECTION)
        .expect("fixture .rsrc");
    let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
    let writes = vec![(mid as u64, b"RE".to_vec())];
    let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
    assert_eq!(
        section_fingerprint(&apply_patch(&original, &writes).expect("apply fixture patch"))
            .expect("patched fingerprint"),
        declared_fingerprint,
        "fixture writes must preserve the fingerprint"
    );
    let spec = CoreManifestSpec {
        prefill_fingerprint: declared_fingerprint.to_string(),
        ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
    };
    let package = core_package_ex(dir.path(), "fp", &spec);

    let report = install_rext_core(&game, &package).expect("fingerprint-basis install");
    assert_eq!(report.status, CoreStatus::Active);
    // The backup keeps the actual build, not the declared digest.
    assert_eq!(
        sha_hex(&fs::read(&report.original_backup).expect("backup")),
        original_sha
    );
    // The written tags carry the declared original digest.
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("patched exe");
    let tags = PeImage::parse(&exe)
        .expect("parse patched exe")
        .read_version_info()
        .expect("tags");
    assert_eq!(tags.original_sha256.as_deref(), Some(SHA_EXE_OTHER));

    // Disable needs no enabled plugins (none exist here) and restores the
    // actual build despite the digest mismatch.
    disable_rext_core(&game).expect("disable");
    let restored = fs::read(game.join(GAME_EXE_REL)).expect("restored exe");
    assert_eq!(sha_hex(&restored), original_sha);

    // Re-enable patches from the fingerprint-verified backup.
    let enabled = enable_rext_core(&game).expect("enable");
    assert!(enabled.changed);

    // Uninstall restores the shipped build again and keeps the backup.
    let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
    assert!(uninstalled.exe_restored);
    assert_eq!(
        uninstalled.exe_sha256.to_string(),
        original_sha,
        "restored EXE is the shipped build"
    );
    assert!(game.join(ORIGINAL_EXE_BACKUP_REL).exists(), "backup kept");
}

/// Full toolbox lifecycle over the shipped tree of the RExt plugin test
/// package 2.0.0 (`REXT_SAMPLE_ZIP` = the 261212 zip): core install on
/// the fingerprint basis, scan status, sub-plugin disable, core
/// disable/enable and uninstall, with the shipped EXE round-tripping
/// byte-exactly.
#[test]
#[ignore = "requires REXT_SAMPLE_ZIP pointing at the RExt 2.0.0 test package zip"]
fn rext_sample_shipped_tree_core_lifecycle() {
    let Some(raw) = std::env::var_os("REXT_SAMPLE_ZIP") else {
        eprintln!("REXT_SAMPLE_ZIP not set; shipped-tree lifecycle skipped");
        return;
    };
    let bytes = fs::read(&raw).expect("read test package zip");
    let mut archive =
        zip::ZipArchive::new(std::io::Cursor::new(bytes)).expect("open test package zip");
    let (dir, game) = game_sandbox();
    let mut core_package_path = None;
    for index in 0..archive.len() {
        let mut file = archive.by_index(index).expect("zip entry");
        let name = file.name().expect("utf-8 zip entry name").into_owned();
        let shipped = name == "installed/rwr_game.exe"
            || name.starts_with("installed/RExtPlugins/")
            || name == "RExtCore-2.0.0.rextpkg"
            || name == "RExtCore-1.2.2.rextpkg";
        if !shipped || name.ends_with('/') {
            continue;
        }
        let mut contents = Vec::new();
        file.read_to_end(&mut contents).expect("read entry");
        drop(file);
        if name.starts_with("RExtCore-") && name.ends_with(".rextpkg") {
            let path = dir.path().join(&name);
            write(&path, &contents);
            core_package_path = Some(path);
        } else {
            let rel = name.strip_prefix("installed/").expect("installed prefix");
            write(&game.join(rel), &contents);
        }
    }
    let Some(core_package) = core_package_path else {
        eprintln!("no RExtCore package in zip; shipped-tree lifecycle skipped");
        return;
    };
    let shipped_sha = sha_hex(&fs::read(game.join(GAME_EXE_REL)).expect("shipped exe"));

    // Core install on the fingerprint basis: the shipped EXE has no
    // VERSIONINFO and its digest differs from the declared original.
    let report = install_rext_core(&game, &core_package).expect("core install");
    assert_eq!(report.status, CoreStatus::Active);
    assert_eq!(
        sha_hex(&fs::read(&report.original_backup).expect("backup")),
        shipped_sha,
        "backup keeps the shipped build"
    );
    assert_eq!(
        backfilled_fingerprint(&installed_core_manifest(&game)).as_deref(),
        Some(report.section_fingerprint.to_string()).as_deref()
    );

    // Scan: core Active; the three shipped sub-plugins enabled.
    let view = read_installed_view(&game).expect("scan");
    let core_view = view.core.as_ref().expect("core view");
    assert_eq!(core_view.status, CoreStatus::Active);
    assert_eq!(view.enabled.len(), 3, "shipped plugins.yaml enabled list");

    // The disable cascades the enabled sub-plugins, dependents first.
    disable_rext_core(&game).expect("core disable");
    assert!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
            .expect("plugins.yaml")
            .is_empty(),
        "the core disable cascades every enabled sub-plugin"
    );
    assert_eq!(
        sha_hex(&fs::read(game.join(GAME_EXE_REL)).expect("restored exe")),
        shipped_sha,
        "disable restores the shipped build byte-exactly"
    );
    enable_rext_core(&game).expect("core enable");

    let uninstalled = uninstall_rext_core(&game, false).expect("core uninstall");
    assert!(uninstalled.exe_restored);
    assert_eq!(uninstalled.exe_sha256.to_string(), shipped_sha);
    assert!(game.join(ORIGINAL_EXE_BACKUP_REL).exists(), "backup kept");
}

// TC-IC-001 / TC-IC-003 / TC-IC-004 / TC-TX-002
#[test]
fn rext_core_install_patches_exe_writes_tags_and_backfills_manifest() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let writes = patch_writes_a();
    let report = install_core_package(&game, dir.path(), "a", &original_sha, &writes);

    // TC-IC-001: byte-exact patch, nothing else touched.
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("read patched exe");
    assert_patched_exe(&exe, &original, &writes);
    assert_ne!(exe, original);

    // TC-IC-003: identify == Managed and the four tags read back.
    let tags = PeImage::parse(&exe)
        .expect("parse patched exe")
        .read_version_info()
        .expect("read tags");
    assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
    let fingerprint = tags.section_fingerprint.clone().expect("fingerprint tag");
    assert_eq!(report.section_fingerprint.to_string(), fingerprint);
    assert_eq!(tags.game_version.as_deref(), Some(GAME_VERSION_LABEL));
    let timestamp = tags.patched_timestamp.as_deref().expect("timestamp tag");
    assert_eq!(timestamp.len(), 20, "ISO8601 shape: {timestamp}");
    assert!(timestamp.ends_with('Z'), "ISO8601 UTC: {timestamp}");
    let original_hash = Sha256Hex::parse(&original_sha).expect("original hash");
    assert_eq!(
        identify_exe(&exe, &[original_hash]).expect("identify"),
        ExeIdentity::Managed(tags)
    );

    // TC-IC-004: backfilled manifest fingerprint == recomputed fingerprint.
    let expected_fingerprint = reference_fingerprint(&patched_sections(&writes));
    assert_eq!(fingerprint, expected_fingerprint);
    assert_eq!(
        backfilled_fingerprint(&installed_core_manifest(&game)),
        Some(fingerprint)
    );

    // §8.5 step 3: pristine backup exists and hashes to originalExeSha256.
    let backup = fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("original backup");
    assert_eq!(backup, original);
    assert_eq!(sha_hex(&backup), original_sha);

    // §5.1: ogre_init.cfg is byte exact (54 bytes, CRLF).
    assert_eq!(OGRE_INIT_CFG_CONTENT.len(), 54);
    assert_eq!(
        OGRE_INIT_CFG_CONTENT,
        b"PluginFolder=.\\RExtPlugins\\RExtCore\r\nPlugin=RExtCore\r\n"
    );
    assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);

    // §9.4 step 12: empty plugins.yaml on first install.
    assert!(game.join(PLUGINS_YAML_REL).is_file());
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        Vec::<String>::new()
    );
    assert!(report.plugins_yaml_created);

    // §9.4 steps 8-10: core DLL, config, Logs.
    assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL);
    assert_file(
        &game.join("RExtPlugins/Configs/RExtCore/rextcore_config.yaml"),
        CORE_CONFIG,
    );
    assert!(game.join("RExtPlugins/Logs/RExtCore").is_dir());
    assert_eq!(report.status, CoreStatus::Active);

    // TC-TX-002: staging is cleaned up and no journal is left in flight —
    // committed journals are deliberately kept as evidence (spec §9.3).
    assert_eq!(staging_entries(&game), 0);
    let journals = journal_entries(&game);
    assert!(
        journals
            .iter()
            .all(|journal| journal.status == JournalStatus::Committed),
        "no journal may stay prepared after a successful install: {journals:?}"
    );
}

// TC-DC-001 / TC-DC-003 / TC-EC-001 / TC-UC-001 / TC-UC-003
#[test]
fn rext_core_disable_enable_uninstall_round_trip() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    // A disabled sub-plugin must survive the core uninstall (spec §9.7).
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    let writes = patch_writes_a();
    let install = install_core_package(&game, dir.path(), "a", &original_sha, &writes);

    // TC-DC-001: disable restores the pristine EXE byte for byte.
    let disabled = disable_rext_core(&game).expect("disable");
    assert!(disabled.changed);
    assert_eq!(disabled.status, CoreStatus::Disabled);
    assert_file(&game.join(GAME_EXE_REL), &original);
    // Core files and plugins.yaml are kept (spec §9.5 step 3).
    assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL);
    assert!(game.join(PLUGINS_YAML_REL).is_file());

    // TC-EC-001 / TC-DC-003: enable re-patches; disable restores again.
    let enabled = enable_rext_core(&game).expect("enable");
    assert!(enabled.changed);
    assert_eq!(enabled.status, CoreStatus::Active);
    assert_eq!(enabled.section_fingerprint, install.section_fingerprint);
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("read re-patched exe");
    assert_patched_exe(&exe, &original, &writes);
    let tags = PeImage::parse(&exe)
        .expect("parse re-patched exe")
        .read_version_info()
        .expect("read tags");
    assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
    assert_eq!(
        tags.section_fingerprint,
        Some(install.section_fingerprint.to_string())
    );
    // The manifest backfill stays correct after the re-patch.
    assert_eq!(
        backfilled_fingerprint(&installed_core_manifest(&game)),
        Some(install.section_fingerprint.to_string())
    );

    let disabled_again = disable_rext_core(&game).expect("disable again");
    assert!(disabled_again.changed);
    assert_file(&game.join(GAME_EXE_REL), &original);

    // TC-UC-001 / TC-UC-003: uninstall with an empty enabled list.
    let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
    assert!(!uninstalled.exe_restored, "EXE was already pristine");
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_absent(&game.join(CORE_REL));
    assert_absent(&game.join(OGRE_INIT_CFG_REL));
    assert_absent(&game.join(PLUGINS_YAML_REL));
    // Disabled sub-plugin directories are retained.
    assert!(plugin_dir(&game, "Alpha").is_dir());
    assert_file(&plugin_dir(&game, "Alpha").join("Alpha.dll"), b"MZ");
    // Configs and Logs are kept by default (spec §9.7 step 4).
    assert_file(
        &game.join("RExtPlugins/Configs/RExtCore/rextcore_config.yaml"),
        CORE_CONFIG,
    );
    assert!(game.join("RExtPlugins/Logs/RExtCore").is_dir());
    // The pristine backup survives for a future reinstall.
    assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
    assert_eq!(
        sha_hex(&fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).unwrap()),
        original_sha
    );
    let view = read_installed_view(&game).expect("view");
    assert!(view.core.is_none());
}

// TC-UC-004 (plus the managed-EXE restore of §9.7 step 2)
#[test]
fn rext_core_uninstall_remove_config_deletes_user_files() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let writes = patch_writes_a();
    install_core_package(&game, dir.path(), "a", &original_sha, &writes);

    // Uninstall while managed: the pristine EXE comes back (spec §9.7 step 2).
    let report = uninstall_rext_core(&game, true).expect("uninstall with remove_config");
    assert!(report.exe_restored);
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_absent(&game.join("RExtPlugins/Configs/RExtCore"));
    assert_absent(&game.join("RExtPlugins/Logs/RExtCore"));
    assert_absent(&game.join("RExtPlugins/.rext-manager/defaults/RExtCore"));
    assert!(report.removed_config_dir.is_some());
    assert!(report.removed_logs_dir.is_some());
    assert!(report.removed_defaults_dir.is_some());
    assert!(report.retained_config_dir.is_none());
    assert!(report.retained_logs_dir.is_none());
}

// TC-IC-002: reinstall over a managed EXE with new writes.
#[test]
fn rext_core_reinstall_over_managed_exe_uses_backup_baseline() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()]).expect("plugins.yaml");

    let first = install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    assert!(
        !first.plugins_yaml_created,
        "an existing plugins.yaml must be preserved"
    );

    let writes_b = patch_writes_b();
    // Whole-directory replacement: a stale file and a corrupted loader
    // config inside the core dir must both be gone/rewritten (spec §9.4
    // step 13 / §5.1).
    write(
        &game.join(CORE_REL).join("stale.dll"),
        b"stale private file",
    );
    write(&game.join(OGRE_INIT_CFG_REL), b"stale ogre config");
    let second = install_core_package(&game, dir.path(), "b", &original_sha, &writes_b);

    // The new writes win; the old ones are gone.
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("read reinstalled exe");
    assert_patched_exe(&exe, &original, &writes_b);
    assert_ne!(
        &exe[PATCH_FOA_FIRST as usize..PATCH_FOA_FIRST as usize + 4],
        &[0xDE, 0xAD, 0xBE, 0xEF]
    );
    // Fresh tags and a fresh fingerprint, both consistent.
    let tags = PeImage::parse(&exe)
        .expect("parse exe")
        .read_version_info()
        .expect("read tags");
    assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
    assert_ne!(second.section_fingerprint, first.section_fingerprint);
    assert_eq!(
        tags.section_fingerprint,
        Some(second.section_fingerprint.to_string())
    );
    assert_eq!(
        backfilled_fingerprint(&installed_core_manifest(&game)),
        Some(second.section_fingerprint.to_string())
    );
    // The core directory is a new file set and ogre_init.cfg is rewritten.
    assert_absent(&game.join(CORE_REL).join("stale.dll"));
    assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);
    // The pristine backup stays the pre-RExt original: not overwritten,
    // not duplicated.
    assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
    let originals: Vec<PathBuf> = fs::read_dir(game.join(MANAGER_REL).join("backups/original"))
        .expect("originals dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .collect();
    assert_eq!(originals.len(), 1, "exactly one pristine backup");
    // The enabled list survives the reinstall (spec §9.4 step 12).
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["Alpha".to_string()]
    );
}

// TC-IC-005: unknown modification blocks the install (spec §8.5).
#[test]
fn rext_core_install_rejects_unknown_exe() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    // A valid PE without tags whose hash matches no known original.
    let mut unknown = original_exe();
    unknown[0x250] ^= 0xFF;
    write(&game.join(GAME_EXE_REL), &unknown);

    let package = core_package(dir.path(), "a", &original_sha, &patch_writes_a());
    let error = install_rext_core(&game, &package).expect_err("unknown EXE");
    assert_eq!(error.code(), "installer.exe_unknown");
    assert_eq!(error.spec_ref(), "§8.5");
    assert_file(&game.join(GAME_EXE_REL), &unknown);
    assert_absent(&game.join(MANAGER_REL));
    assert_absent(&game.join(CORE_REL));
}

// TC-IC-006: managed EXE with a mismatched pristine backup (spec §8.5 step 4).
#[test]
fn rext_core_install_rejects_managed_exe_with_mismatched_backup() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");
    write(&game.join(ORIGINAL_EXE_BACKUP_REL), b"not the original");

    let package = core_package(dir.path(), "b", &original_sha, &patch_writes_b());
    let error = install_rext_core(&game, &package).expect_err("backup mismatch");
    assert_eq!(error.code(), "installer.original_backup_mismatch");
    assert_eq!(error.spec_ref(), "§8.5");
    // The managed EXE is untouched.
    assert_file(&game.join(GAME_EXE_REL), &managed_before);
}

// TC-EC-003 / TC-EC-004 (and the uninstall of a missing backup).
#[test]
fn rext_core_lifecycle_rejects_missing_original_backup() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
    let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");

    // Enable on the already active EXE is a no-op: the backup is never
    // consulted, so a missing one cannot fail it (spec §9.5).
    let report = enable_rext_core(&game).expect("enable no-op on active EXE");
    assert!(!report.changed);

    for (label, attempt) in [
        ("disable", disable_rext_core(&game).map(|_| ())),
        ("uninstall", uninstall_rext_core(&game, false).map(|_| ())),
    ] {
        let error = attempt.expect_err(&format!("{label} must reject a missing backup"));
        assert_eq!(error.code(), "installer.original_backup_missing", "{label}");
        assert_eq!(error.spec_ref(), "§8.5", "{label}");
    }
    // Nothing was written without the verified backup.
    assert_file(&game.join(GAME_EXE_REL), &managed_before);
    assert!(game.join(CORE_REL).is_dir());
}

/// Disabling must comment the `Plugin=RExtCore` line in the game-root
/// `ogre_init.cfg` — the pristine executable reads that file
/// independently of the patch, so a surviving line keeps loading the
/// core after a disable (spec §9.5).
#[test]
fn rext_disable_comments_external_core_load_line() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let root_ogre = game.join("ogre_init.cfg");
    write(
        &root_ogre,
        b"PluginFolder=.\\plugins\r\nPlugin=RExtCore\r\nPlugin=OtherMod\r\n",
    );

    let report = disable_rext_core(&game).expect("disable");
    assert!(report.changed);
    assert_file(
        &root_ogre,
        b"PluginFolder=.\\plugins\r\n# Plugin=RExtCore\r\nPlugin=OtherMod\r\n",
    );

    // Uninstall clears the same line (§9.7). The EXE already is the
    // pristine original after the disable, so uninstall needs no restore.
    let uninstalled = uninstall_rext_core(&game, false).expect("uninstall");
    assert!(!uninstalled.exe_restored);
    assert!(
        !fs::read_to_string(&root_ogre)
            .expect("root ogre")
            .lines()
            .any(|line| line.trim().eq_ignore_ascii_case("Plugin=RExtCore")),
        "uninstall must leave the line commented"
    );
}

/// A no-op disable (pristine EXE, no backup — shipped-tree shape) must
/// still clear the external load line: the user-visible state stays
/// `changed = false` while the load source is removed.
#[test]
fn rext_disable_noop_still_comments_external_core_load_line() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    // Shipped-tree shape: pristine EXE, no backup, external line present.
    write(&game.join(GAME_EXE_REL), &original);
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
    let root_ogre = game.join("ogre_init.cfg");
    write(&root_ogre, b"Plugin=RExtCore\r\n");

    let report = disable_rext_core(&game).expect("no-op disable");
    assert!(!report.changed, "the EXE already is in the disabled state");
    assert!(report.txid.is_some(), "the ogre edit runs in a transaction");
    assert_file(&root_ogre, b"# Plugin=RExtCore\r\n");

    // A second disable is a full no-op (no line left to comment).
    let again = disable_rext_core(&game).expect("second disable");
    assert!(!again.changed);
    assert!(again.txid.is_none());
}

/// Shipped-tree shape without any backup: enabling must patch the
/// pristine declared build in place and backfill the missing backup
/// (spec §9.5 step 2, fingerprint-basis form) instead of failing with
/// `installer.original_backup_missing`.
#[test]
fn rext_core_enable_backfills_backup_on_pristine_declared_build() {
    let (dir, game, original, _original_sha) = game_with_original_exe();
    let fixture = PeImage::parse(&original).expect("parse fixture exe");
    let rsrc = fixture
        .sections()
        .iter()
        .find(|section| section.name == EXCLUDED_SECTION)
        .expect("fixture .rsrc");
    let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
    let writes = vec![(mid as u64, b"RE".to_vec())];
    let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
    let spec = CoreManifestSpec {
        prefill_fingerprint: declared_fingerprint.to_string(),
        ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
    };
    let package = core_package_ex(dir.path(), "fp", &spec);
    install_rext_core(&game, &package).expect("fingerprint-basis install");
    // Revert to the exact shipped-tree shape: pristine EXE, no backup.
    write(&game.join(GAME_EXE_REL), &original);
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

    let report = enable_rext_core(&game).expect("enable without a backup");
    assert!(report.changed, "the pristine EXE must be patched");
    assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.core.map(|core| core.status),
        Some(CoreStatus::Active),
        "the core must read back as active"
    );
}

/// Disabling a pristine declared build needs no backup at all: the EXE
/// already is in the disabled state, so the toggle is a no-op instead of
/// failing with `installer.original_backup_missing`.
#[test]
fn rext_core_disable_noop_on_pristine_declared_build_without_backup() {
    let (dir, game, original, _original_sha) = game_with_original_exe();
    let fixture = PeImage::parse(&original).expect("parse fixture exe");
    let rsrc = fixture
        .sections()
        .iter()
        .find(|section| section.name == EXCLUDED_SECTION)
        .expect("fixture .rsrc");
    let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
    let writes = vec![(mid as u64, b"RE".to_vec())];
    let declared_fingerprint = section_fingerprint(&original).expect("fixture fingerprint");
    let spec = CoreManifestSpec {
        prefill_fingerprint: declared_fingerprint.to_string(),
        ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
    };
    let package = core_package_ex(dir.path(), "fp", &spec);
    install_rext_core(&game, &package).expect("fingerprint-basis install");
    write(&game.join(GAME_EXE_REL), &original);
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");
    let pristine_before = fs::read(game.join(GAME_EXE_REL)).expect("pristine exe");

    let report = disable_rext_core(&game).expect("disable without a backup");
    assert!(!report.changed, "the EXE already is in the disabled state");
    assert_file(&game.join(GAME_EXE_REL), &pristine_before);
    assert!(
        !game.join(ORIGINAL_EXE_BACKUP_REL).exists(),
        "a no-op disable must not create a backup"
    );
}

// TC-DC-002 / TC-UC-002: core uninstall still requires disabled
// sub-plugins; core disable cascades them instead of erroring.
#[test]
fn rext_core_disable_cascades_subplugins_and_uninstall_still_requires_disabled() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()]).expect("plugins.yaml");
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let managed_before = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");

    // TC-UC-002: uninstall still refuses while a sub-plugin is enabled.
    let error = uninstall_rext_core(&game, true).expect_err("enabled sub-plugin blocks uninstall");
    assert_eq!(error.code(), "installer.core_uninstall_has_plugins");
    assert_eq!(error.spec_ref(), "§9.7");
    assert_file(&game.join(GAME_EXE_REL), &managed_before);
    assert!(game.join(CORE_REL).is_dir());

    // TC-DC-002: one disable action cascades the sub-plugins and the core.
    let report = disable_rext_core(&game).expect("disable cascades");
    assert_eq!(report.status, CoreStatus::Disabled);
    assert!(report.changed);
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("Alpha").expect("Alpha").status,
        PluginStatus::Installed,
        "the sub-plugin is disabled but kept"
    );
    assert_ne!(
        fs::read(game.join(GAME_EXE_REL)).expect("restored exe"),
        managed_before,
        "the core disable still restores the pristine EXE"
    );
}

// TC-DC-003: the cascade disables dependents before their dependencies, so
// disabling a dependency never stops at `installer.required_by_enabled`.
#[test]
fn rext_core_disable_cascades_dependency_chain() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_fixture_plugin(&game, "Base", "1.0.0", &[]);
    install_fixture_plugin(
        &game,
        "Top",
        "1.0.0",
        &[("Base".to_string(), ">=1.0.0".to_string())],
    );
    write_plugins_yaml(
        &game.join(PLUGINS_YAML_REL),
        &["Base".to_string(), "Top".to_string()],
    )
    .expect("plugins.yaml");
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

    let report = disable_rext_core(&game).expect("disable cascades the chain");
    assert_eq!(report.status, CoreStatus::Disabled);
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
    let view = read_installed_view(&game).expect("view");
    for name in ["Base", "Top"] {
        assert_eq!(
            view.plugin(name).expect(name).status,
            PluginStatus::Installed,
            "{name} must be disabled but kept"
        );
    }
}

// TC-DC-004 (CP-A-18): a second disable is a no-op even though the first
// one disabled sub-plugins on its way.
#[test]
fn rext_core_disable_is_idempotent_after_plugin_cascade() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()]).expect("plugins.yaml");
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

    let first = disable_rext_core(&game).expect("first disable");
    assert!(first.changed);

    let second = disable_rext_core(&game).expect("second disable");
    assert!(!second.changed, "the core already is in the disabled state");
    assert!(read_plugins_yaml(&game.join(PLUGINS_YAML_REL))
        .expect("plugins.yaml")
        .is_empty());
    let view = read_installed_view(&game).expect("view");
    assert_eq!(
        view.plugin("Alpha").expect("Alpha").status,
        PluginStatus::Installed
    );
    assert_eq!(
        view.core.map(|core| core.status),
        Some(CoreStatus::Disabled)
    );
}

// TC-EC-002: incomplete core files block enable/disable (spec §9.1).
#[test]
fn rext_core_lifecycle_rejects_incomplete_core() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    fs::remove_file(game.join(format!("{CORE_REL}/RExtCore.dll"))).expect("remove entry dll");

    for (label, attempt) in [
        ("enable", enable_rext_core(&game).map(|_| ())),
        ("disable", disable_rext_core(&game).map(|_| ())),
    ] {
        let error = attempt.expect_err(&format!("{label} must reject an incomplete core"));
        assert_eq!(error.code(), "installer.core_unavailable", "{label}");
    }

    // A core directory without any manifest is just as unusable.
    fs::remove_file(game.join(format!("{CORE_REL}/manifest.yaml"))).expect("remove manifest");
    let error = enable_rext_core(&game).expect_err("manifest missing");
    assert_eq!(error.code(), "installer.core_unavailable");
    let InstallerError::CoreUnavailable { reasons, .. } = &error else {
        panic!("unexpected error {error:?}");
    };
    assert!(reasons
        .iter()
        .any(|reason| matches!(reason, BrokenReason::ManifestMissing)));
}

// TC-IC-009: a game EXE whose SHA does not match the manifest value is
// unknown and blocks the install (spec §8.5 step 2).
#[test]
fn rext_core_install_rejects_original_exe_sha_mismatch() {
    let (dir, game, _original, _original_sha) = game_with_original_exe();
    let claimed_sha = "1".repeat(63) + "0";

    let package = core_package(dir.path(), "a", &claimed_sha, &patch_writes_a());
    let error = install_rext_core(&game, &package).expect_err("original sha mismatch");
    assert_eq!(error.code(), "installer.exe_unknown");
    assert_eq!(error.spec_ref(), "§8.5");
    assert_absent(&game.join(CORE_REL));
}

// TC-IC-010: illegal patchInfo is rejected, not silently applied.
#[test]
fn rext_core_install_rejects_overlapping_patch_writes() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let overlapping = vec![
        (PATCH_FOA_FIRST, vec![0x01, 0x02, 0x03, 0x04]),
        (PATCH_FOA_FIRST + 2, vec![0x05, 0x06, 0x07, 0x08]),
    ];

    let package = core_package(dir.path(), "a", &original_sha, &overlapping);
    let error = install_rext_core(&game, &package).expect_err("overlapping writes");
    assert_eq!(error.code(), "patch.overlap");
    assert_eq!(error.spec_ref(), "§8.2");
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_absent(&game.join(MANAGER_REL));
}

// TC-GF-002 / TC-GF-003 / TC-GF-004: the three uninstall branches.
#[test]
fn rext_game_files_uninstall_restores_keeps_conflicts_and_records_missing() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let keep = "media/fonts/keep.ttf";
    let modified = "media/fonts/modified.ttf";
    let deleted = "media/fonts/deleted.ttf";
    let created = "media/fonts/created.ttf";
    write(&game.join(keep), USER_CONFIG);
    write(&game.join(modified), USER_CONFIG);

    let spec = PackageSpec::plugin("IMExt", "1.2.2")
        .game_file(keep, DLL)
        .game_file(modified, DLL)
        .game_file(deleted, DLL)
        .game_file(created, DLL);
    let report = install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install");
    assert_file(&game.join(keep), DLL);
    assert_file(&game.join(modified), DLL);
    // The pre-install originals are recorded (spec §9.8 step 8); targets
    // created by the install have no backup at all.
    let backup_root = game.join(MANAGER_REL).join("backups/game-files/IMExt");
    assert_file(&backup_root.join(keep), USER_CONFIG);
    assert_file(&backup_root.join(modified), USER_CONFIG);
    let backup_for = |target: &str| {
        report
            .game_files
            .iter()
            .find(|file| file.target == target)
            .unwrap_or_else(|| panic!("no install report for {target}"))
            .backup
            .clone()
    };
    assert_eq!(backup_for(keep), Some(backup_root.join(keep)));
    assert_eq!(backup_for(modified), Some(backup_root.join(modified)));
    assert_eq!(backup_for(created), None, "created targets have no backup");
    assert_eq!(backup_for(deleted), None, "created targets have no backup");

    // TC-GF-003 setup: modify one target after install.
    write(&game.join(modified), CONFIG);
    // TC-GF-004 setup: delete one target after install.
    fs::remove_file(game.join(deleted)).expect("delete game file");

    let report = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");

    // TC-GF-002: unchanged → original restored; install-created → removed.
    assert_file(&game.join(keep), USER_CONFIG);
    assert_absent(&game.join(created));
    // TC-GF-003: modified → kept in place.
    assert_file(&game.join(modified), CONFIG);
    // TC-GF-004: deleted → nothing resurrected.
    assert_absent(&game.join(deleted));

    let outcome_for = |target: &str| {
        report
            .game_files
            .iter()
            .find(|outcome| outcome.target() == target)
            .unwrap_or_else(|| panic!("no outcome for {target}"))
    };
    assert!(
        matches!(outcome_for(keep), GameFileOutcome::Restored { restored_sha256, .. }
                if restored_sha256.to_string() == sha_hex(USER_CONFIG)),
        "keep must be restored: {:?}",
        outcome_for(keep)
    );
    assert!(matches!(
        outcome_for(created),
        GameFileOutcome::Removed { .. }
    ));
    assert!(matches!(
        outcome_for(deleted),
        GameFileOutcome::Missing { .. }
    ));
    let GameFileOutcome::Conflict {
        expected_sha256,
        actual_sha256,
        ..
    } = outcome_for(modified)
    else {
        panic!("modified must conflict: {:?}", outcome_for(modified));
    };
    assert_eq!(expected_sha256.to_string(), sha_hex(DLL));
    assert_eq!(actual_sha256.to_string(), sha_hex(CONFIG));
    // Conflicts keep the recorded originals for manual recovery.
    assert!(report.game_files_backup_retained.is_some());
}

// Fix 7: a missing target (the file was deleted after install) keeps the
// recorded original too — the deleted payload can no longer be recovered
// from anywhere else.
#[test]
fn rext_game_files_missing_target_keeps_original_backup() {
    let (dir, game) = game_sandbox();
    install_core(&game, "1.2.2", "1.0.0", SHA_EXE);
    let deleted = "media/fonts/deleted.ttf";
    write(&game.join(deleted), USER_CONFIG);

    let spec = PackageSpec::plugin("IMExt", "1.2.2").game_file(deleted, DLL);
    install_subplugin(&game, &package_path(dir.path(), &spec)).expect("install");
    fs::remove_file(game.join(deleted)).expect("delete game file");

    let report = uninstall_subplugin(&game, "IMExt", false, false).expect("uninstall");
    assert!(matches!(
        report.game_files.first(),
        Some(GameFileOutcome::Missing { .. })
    ));
    assert!(
        report.game_files_backup_retained.is_some(),
        "missing keeps backup"
    );
}

// TC-TX-001: a mid-commit failure rolls everything back (spec §9.3 step 8).
#[test]
fn rext_core_install_rolls_back_on_injected_failure() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    // Fault injection in the core install's configuration write stage: the
    // native template is always replaced (spec §9.13), and the target is
    // made unwritable so the commit fails after the EXE was written.
    let defaults_target = game
        .join(MANAGER_REL)
        .join("defaults/RExtCore/1.2.2/rextcore_config.yaml");
    write(&defaults_target, b"old native template\n");
    write(&game.join(PLUGINS_YAML_REL), b"enabled: []\n");
    let plugins_before = fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml");
    make_unwritable(&defaults_target);
    let before = snapshot_payload_tree(&game);

    let package = core_package(dir.path(), "a", &original_sha, &patch_writes_a());
    let error = install_rext_core(&game, &package).expect_err("injected failure");
    restore_writable(&defaults_target);
    assert_eq!(error.code(), "installer.io", "unexpected error {error:?}");

    // No half commit: EXE, tree and plugins.yaml are exactly as before.
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "failed install must not change the payload tree"
    );
    assert_eq!(
        fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        plugins_before
    );
    assert_absent(&game.join(CORE_REL));
    assert_absent(&game.join(OGRE_INIT_CFG_REL));
    // Fix 1: the pristine EXE backup is written outside the transaction,
    // so a rollback must never delete it (spec §8.5 step 3).
    assert_file(&game.join(ORIGINAL_EXE_BACKUP_REL), &original);
    assert_eq!(
        sha_hex(&fs::read(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("original backup")),
        original_sha
    );
    assert_absent(&game.join("RExtPlugins/Logs/RExtCore"));
    assert_eq!(staging_entries(&game), 0);
    assert!(
        journal_entries(&game).is_empty(),
        "successfully rolled back journal must be removed"
    );

    // TC-TX-001 mid-evidence: the journal's EXE replacement record — the
    // pre-transaction `rwr_game.exe` kept under `backups/<txid>/` — proves
    // the failing commit rolled back an already queued EXE replacement
    // (spec §9.3 step 5).
    let exe_backup = fs::read_dir(game.join(MANAGER_REL).join("backups"))
        .expect("backups dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path().join(GAME_EXE_REL))
        .find(|path| path.is_file())
        .expect("EXE backup record of the rolled back transaction");
    assert_file(&exe_backup, &original);

    // The tree is usable afterwards: a retry succeeds.
    let report = install_core_package(&game, dir.path(), "retry", &original_sha, &patch_writes_a());
    assert_eq!(report.status, CoreStatus::Active);
    assert_file(&defaults_target, CORE_CONFIG);
}

// Edge 11a: a plugin package cannot be installed as RExtCore (spec §9.4.1).
#[test]
fn rext_core_install_rejects_plugin_package() {
    let (dir, game, _original, _original_sha) = game_with_original_exe();
    let spec = PackageSpec::plugin("IMExt", "1.2.2");
    let error =
        install_rext_core(&game, &package_path(dir.path(), &spec)).expect_err("plugin package");
    assert_eq!(error.code(), "installer.package_not_core");
    assert_eq!(error.spec_ref(), "§9.4.1");
}

// Edge 11b: a core package must identify as RExtCore (spec §9.4.1).
#[test]
fn rext_core_install_rejects_wrong_core_identity() {
    let (dir, game, _original, original_sha) = game_with_original_exe();

    let writes = replacement_yaml("rwr_game.exe", &patch_writes_a());
    let other_name = core_package_ex(
        dir.path(),
        "other-name",
        &CoreManifestSpec {
            name: "OtherCore".to_string(),
            ..CoreManifestSpec::core(&original_sha, writes.clone())
        },
    );
    let error = install_rext_core(&game, &other_name).expect_err("wrong core name");
    assert_eq!(error.code(), "installer.core_identity");
    assert_eq!(error.spec_ref(), "§9.4.1");

    let other_dll = core_package_ex(
        dir.path(),
        "other-dll",
        &CoreManifestSpec {
            entry_dll: "Other.dll".to_string(),
            ..CoreManifestSpec::core(&original_sha, writes)
        },
    );
    let error = install_rext_core(&game, &other_dll).expect_err("wrong entry dll");
    assert_eq!(error.code(), "installer.core_identity");
    assert_absent(&game.join(CORE_REL));
}

// Edge 11c: there is no game EXE to patch (spec §8.5).
#[test]
fn rext_core_install_rejects_missing_game_exe() {
    let (dir, game) = game_sandbox();
    let package = core_package(dir.path(), "a", &"0".repeat(64), &patch_writes_a());
    let error = install_rext_core(&game, &package).expect_err("missing exe");
    assert_eq!(error.code(), "installer.game_exe_missing");
    assert_eq!(error.spec_ref(), "§8.5");
}

// Edge 11d: the manifest must patch the game EXE itself (spec §9.4 step 5).
#[test]
fn rext_core_install_rejects_missing_exe_replacement() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    let package = core_package_ex(
        dir.path(),
        "no-patch",
        &CoreManifestSpec::core(
            &original_sha,
            replacement_yaml("other.exe", &patch_writes_a()),
        ),
    );
    let error = install_rext_core(&game, &package).expect_err("no exe replacement");
    assert_eq!(error.code(), "installer.core_patch_missing");
    assert_eq!(error.spec_ref(), "§9.4");
}

// Edge 11e: a declared fingerprint that contradicts the patched EXE is
// rejected before anything is written (spec §8.2 rule 6).
#[test]
fn rext_core_install_rejects_fingerprint_mismatch() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let package = core_package_ex(
        dir.path(),
        "wrong-fp",
        &CoreManifestSpec {
            prefill_fingerprint: "1".repeat(64),
            ..CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("rwr_game.exe", &patch_writes_a()),
            )
        },
    );
    let error = install_rext_core(&game, &package).expect_err("wrong fingerprint");
    assert_eq!(error.code(), "installer.fingerprint_mismatch");
    assert_eq!(error.spec_ref(), "§8.3");
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_absent(&game.join(ORIGINAL_EXE_BACKUP_REL));
}

// Edge 11f: repeat enable / disable are zero-write no-ops.
#[test]
fn rext_core_enable_disable_are_idempotent() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let exe_active = fs::read(game.join(GAME_EXE_REL)).expect("patched exe");

    let before = snapshot_payload_tree(&game);
    let journals = journal_entries(&game).len();
    let report = enable_rext_core(&game).expect("enable on active core");
    assert_eq!(report.status, CoreStatus::Active);
    assert!(!report.changed);
    assert!(report.txid.is_none());
    assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe_active));
    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "repeat enable must not write"
    );
    assert_eq!(fs::read(game.join(GAME_EXE_REL)).expect("exe"), exe_active);
    assert_eq!(staging_entries(&game), 0);
    assert_eq!(journal_entries(&game).len(), journals);

    let disabled = disable_rext_core(&game).expect("disable");
    assert_eq!(disabled.status, CoreStatus::Disabled);
    assert!(disabled.changed);
    assert_file(&game.join(GAME_EXE_REL), &original);

    let before = snapshot_payload_tree(&game);
    let journals = journal_entries(&game).len();
    let report = disable_rext_core(&game).expect("disable on original exe");
    assert_eq!(report.status, CoreStatus::Disabled);
    assert!(!report.changed);
    assert!(report.txid.is_none());
    assert_eq!(
        snapshot_payload_tree(&game),
        before,
        "repeat disable must not write"
    );
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_eq!(staging_entries(&game), 0);
    assert_eq!(journal_entries(&game).len(), journals);
}

// Edge 11g: enabling the core must not touch the EXE while an enabled
// sub-plugin requires a newer core (spec §9.5 step 4).
#[test]
fn rext_core_enable_blocks_incompatible_enabled_subplugin() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

    let manifest = installed_plugin_manifest("NeedsCore2", "1.0.0", &[])
        .replace(
            "rextcoreCompatVersion: 1.0.0",
            "rextcoreCompatVersion: 2.0.0",
        )
        .replace(SHA_EXE, &original_sha);
    let plugin_dir = game.join("RExtPlugins/SubPlugins/NeedsCore2");
    write(&plugin_dir.join("manifest.yaml"), manifest.as_bytes());
    write(&plugin_dir.join("NeedsCore2.dll"), b"MZ");
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["NeedsCore2".to_string()])
        .expect("plugins.yaml");

    let error = enable_rext_core(&game).expect_err("incompatible enabled sub-plugin");
    assert_eq!(error.code(), "compat.core_mismatch");
    assert_eq!(error.spec_ref(), "§7.3");
}

// Fix 3: uninstall with a pristine EXE needs no restore and therefore no
// backup (spec §9.7 step 2).
#[test]
fn rext_core_uninstall_pristine_exe_needs_no_backup() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    disable_rext_core(&game).expect("disable");
    assert_file(&game.join(GAME_EXE_REL), &original);
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

    let report = uninstall_rext_core(&game, false).expect("uninstall without backup");
    assert!(!report.exe_restored);
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert_absent(&game.join(CORE_REL));
    assert_absent(&game.join(OGRE_INIT_CFG_REL));
}

// Fix 6: a different core version is an update (spec §9.6), deliberately
// not implemented in this checkpoint.
#[test]
fn rext_core_install_rejects_version_update() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());

    let update = core_package_ex(
        dir.path(),
        "update",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            ..CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("rwr_game.exe", &patch_writes_b()),
            )
        },
    );
    let error = install_rext_core(&game, &update).expect_err("version update");
    assert_eq!(error.code(), "installer.unsupported_feature");
    assert_eq!(error.spec_ref(), "§9.8");
}

// -----------------------------------------------------------------
// RExtCore update (spec §9.6)
// -----------------------------------------------------------------

/// Same-baseline core update package with a new version and patch table.
fn core_update_package(
    sandbox: &Path,
    label: &str,
    version: &str,
    original_sha: &str,
    writes: &[(u64, Vec<u8>)],
) -> PathBuf {
    core_package_ex(
        sandbox,
        label,
        &CoreManifestSpec {
            version: version.to_string(),
            ..CoreManifestSpec::core(original_sha, replacement_yaml("rwr_game.exe", writes))
        },
    )
}

/// Assert an update is rejected with `code` before any managed write.
fn assert_update_rejected_without_writes(
    game: &Path,
    package: &Path,
    code: &str,
    spec_ref: &str,
) -> InstallerError {
    let before = snapshot_payload_tree(game);
    let error = update_rext_core(game, package).expect_err("update must be rejected");
    assert_eq!(error.code(), code);
    assert_eq!(error.spec_ref(), spec_ref);
    assert_eq!(
        snapshot_payload_tree(game),
        before,
        "{code} changed the game tree"
    );
    error
}

// TC-CU-001 / TC-CU-012 / TC-CU-013 / TC-CU-014 / TC-CU-015
#[test]
fn rext_core_update_active_repatchs_exe_and_replaces_core() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let install = install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    for name in ["Alpha", "Beta"] {
        install_fixture_plugin(&game, name, "1.0.0", &[]);
        // Align the fixture plugin's declared baseline with the core's
        // dynamic original digest (real installs always share it).
        let manifest = installed_plugin_manifest(name, "1.0.0", &[]).replace(
            &format!("originalExeSha256: {SHA_EXE}"),
            &format!("originalExeSha256: {original_sha}"),
        );
        write(
            &game
                .join(format!("RExtPlugins/SubPlugins/{name}"))
                .join("manifest.yaml"),
            manifest.as_bytes(),
        );
    }
    let order = vec!["Beta".to_string(), "Alpha".to_string()];
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &order).expect("plugins.yaml");
    let order_yaml_bytes =
        fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml bytes before update");
    let user_config = b"# user config\nkey: user\n";
    write(
        &config_dir(&game, "RExtCore").join("rextcore_config.yaml"),
        user_config,
    );
    write(&game.join("RExtPlugins/Logs/RExtCore/old.log"), b"old log");
    write(
        &game.join(CORE_REL).join("user_note.txt"),
        b"keep me in backup",
    );
    // A stale loader file must be rewritten for the active state.
    write(&game.join(OGRE_INIT_CFG_REL), b"stale loader\n");

    let writes = patch_writes_b();
    let package = core_package_ex(
        dir.path(),
        "b",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            dll: CORE_DLL_V2.to_vec(),
            ..CoreManifestSpec::core(&original_sha, replacement_yaml("rwr_game.exe", &writes))
        },
    );
    let report = update_rext_core(&game, &package).expect("update core");

    assert_eq!(report.from_version, install.version);
    assert_eq!(report.to_version, StrictVersion::new(1, 2, 3));
    assert_eq!(report.status, CoreStatus::Active);
    assert!(report.exe_changed);

    // The new patch is applied to the pristine build and the new tags are
    // written; nothing of the old managed build survives.
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("updated exe");
    assert_patched_exe(&exe, &original, &writes);
    assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe));
    let tags = PeImage::parse(&exe)
        .expect("parse updated exe")
        .read_version_info()
        .expect("read tags");
    assert_eq!(tags.original_sha256.as_deref(), Some(original_sha.as_str()));
    assert_eq!(
        tags.section_fingerprint,
        Some(report.section_fingerprint.to_string())
    );
    assert_eq!(tags.game_version.as_deref(), Some(GAME_VERSION_LABEL));
    assert_eq!(
        report.section_fingerprint.to_string(),
        reference_fingerprint(&patched_sections(&writes))
    );

    // New manifest version plus the backfilled patched fingerprint.
    let manifest = installed_core_manifest(&game);
    assert_eq!(manifest.version, StrictVersion::new(1, 2, 3));
    assert_eq!(
        backfilled_fingerprint(&manifest),
        Some(report.section_fingerprint.to_string())
    );
    assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL_V2);

    // §9.6 steps 10–12: canonical loader, user files and plugins.yaml.
    assert_file(&game.join(OGRE_INIT_CFG_REL), OGRE_INIT_CFG_CONTENT);
    assert_file(
        &config_dir(&game, "RExtCore").join("rextcore_config.yaml"),
        user_config,
    );
    assert_file(&game.join("RExtPlugins/Logs/RExtCore/old.log"), b"old log");
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        order
    );
    // The order preservation holds at the byte level, not just after
    // parsing (TASK acceptance: no normalization drift).
    assert_eq!(
        fs::read(game.join(PLUGINS_YAML_REL)).expect("plugins.yaml bytes"),
        order_yaml_bytes.clone()
    );
    assert_eq!(staging_entries(&game), 0);
    assert!(journal_entries(&game)
        .iter()
        .all(|journal| journal.status == JournalStatus::Committed));

    // §9.6 step 7: the whole old core directory — extra user files
    // included — is backed up below the transaction id.
    let backup_dir = report.backup_dir.clone().expect("backup dir");
    let old_manifest = parse_manifest_bytes(
        &fs::read(backup_dir.join(CORE_REL).join("manifest.yaml")).expect("backup manifest"),
    )
    .expect("parse backup manifest");
    assert_eq!(old_manifest.version, install.version);
    assert_file(&backup_dir.join(CORE_REL).join("RExtCore.dll"), CORE_DLL);
    assert_file(
        &backup_dir.join(CORE_REL).join("user_note.txt"),
        b"keep me in backup",
    );
    // The backup carries the OLD loader content, not the canonical one.
    assert_file(&backup_dir.join(OGRE_INIT_CFG_REL), b"stale loader\n");
}

// TC-CU-002: the live EXE is only classified, never used as the baseline.
#[test]
fn rext_core_update_active_ignores_corrupted_live_exe() {
    // TC-CU-002 / TC-CU-011 (no enabled plugins beyond the fixture one)
    let (dir, game, original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let mut corrupted = fs::read(game.join(GAME_EXE_REL)).expect("managed exe");
    corrupted[0x2C0] = 0x77;
    write(&game.join(GAME_EXE_REL), &corrupted);

    let writes = patch_writes_b();
    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &writes);
    let report = update_rext_core(&game, &package).expect("update core");

    assert!(report.exe_changed);
    assert_patched_exe(
        &fs::read(game.join(GAME_EXE_REL)).expect("updated exe"),
        &original,
        &writes,
    );
}

// TC-CU-003 / TC-CU-015: a disabled core stays disabled and keeps its
// loader configuration byte for byte.
#[test]
fn rext_core_update_disabled_keeps_exe_and_loader_config() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    disable_rext_core(&game).expect("disable");
    let exe_before = fs::read(game.join(GAME_EXE_REL)).expect("pristine exe");
    let ogre_before = fs::read(game.join(OGRE_INIT_CFG_REL)).expect("loader config");

    let writes = patch_writes_b();
    let package = core_package_ex(
        dir.path(),
        "b",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            dll: CORE_DLL_V2.to_vec(),
            ..CoreManifestSpec::core(&original_sha, replacement_yaml("rwr_game.exe", &writes))
        },
    );
    let report = update_rext_core(&game, &package).expect("update core");

    assert_eq!(report.status, CoreStatus::Disabled);
    assert!(!report.exe_changed);
    assert_eq!(report.exe_sha256.to_string(), sha_hex(&exe_before));
    assert_file(&game.join(GAME_EXE_REL), &exe_before);
    assert_file(&game.join(OGRE_INIT_CFG_REL), &ogre_before);
    assert_file(&game.join(format!("{CORE_REL}/RExtCore.dll")), CORE_DLL_V2);

    // The manifest still carries the patched-build fingerprint, computed
    // in memory without writing the EXE.
    let manifest = installed_core_manifest(&game);
    assert_eq!(manifest.version, StrictVersion::new(1, 2, 3));
    assert_eq!(
        backfilled_fingerprint(&manifest),
        Some(report.section_fingerprint.to_string())
    );
    assert_eq!(
        report.section_fingerprint.to_string(),
        reference_fingerprint(&patched_sections(&writes))
    );
    assert!(game.join(PLUGINS_YAML_REL).is_file());
}

// TC-CU-004: the shipped-tree shape (foreign EXE digest, matching §8.3
// fingerprint) is the disabled state; the update does not write the EXE.
#[test]
fn rext_core_update_fingerprint_basis_pristine_exe_stays_disabled() {
    let (dir, game, original, original_sha) = game_with_original_exe();
    let fixture = PeImage::parse(&original).expect("parse fixture exe");
    let rsrc = fixture
        .sections()
        .iter()
        .find(|section| section.name == EXCLUDED_SECTION)
        .expect("fixture .rsrc");
    let mid = rsrc.raw_address as usize + rsrc.raw_size as usize / 2;
    let writes = vec![(mid as u64, b"RE".to_vec())];
    let declared = section_fingerprint(&original).expect("fixture fingerprint");
    let install_spec = CoreManifestSpec {
        prefill_fingerprint: declared.to_string(),
        ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
    };
    let package = core_package_ex(dir.path(), "fp1", &install_spec);
    install_rext_core(&game, &package).expect("fingerprint-basis install");
    disable_rext_core(&game).expect("disable");
    let exe_before = fs::read(game.join(GAME_EXE_REL)).expect("shipped exe");
    assert_eq!(sha_hex(&exe_before), original_sha);

    // The update package declares no fingerprint: the installed backfilled
    // value is the fallback identity basis.
    let update = core_package_ex(
        dir.path(),
        "fp2",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            ..CoreManifestSpec::core(SHA_EXE_OTHER, replacement_yaml("rwr_game.exe", &writes))
        },
    );
    let report = update_rext_core(&game, &update).expect("update core");
    assert_eq!(report.status, CoreStatus::Disabled);
    assert!(!report.exe_changed);
    assert_file(&game.join(GAME_EXE_REL), &exe_before);
    assert_eq!(
        backfilled_fingerprint(&installed_core_manifest(&game)).as_deref(),
        Some(report.section_fingerprint.to_string()).as_deref()
    );
}

// TC-CU-005
#[test]
fn rext_core_update_rejects_cross_baseline_package() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let package = core_package_ex(
        dir.path(),
        "cross",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            ..CoreManifestSpec::core(
                SHA_EXE_OTHER,
                replacement_yaml("rwr_game.exe", &patch_writes_b()),
            )
        },
    );
    assert_update_rejected_without_writes(
        &game,
        &package,
        "installer.exe_baseline_changed",
        "§9.6",
    );
    assert_eq!(
        installed_core_manifest(&game).version,
        StrictVersion::new(1, 2, 2)
    );
}

// TC-CU-006
/// A same-version package is a repair reinstall (user feedback: the
/// install path already accepted it): the full update flow reruns and
/// stays idempotent for user data.
#[test]
fn rext_core_update_same_version_is_repair_reinstall() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let package = core_update_package(
        dir.path(),
        "same",
        "1.2.2",
        &original_sha,
        &patch_writes_a(),
    );
    write(&game.join(format!("{CORE_REL}/user_note.txt")), b"keep me");
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &["Alpha".to_string()]).expect("plugins.yaml");
    // §9.6 step 11: user data outside the core directory.
    write(
        &game.join("Configs/RExtCore/ogre_init.cfg"),
        b"user config\n",
    );

    let report = update_rext_core(&game, &package).expect("repair update");

    assert_eq!(report.status, CoreStatus::Active);
    assert!(report.exe_changed);
    // §9.6 step 11: user data lives OUTSIDE the core directory and
    // survives the replacement untouched.
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        vec!["Alpha".to_string()]
    );
    assert_eq!(
        fs::read(game.join("Configs/RExtCore/ogre_init.cfg")).expect("user config"),
        b"user config\n"
    );
    assert_eq!(staging_entries(&game), 0);
}

// TC-CU-007: a lower package version is an explicit downgrade.
#[test]
fn rext_core_update_allows_downgrade_with_new_game_label() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    let install = core_package_ex(
        dir.path(),
        "v2",
        &CoreManifestSpec {
            version: "2.0.0".to_string(),
            ..CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("rwr_game.exe", &patch_writes_a()),
            )
        },
    );
    install_rext_core(&game, &install).expect("install 2.0.0");
    let package = core_package_ex(
        dir.path(),
        "v1",
        &CoreManifestSpec {
            version: "1.2.2".to_string(),
            game_version_label: "1.98.0".to_string(),
            ..CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("rwr_game.exe", &patch_writes_b()),
            )
        },
    );
    let report = update_rext_core(&game, &package).expect("downgrade");

    assert_eq!(report.from_version, StrictVersion::new(2, 0, 0));
    assert_eq!(report.to_version, StrictVersion::new(1, 2, 2));
    let exe = fs::read(game.join(GAME_EXE_REL)).expect("updated exe");
    let tags = PeImage::parse(&exe)
        .expect("parse updated exe")
        .read_version_info()
        .expect("read tags");
    assert_eq!(tags.game_version.as_deref(), Some("1.98.0"));
}

// TC-CU-008 / TC-CU-009: every incompatible enabled sub-plugin is named, and nothing
// is written.
#[test]
fn rext_core_update_blocks_incompatible_enabled_plugins() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    install_fixture_plugin(&game, "Alpha", "1.0.0", &[]);
    // Alpha must stay compatible with the new core: align its declared
    // baseline with the core's dynamic original digest.
    let alpha_manifest = installed_plugin_manifest("Alpha", "1.0.0", &[]).replace(
        &format!("originalExeSha256: {SHA_EXE}"),
        &format!("originalExeSha256: {original_sha}"),
    );
    write(
        &plugin_dir(&game, "Alpha").join("manifest.yaml"),
        alpha_manifest.as_bytes(),
    );
    for (name, compat) in [("Needs2", "2.0.0"), ("Needs3", "3.0.0")] {
        let manifest = installed_plugin_manifest(name, "1.0.0", &[]).replace(
            "rextcoreCompatVersion: 1.0.0",
            &format!("rextcoreCompatVersion: {compat}"),
        );
        write(
            &plugin_dir(&game, name).join("manifest.yaml"),
            manifest.as_bytes(),
        );
        write(&plugin_dir(&game, name).join(format!("{name}.dll")), b"MZ");
    }
    let order = vec![
        "Alpha".to_string(),
        "Needs2".to_string(),
        "Needs3".to_string(),
    ];
    write_plugins_yaml(&game.join(PLUGINS_YAML_REL), &order).expect("plugins.yaml");

    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
    let error = assert_update_rejected_without_writes(
        &game,
        &package,
        "installer.core_update_incompatible_plugins",
        "§9.6",
    );
    let InstallerError::CoreUpdateIncompatiblePlugins { plugins } = error else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!(plugins, vec!["Needs2".to_string(), "Needs3".to_string()]);
    assert_eq!(
        read_plugins_yaml(&game.join(PLUGINS_YAML_REL)).expect("plugins.yaml"),
        order
    );
}

// TC-CU-010: an incompatible plugin that is not enabled does not block.
#[test]
fn rext_core_update_ignores_disabled_incompatible_plugin() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let manifest = installed_plugin_manifest("Needs2", "1.0.0", &[]).replace(
        "rextcoreCompatVersion: 1.0.0",
        "rextcoreCompatVersion: 2.0.0",
    );
    write(
        &plugin_dir(&game, "Needs2").join("manifest.yaml"),
        manifest.as_bytes(),
    );
    write(&plugin_dir(&game, "Needs2").join("Needs2.dll"), b"MZ");

    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
    let report = update_rext_core(&game, &package).expect("update core");
    assert_eq!(report.to_version, StrictVersion::new(1, 2, 3));
}

// TC-CU-016
#[test]
fn rext_core_update_rejects_unknown_exe() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let mut foreign = original_exe();
    foreign[0x280] ^= 0xFF;
    write(&game.join(GAME_EXE_REL), &foreign);

    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
    assert_update_rejected_without_writes(&game, &package, "installer.exe_unknown", "§8.5");
}

// TC-CU-017
#[test]
fn rext_core_update_rejects_missing_pristine_backup() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    fs::remove_file(game.join(ORIGINAL_EXE_BACKUP_REL)).expect("remove backup");

    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
    assert_update_rejected_without_writes(
        &game,
        &package,
        "installer.original_backup_missing",
        "§8.5",
    );
}

// TC-CU-018
#[test]
fn rext_core_update_requires_installed_core() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    let package = core_update_package(dir.path(), "b", "1.2.3", &original_sha, &patch_writes_b());
    assert_update_rejected_without_writes(&game, &package, "installer.core_not_installed", "§9.8");
}

// TC-CU-019
#[test]
fn rext_core_update_rejects_plugin_package() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let package = package_path(dir.path(), &PackageSpec::plugin("Alpha", "1.0.0"));
    assert_update_rejected_without_writes(&game, &package, "installer.package_not_core", "§9.4.1");
}

// TC-CU-S02: the core's own configuration is backfilled from the new
// package defaults while every user value wins (§9.13).
#[test]
fn rext_core_update_backfills_core_config_keys() {
    let (dir, game, _original, original_sha) = game_with_original_exe();
    install_core_package(&game, dir.path(), "a", &original_sha, &patch_writes_a());
    let target = config_dir(&game, "RExtCore").join("rextcore_config.yaml");
    write(&target, b"# user config\nkey: user\n");

    let package = core_package_ex(
        dir.path(),
        "b",
        &CoreManifestSpec {
            version: "1.2.3".to_string(),
            config: b"# v2 defaults\nkey: default\nkey2: new\n".to_vec(),
            ..CoreManifestSpec::core(
                &original_sha,
                replacement_yaml("rwr_game.exe", &patch_writes_b()),
            )
        },
    );
    update_rext_core(&game, &package).expect("update core");

    let text = fs::read_to_string(&target).expect("read merged config");
    let document = parse_single_yaml_document(&text);
    assert_eq!(document["key"], Yaml::String("user".to_string()));
    assert_eq!(document["key2"], Yaml::String("new".to_string()));
}

// TC-TX-001 mid-evidence at the transaction level: the in-flight journal
// and staging record the EXE replacement, and the failure hits after the
// executable is already replaced. `install_rext_core` erases both records
// on a successful rollback, so the phases are driven directly here.
#[test]
fn rext_core_transaction_records_exe_replace_before_late_failure() {
    let (_dir, game, original, _original_sha) = game_with_original_exe();
    let exe_out = b"managed replacement".to_vec();
    let defaults_rel = "RExtPlugins/.rext-manager/defaults/RExtCore/1.2.2/rextcore_config.yaml";
    let defaults_target = game.join(defaults_rel);
    write(&defaults_target, b"old native template\n");
    make_unwritable(&defaults_target);

    let mut transaction = Transaction::begin(&game).expect("begin");
    let exe_staged = transaction
        .stage_bytes("installed/rwr_game.exe", &exe_out)
        .expect("stage exe");
    transaction
        .replace_file(
            GAME_EXE_REL,
            &exe_staged,
            Sha256Hex::from_bytes(sha256_bytes(&exe_out)),
        )
        .expect("queue exe replace");
    let config_staged = transaction
        .stage_bytes("installed/rextcore_config.yaml", CORE_CONFIG)
        .expect("stage config");
    transaction
        .replace_file(
            defaults_rel,
            &config_staged,
            Sha256Hex::from_bytes(sha256_bytes(CORE_CONFIG)),
        )
        .expect("queue config replace");
    transaction.prepare_backups().expect("backups");
    transaction
        .write_journal(JournalStatus::Prepared)
        .expect("journal");
    let error = transaction.apply_operations().expect_err("late failure");
    restore_writable(&defaults_target);

    // The journal records the EXE replacement with its backup reference...
    let journals = journal_entries(&game);
    assert_eq!(journals.len(), 1);
    assert!(
        journals[0].operations.iter().any(|operation| {
            operation.target == GAME_EXE_REL
                && operation.kind == JournalKind::Replace
                && operation.backup.as_deref() == Some(GAME_EXE_REL)
        }),
        "journal must record the EXE replacement: {:?}",
        journals[0].operations
    );
    // ...staging still holds the replacement payload...
    assert!(transaction
        .staging_dir()
        .join("installed/rwr_game.exe")
        .is_file());
    // ...and the failure hit after the EXE was already replaced.
    assert_file(&game.join(GAME_EXE_REL), &exe_out);

    // The standard rollback path restores the original executable.
    let cause = transaction.rollback_after_commit(error);
    assert_eq!(cause.code(), "installer.io");
    assert_file(&game.join(GAME_EXE_REL), &original);
    assert!(journal_entries(&game).is_empty());
}
