//! Game and Workshop scanning (spec §9.2).
//!
//! The game directory scan reuses [`super::state::read_installed_view`]. The
//! Workshop scan validates every root level `.rextpkg` through the CP1 package
//! validator and derives update availability from installed versions. Scanning
//! is read only.

use std::fs;
use std::path::{Path, PathBuf};

use walkdir::WalkDir;

use super::compat::StrictVersion;
use super::manifest::{names_conflict, Manifest, ManifestDescription, ManifestKind};
use super::package::{validate_package, PackageError};
use super::state::{
    read_installed_view, InstalledPlugin, InstalledView, PluginsConfigError, StateError,
};

/// A validated `.rextpkg` that can be installed (spec §9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AvailablePackage {
    /// Package file on disk.
    pub path: PathBuf,
    /// Manifest `name`.
    pub name: String,
    /// Manifest `version`.
    pub version: StrictVersion,
    /// Manifest `rextcoreCompatVersion`.
    pub rextcore_compat_version: StrictVersion,
    /// Manifest `kind`.
    pub kind: ManifestKind,
    /// Manifest `entryDll`.
    pub entry_dll: String,
    /// Optional manifest `description`.
    pub description: Option<ManifestDescription>,
    /// An installed item with the same name (case insensitively) has a lower
    /// version (spec §9.2).
    pub needs_update: bool,
    /// Declared dependency plugin names (sorted, spec §3).
    pub dependencies: Vec<String>,
    /// Package file modification time in milliseconds since the Unix epoch.
    ///
    /// The UI keys its preview cache on this: a scan that finds the same
    /// files unchanged re-serves cached thumbnails instead of re-validating
    /// every package (a full re-read + SHA-256 of the whole payload).
    pub modified_ms: u64,
}

/// A `.rextpkg` that failed protocol validation (spec §9.1 / §9.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IncompatiblePackage {
    /// Package file on disk.
    pub path: PathBuf,
    /// Structured validation error.
    pub error: PackageError,
}

/// One Workshop root level package scan result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorkshopPackage {
    /// Validated and installable.
    Available(AvailablePackage),
    /// Rejected as incompatible.
    Incompatible(IncompatiblePackage),
}

impl WorkshopPackage {
    /// Package file on disk.
    pub fn path(&self) -> &Path {
        match self {
            Self::Available(package) => &package.path,
            Self::Incompatible(package) => &package.path,
        }
    }
}

/// Result of scanning one Workshop project directory (spec §9.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkshopScan {
    /// Root level packages, sorted case insensitively by file name.
    pub packages: Vec<WorkshopPackage>,
}

/// One merged identity in the scan view: installed state plus any Workshop
/// package with the same name (case insensitive, spec §6.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginEntry {
    /// Merge key. Installed name when installed, otherwise the available
    /// package name, otherwise the package file name for incompatible
    /// packages. Original casing is preserved.
    pub name: String,
    /// Installed sub-plugin, when present.
    pub installed: Option<InstalledPlugin>,
    /// Highest version Workshop package with this identity, when present.
    pub available: Option<AvailablePackage>,
    /// Incompatible package associated with this identity, when present.
    pub incompatible: Option<IncompatiblePackage>,
}

/// Complete scan view over one game directory and an optional Workshop
/// directory (spec §9.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanReport {
    /// Installed state from the game directory.
    pub installed: InstalledView,
    /// Workshop package results.
    pub workshop: WorkshopScan,
    /// Installed and available identities merged case insensitively.
    pub entries: Vec<PluginEntry>,
}

/// Structured scan failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    /// The game directory does not exist.
    GameDirectoryMissing {
        /// Caller supplied path.
        path: String,
    },
    /// The game directory exists but is not a directory.
    GameDirectoryNotDirectory {
        /// Caller supplied path.
        path: String,
    },
    /// The Workshop path exists but is not a directory.
    WorkshopNotDirectory {
        /// Caller supplied path.
        path: String,
    },
    /// File system failure while walking a scan root.
    Io {
        /// What was being accessed.
        context: String,
        /// Underlying error text.
        message: String,
    },
    /// `plugins.yaml` is not trustworthy; the scan fails closed.
    PluginsConfig(PluginsConfigError),
}

impl ScanError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::GameDirectoryMissing { .. } => "scanner.game_dir_missing",
            Self::GameDirectoryNotDirectory { .. } => "scanner.game_dir_not_directory",
            Self::WorkshopNotDirectory { .. } => "scanner.workshop_dir_not_directory",
            Self::Io { .. } => "scanner.io",
            Self::PluginsConfig(source) => source.code(),
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        match self {
            Self::PluginsConfig(source) => source.spec_ref(),
            _ => "§9.2",
        }
    }
}

impl std::fmt::Display for ScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for ScanError {}

impl From<StateError> for ScanError {
    fn from(source: StateError) -> Self {
        match source {
            StateError::GameDirectoryMissing { path } => Self::GameDirectoryMissing { path },
            StateError::GameDirectoryNotDirectory { path } => {
                Self::GameDirectoryNotDirectory { path }
            }
            StateError::Io { context, message } => Self::Io { context, message },
            StateError::PluginsConfig(source) => Self::PluginsConfig(source),
        }
    }
}

/// Scan the installed state of one game directory (spec §9.2).
pub fn scan_game_dir(game_dir: &Path) -> Result<InstalledView, ScanError> {
    read_installed_view(game_dir).map_err(ScanError::from)
}

/// Scan the root of one Workshop project directory (spec §9.2).
///
/// Only direct children named `*.rextpkg` are considered. A missing directory
/// is a supported empty input (Workshop location may not be configured); an
/// existing non-directory path is a structured error.
pub fn scan_workshop_dir(
    workshop_dir: &Path,
    installed: &InstalledView,
) -> Result<WorkshopScan, ScanError> {
    let metadata = match fs::metadata(workshop_dir) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WorkshopScan::default())
        }
        Err(error) => {
            return Err(ScanError::Io {
                context: format!("stat {}", workshop_dir.display()),
                message: error.to_string(),
            })
        }
    };
    if !metadata.is_dir() {
        return Err(ScanError::WorkshopNotDirectory {
            path: workshop_dir.display().to_string(),
        });
    }

    let mut paths = Vec::new();
    for entry in WalkDir::new(workshop_dir).min_depth(1).max_depth(1) {
        let entry = entry.map_err(|error| ScanError::Io {
            context: format!("walk {}", workshop_dir.display()),
            message: error.to_string(),
        })?;
        if !entry.file_type().is_file() {
            continue;
        }
        let is_package = entry
            .path()
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("rextpkg"));
        if is_package {
            paths.push(entry.into_path());
        }
    }
    paths.sort_by(|first, second| {
        file_name_key(first)
            .cmp(&file_name_key(second))
            .then_with(|| first.cmp(second))
    });

    let mut packages = Vec::with_capacity(paths.len());
    for path in paths {
        match validate_package(&path) {
            Ok(package) => {
                let needs_update = installed_version(installed, &package.manifest)
                    .is_some_and(|version| package.manifest.version > version);
                let modified_ms = file_modified_ms(&path);
                packages.push(WorkshopPackage::Available(AvailablePackage {
                    path,
                    name: package.manifest.name.clone(),
                    version: package.manifest.version,
                    rextcore_compat_version: package.manifest.rextcore_compat_version,
                    kind: package.manifest.kind,
                    entry_dll: package.manifest.entry_dll.clone(),
                    description: package.manifest.description.clone(),
                    needs_update,
                    dependencies: package
                        .manifest
                        .dependencies
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect(),
                    modified_ms,
                }));
            }
            Err(error) => packages.push(WorkshopPackage::Incompatible(IncompatiblePackage {
                path,
                error,
            })),
        }
    }
    Ok(WorkshopScan { packages })
}

/// Steam Workshop item directories holding REXT packages for a game
/// installation (spec §9.2, auto-detected layout).
///
/// The game installation yields its library through `<lib>/steamapps/common/<Game>`;
/// every Steam library (the game's own plus everything listed in each
/// `libraryfolders.vdf`) contributes `workshop/content/<app_id>/<item>`, and an
/// item qualifies only when a `.rextpkg` sits **directly** inside it (§9.2
/// first-level rule — packages nested in a subdirectory are ignored so a mod's
/// own files are never mistaken for a package).
///
/// The app id comes from the game's `appmanifest_<id>.acf` (`installdir`
/// match); without one, the well-known RWR id is used. The manual Workshop
/// setting, when configured, always wins over this derivation.
pub fn derive_workshop_dirs(game_dir: &Path, disabled_items: &[String]) -> Vec<PathBuf> {
    let app_id = game_dir
        .parent()
        .and_then(|common| common.parent())
        .and_then(|steamapps| manifest_app_id(steamapps, game_dir))
        .unwrap_or_else(|| crate::steam_library::RWR_APP_ID.to_string());

    let libraries = crate::steam_library::game_library_roots(game_dir);

    let mut dirs: Vec<PathBuf> = Vec::new();
    for library in libraries {
        let content_root = crate::steam_library::workshop_content_dir(&library, &app_id);
        let Ok(items) = fs::read_dir(&content_root) else {
            continue;
        };
        dirs.extend(
            items
                .filter_map(Result::ok)
                .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
                .map(|entry| entry.path())
                .filter(|path| first_level_package(path))
                .filter(|path| {
                    // Items the user removed from the toolbox stay untouched on
                    // disk but are no longer offered (settings
                    // `disabledWorkshopItems`).
                    let id = path.file_name().map(|name| name.to_string_lossy());
                    match id {
                        Some(id) => !disabled_items.iter().any(|item| item == id.as_ref()),
                        None => true,
                    }
                }),
        );
    }
    dirs.sort();
    dirs.dedup();
    dirs
}

/// App id declared by the `appmanifest_<id>.acf` whose `installdir` names
/// `game_dir`'s own folder.
///
/// A library holds many manifests; matching on `installdir` is what ties one
/// of them to this installation. Manifests are visited in sorted order so the
/// result is deterministic when several declare the same `installdir`.
fn manifest_app_id(steamapps: &Path, game_dir: &Path) -> Option<String> {
    let game_folder = game_dir.file_name()?.to_string_lossy();
    let Ok(manifests) = fs::read_dir(steamapps) else {
        return None;
    };
    let mut manifests: Vec<PathBuf> = manifests
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("appmanifest_") && name.ends_with(".acf"))
        })
        .collect();
    manifests.sort();
    for manifest in manifests {
        let Ok(content) = fs::read_to_string(&manifest) else {
            continue;
        };
        let Some(installdir) = acf_value(&content, "installdir") else {
            continue;
        };
        if !installdir.eq_ignore_ascii_case(&game_folder) {
            continue;
        }
        let id = manifest
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| name.strip_prefix("appmanifest_"))
            .and_then(|name| name.strip_suffix(".acf"));
        if let Some(id) = id {
            return Some(id.to_string());
        }
    }
    None
}

/// The value of one top-level quoted key inside a Valve ACF manifest.
fn acf_value(content: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let index = content.find(&needle)?;
    let rest = &content[index + needle.len()..];
    let start = rest.find('"')?;
    let after = &rest[start + 1..];
    let end = after.find('"')?;
    Some(after[..end].to_string())
}

/// Whether a directory holds a `.rextpkg` at its first level.
fn first_level_package(dir: &Path) -> bool {
    fs::read_dir(dir)
        .map(|entries| {
            entries.filter_map(Result::ok).any(|entry| {
                entry
                    .path()
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("rextpkg"))
            })
        })
        .unwrap_or(false)
}

/// Scan one game directory with the Workshop split across the auto-detected
/// Steam Workshop item directories (spec §9.2).
///
/// Per-directory failures are impossible to reach from the derivation (every
/// path was verified to be a directory); a failure still aborts rather than
/// silently dropping packages.
pub fn scan_derived_workshops(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
) -> Result<ScanReport, ScanError> {
    let installed = scan_game_dir(game_dir)?;
    let mut workshop = WorkshopScan::default();
    for dir in workshop_dirs {
        let partial = scan_workshop_dir(dir, &installed)?;
        workshop.packages.extend(partial.packages);
    }
    // Two Workshop items may ship the same plugin (a resubscribed or renamed
    // item); collapse them the same way the manual multi-directory scan does.
    workshop.packages = merge_available_packages(workshop.packages);
    let entries = merge_entries(&installed, &workshop);
    Ok(ScanReport {
        installed,
        workshop,
        entries,
    })
}

/// Scan one game directory across multiple configured Workshop directories
/// (spec §9.2).
///
/// Each directory is scanned independently at its first level. A missing
/// directory contributes nothing, an existing non-directory path is returned
/// as a warning instead of aborting the scan, and any other failure aborts
/// with `Err`. Packages from all directories are merged by plugin identity
/// with the highest version winning, matching [`merge_entries`] (spec §9.2).
pub fn scan_workshops_tolerant(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
) -> Result<(ScanReport, Vec<ScanError>), ScanError> {
    let installed = scan_game_dir(game_dir)?;
    let mut packages = Vec::new();
    let mut warnings = Vec::new();
    for dir in workshop_dirs {
        match scan_workshop_dir(dir, &installed) {
            Ok(partial) => packages.extend(partial.packages),
            Err(error @ ScanError::WorkshopNotDirectory { .. }) => warnings.push(error),
            Err(error) => return Err(error),
        }
    }
    let workshop = WorkshopScan {
        packages: merge_available_packages(packages),
    };
    let entries = merge_entries(&installed, &workshop);
    Ok((
        ScanReport {
            installed,
            workshop,
            entries,
        },
        warnings,
    ))
}

/// Keep the highest version available package per kind and name across
/// Workshop directories; incompatible packages are kept as-is.
fn merge_available_packages(packages: Vec<WorkshopPackage>) -> Vec<WorkshopPackage> {
    let mut merged: Vec<WorkshopPackage> = Vec::with_capacity(packages.len());
    for package in packages {
        let index = match &package {
            WorkshopPackage::Available(candidate) => {
                merged.iter().position(|existing| match existing {
                    WorkshopPackage::Available(available) => {
                        available.kind == candidate.kind
                            && names_conflict(&available.name, &candidate.name)
                    }
                    WorkshopPackage::Incompatible(_) => false,
                })
            }
            WorkshopPackage::Incompatible(_) => None,
        };
        let Some(index) = index else {
            merged.push(package);
            continue;
        };
        if let (WorkshopPackage::Available(existing), WorkshopPackage::Available(candidate)) =
            (&mut merged[index], &package)
        {
            if candidate.version > existing.version {
                *existing = candidate.clone();
            }
        }
    }
    merged
}

/// Scan one game directory and an optional Workshop directory into a merged
/// view (spec §9.2).
pub fn scan(game_dir: &Path, workshop_dir: Option<&Path>) -> Result<ScanReport, ScanError> {
    let installed = scan_game_dir(game_dir)?;
    let workshop = match workshop_dir {
        Some(path) => scan_workshop_dir(path, &installed)?,
        None => WorkshopScan::default(),
    };
    let entries = merge_entries(&installed, &workshop);
    Ok(ScanReport {
        installed,
        workshop,
        entries,
    })
}

/// Modification time of a file in milliseconds since the Unix epoch, or `0`
/// when the metadata cannot be read (the field is best-effort cache metadata,
/// not validation input).
fn file_modified_ms(path: &Path) -> u64 {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .map(|modified| {
            modified
                .duration_since(std::time::UNIX_EPOCH)
                .map(|elapsed| elapsed.as_millis() as u64)
                .unwrap_or(0)
        })
        .unwrap_or(0)
}

fn file_name_key(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn installed_version(installed: &InstalledView, package: &Manifest) -> Option<StrictVersion> {
    if package.is_core() {
        return installed
            .core
            .as_ref()
            .and_then(|core| core.manifest.as_ref())
            .map(|manifest| manifest.version);
    }
    installed
        .plugins
        .iter()
        .find(|plugin| names_conflict(&plugin.name, &package.name))
        .and_then(InstalledPlugin::version)
}

fn merge_entries(installed: &InstalledView, workshop: &WorkshopScan) -> Vec<PluginEntry> {
    let mut entries: Vec<PluginEntry> = installed
        .plugins
        .iter()
        .cloned()
        .map(|plugin| PluginEntry {
            name: plugin.name.clone(),
            installed: Some(plugin),
            available: None,
            incompatible: None,
        })
        .collect();

    for package in &workshop.packages {
        match package {
            WorkshopPackage::Available(available) if available.kind == ManifestKind::Plugin => {
                if let Some(entry) = entries
                    .iter_mut()
                    .find(|entry| names_conflict(&entry.name, &available.name))
                {
                    let replace = match &entry.available {
                        None => true,
                        Some(current) => available.version > current.version,
                    };
                    if replace {
                        entry.available = Some(available.clone());
                    }
                } else {
                    entries.push(PluginEntry {
                        name: available.name.clone(),
                        installed: None,
                        available: Some(available.clone()),
                        incompatible: None,
                    });
                }
            }
            // RExtCore packages are represented by `installed.core` and remain
            // in `workshop.packages`; they are not sub-plugin view entries.
            WorkshopPackage::Available(_) => {}
            WorkshopPackage::Incompatible(incompatible) => {
                let name = incompatible
                    .path
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| incompatible.path.display().to_string());
                entries.push(PluginEntry {
                    name,
                    installed: None,
                    available: None,
                    incompatible: Some(incompatible.clone()),
                });
            }
        }
    }

    entries.sort_by(|first, second| {
        first
            .name
            .to_lowercase()
            .cmp(&second.name.to_lowercase())
            .then_with(|| first.name.cmp(&second.name))
    });
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rext::pe::tests::managed_exe_fixture;
    use std::io::Write;
    use tempfile::TempDir;

    const DLL: &[u8] = b"MZ\x90\x00 synthetic payload for rext scanner tests";
    const SHA_HEX: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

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

    fn sha256_hex(data: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut hasher = Sha256::new();
        hasher.update(data);
        hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    struct PackageSpec {
        kind: &'static str,
        name: &'static str,
        version: &'static str,
    }

    impl PackageSpec {
        fn plugin(name: &'static str, version: &'static str) -> Self {
            Self {
                kind: "plugin",
                name,
                version,
            }
        }

        fn core(version: &'static str) -> Self {
            Self {
                kind: "core",
                name: "RExtCore",
                version,
            }
        }

        fn manifest(&self) -> String {
            let sha = sha256_hex(DLL);
            let name = self.name;
            let version = self.version;
            let kind = self.kind;
            if self.kind == "core" {
                format!(
                    "schemaVersion: 1\n\
                     kind: {kind}\n\
                     name: {name}\n\
                     version: {version}\n\
                     rextcoreCompatVersion: 1.0.0\n\
                     entryDll: RExtCore.dll\n\
                     originalInfo:\n\
                     \x20 rwr_game.exe:\n\
                     \x20   originalExeSha256: {sha}\n\
                     \x20   gameVersionLabel: 1.98.1\n\
                     patchInfo:\n\
                     \x20 patchProtocol: 1\n\
                     \x20 replacements:\n\
                     \x20   rwr_game.exe:\n\
                     \x20     patchedSectionFingerprint: null\n\
                     \x20     writes:\n\
                     \x20     - foa: 4461440\n\
                     \x20       bytes: aw==\n\
                     files:\n\
                     \x20 plugin:\n\
                     \x20 - path: payload/plugin/RExtCore.dll\n\
                     \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
                     \x20   sha256: {sha}\n\
                     \x20 gameFiles: []\n\
                     \x20 config: []\n"
                )
            } else {
                format!(
                    "schemaVersion: 1\n\
                     kind: {kind}\n\
                     name: {name}\n\
                     version: {version}\n\
                     rextcoreCompatVersion: 1.0.0\n\
                     entryDll: {name}.dll\n\
                     originalInfo:\n\
                     \x20 rwr_game.exe:\n\
                     \x20   originalExeSha256: {sha}\n\
                     files:\n\
                     \x20 plugin:\n\
                     \x20 - path: payload/plugin/{name}.dll\n\
                     \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
                     \x20   sha256: {sha}\n\
                     \x20 gameFiles: []\n\
                     \x20 config: []\n"
                )
            }
        }

        fn entries(&self) -> Vec<(String, Vec<u8>)> {
            let source = if self.kind == "core" {
                "payload/plugin/RExtCore.dll".to_string()
            } else {
                format!("payload/plugin/{}.dll", self.name)
            };
            vec![
                ("payload/".to_string(), Vec::new()),
                ("payload/plugin/".to_string(), Vec::new()),
                (source, DLL.to_vec()),
                ("manifest.yaml".to_string(), self.manifest().into_bytes()),
            ]
        }
    }

    fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) {
        let file = fs::File::create(path).expect("create zip");
        let mut zip = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        for (name, data) in entries {
            if name.ends_with('/') {
                zip.add_directory(name.as_str(), options)
                    .expect("dir entry");
            } else {
                zip.start_file(name.as_str(), options).expect("file entry");
                zip.write_all(data).expect("write entry");
            }
        }
        zip.finish().expect("finish zip");
    }

    fn write_package(path: &Path, spec: &PackageSpec) {
        write_zip(path, &spec.entries());
    }

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write fixture");
    }

    fn plugin_manifest(name: &str, version: &str) -> String {
        format!(
            "schemaVersion: 1\n\
             kind: plugin\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: {name}.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA_HEX}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{name}.dll\n\
             \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
             \x20   sha256: {SHA_HEX}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn core_manifest(version: &str) -> String {
        format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: {version}\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA_HEX}\n\
             \x20   gameVersionLabel: 1.98.1\n\
             patchInfo:\n\
             \x20 patchProtocol: 1\n\
             \x20 replacements:\n\
             \x20   rwr_game.exe:\n\
             \x20     patchedSectionFingerprint: null\n\
             \x20     writes:\n\
             \x20     - foa: 4461440\n\
             \x20       bytes: aw==\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {SHA_HEX}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn game_sandbox() -> (TempDir, PathBuf) {
        let dir = sandbox();
        let game = dir.path().join("game");
        fs::create_dir_all(&game).expect("game dir");
        (dir, game)
    }

    fn install_core(game: &Path, version: &str) {
        let core = game.join("RExtPlugins/RExtCore");
        write(&core.join("manifest.yaml"), &core_manifest(version));
        write(&core.join("RExtCore.dll"), "MZ");
        // A managed game EXE: without one the core derives `broken`
        // (spec §8.5).
        fs::write(game.join("rwr_game.exe"), managed_exe_fixture()).expect("write game exe");
    }

    fn install_plugin(game: &Path, name: &str, version: &str) {
        let plugin = game.join(format!("RExtPlugins/SubPlugins/{name}"));
        write(
            &plugin.join("manifest.yaml"),
            &plugin_manifest(name, version),
        );
        write(&plugin.join(format!("{name}.dll")), "MZ");
    }

    fn write_plugins(game: &Path, text: &str) {
        write(&game.join("RExtPlugins/plugins.yaml"), text);
    }

    fn available<'a>(scan: &'a WorkshopScan, name: &str) -> &'a AvailablePackage {
        scan.packages
            .iter()
            .find_map(|package| match package {
                WorkshopPackage::Available(package) if package.name.eq_ignore_ascii_case(name) => {
                    Some(package)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing available package {name}"))
    }

    fn entry<'a>(report: &'a ScanReport, name: &str) -> &'a PluginEntry {
        report
            .entries
            .iter()
            .find(|entry| entry.name.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("missing entry {name}"))
    }

    #[test]
    fn rext_scanner_valid_rextpkg_is_available_with_fields() {
        let dir = sandbox();
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        let spec = PackageSpec::plugin("Test", "1.2.2");
        let path = workshop.join("Test-1.2.2.rextpkg");
        write_package(&path, &spec);

        let scan = scan_workshop_dir(&workshop, &InstalledView::default()).expect("scan");
        assert_eq!(scan.packages.len(), 1);
        let WorkshopPackage::Available(package) = &scan.packages[0] else {
            panic!("expected available");
        };
        assert_eq!(package.path, path);
        assert_eq!(package.name, "Test");
        assert_eq!(package.version, StrictVersion::new(1, 2, 2));
        assert_eq!(package.rextcore_compat_version, StrictVersion::new(1, 0, 0));
        assert_eq!(package.kind, ManifestKind::Plugin);
        assert_eq!(package.entry_dll, "Test.dll");
        assert!(!package.needs_update);
    }

    #[test]
    fn rext_scanner_invalid_rextpkg_is_incompatible_and_others_continue() {
        let (_dir, game) = game_sandbox();
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        let bad_path = workshop.join("Bad.rextpkg");
        write_zip(
            &bad_path,
            &[("manifest.yaml".to_string(), b"kind: [unterminated".to_vec())],
        );
        let spec = PackageSpec::plugin("Good", "1.0.0");
        write_package(&workshop.join("Good-1.0.0.rextpkg"), &spec);

        let installed = scan_game_dir(&game).expect("empty game");
        let scan = scan_workshop_dir(&workshop, &installed).expect("scan");
        assert_eq!(scan.packages.len(), 2);
        let incompatible = scan
            .packages
            .iter()
            .find_map(|package| match package {
                WorkshopPackage::Incompatible(package) => Some(package),
                _ => None,
            })
            .expect("incompatible package");
        assert_eq!(incompatible.path, bad_path);
        assert!(
            incompatible.error.code().starts_with("manifest."),
            "unexpected code {}",
            incompatible.error.code()
        );
        assert_eq!(incompatible.error.spec_ref(), "§6.1");
        assert!(scan
            .packages
            .iter()
            .any(|package| matches!(package, WorkshopPackage::Available(package) if package.name == "Good")));
    }

    #[test]
    fn rext_scanner_higher_workshop_version_needs_update() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "A", "1.2.2");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("A-1.2.3.rextpkg"),
            &PackageSpec::plugin("A", "1.2.3"),
        );

        let report = scan(&game, Some(&workshop)).expect("scan");
        let package = available(&report.workshop, "A");
        assert!(package.needs_update);
        let entry = entry(&report, "A");
        assert!(entry.installed.is_some());
        assert_eq!(
            entry.available.as_ref().expect("available").version,
            StrictVersion::new(1, 2, 3)
        );
    }

    #[test]
    fn rext_scanner_same_or_lower_workshop_version_is_not_needs_update() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "A", "1.2.2");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("A-1.2.2.rextpkg"),
            &PackageSpec::plugin("A", "1.2.2"),
        );
        write_package(
            &workshop.join("A-1.2.1.rextpkg"),
            &PackageSpec::plugin("A", "1.2.1"),
        );

        let installed = scan_game_dir(&game).expect("game scan");
        let scan = scan_workshop_dir(&workshop, &installed).expect("scan");
        assert_eq!(scan.packages.len(), 2);
        for package in &scan.packages {
            let WorkshopPackage::Available(package) = package else {
                panic!("expected available");
            };
            assert!(!package.needs_update, "{:?}", package.version);
        }
    }

    #[test]
    fn rext_scanner_name_match_is_case_insensitive() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "A", "1.0.0");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("a-1.0.1.rextpkg"),
            &PackageSpec::plugin("a", "1.0.1"),
        );

        let report = scan(&game, Some(&workshop)).expect("scan");
        let package = available(&report.workshop, "a");
        assert_eq!(package.name, "a");
        assert!(package.needs_update);
        let entry = entry(&report, "A");
        assert_eq!(entry.name, "A");
        assert_eq!(entry.available.as_ref().expect("available").name, "a");
    }

    #[test]
    fn rext_scanner_core_package_update_is_derived() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("RExtCore-1.2.3.rextpkg"),
            &PackageSpec::core("1.2.3"),
        );

        let report = scan(&game, Some(&workshop)).expect("scan");
        let package = available(&report.workshop, "RExtCore");
        assert_eq!(package.kind, ManifestKind::Core);
        assert!(package.needs_update);
        assert!(report.entries.is_empty());
    }

    #[test]
    fn rext_scanner_workshop_missing_is_empty() {
        let dir = sandbox();
        let scan = scan_workshop_dir(&dir.path().join("missing"), &InstalledView::default())
            .expect("missing workshop is empty");
        assert!(scan.packages.is_empty());
    }

    #[test]
    fn rext_scanner_workshop_empty_dir_is_empty() {
        let dir = sandbox();
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        let scan = scan_workshop_dir(&workshop, &InstalledView::default()).expect("scan");
        assert!(scan.packages.is_empty());
    }

    #[test]
    fn rext_scanner_only_scans_root_level_packages() {
        let dir = sandbox();
        let workshop = dir.path().join("workshop");
        let nested = workshop.join("nested");
        fs::create_dir_all(&nested).expect("nested dir");
        write_package(
            &nested.join("Nested-1.0.0.rextpkg"),
            &PackageSpec::plugin("Nested", "1.0.0"),
        );
        write(&workshop.join("unrelated.zip"), "not a package");

        let scan = scan_workshop_dir(&workshop, &InstalledView::default()).expect("scan");
        assert!(scan.packages.is_empty());
    }

    #[test]
    fn rext_scanner_combined_view_merges_installed_and_workshop() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        install_plugin(&game, "A", "1.0.0");
        install_plugin(&game, "B", "1.0.0");
        write_plugins(&game, "enabled: [A]\n");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("B-1.0.1.rextpkg"),
            &PackageSpec::plugin("B", "1.0.1"),
        );
        write_package(
            &workshop.join("C-1.0.0.rextpkg"),
            &PackageSpec::plugin("C", "1.0.0"),
        );

        let report = scan(&game, Some(&workshop)).expect("scan");
        let core = report.installed.core.as_ref().expect("core");
        // The fixture game EXE is a managed modification (spec §8.5).
        assert_eq!(core.status, super::super::state::CoreStatus::Active);

        assert_eq!(report.entries.len(), 3);
        let mut ids: Vec<String> = report
            .entries
            .iter()
            .map(|entry| entry.name.to_lowercase())
            .collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), report.entries.len());

        let a = entry(&report, "A");
        assert_eq!(
            a.installed.as_ref().expect("installed A").status,
            super::super::state::PluginStatus::Enabled
        );
        assert!(a.available.is_none());

        let b = entry(&report, "B");
        assert_eq!(
            b.installed.as_ref().expect("installed B").status,
            super::super::state::PluginStatus::Installed
        );
        assert!(b.available.as_ref().expect("available B").needs_update);

        let c = entry(&report, "C");
        assert!(c.installed.is_none());
        let available_c = c.available.as_ref().expect("available C");
        assert!(!available_c.needs_update);
        assert_eq!(available_c.version, StrictVersion::new(1, 0, 0));
    }

    #[test]
    fn rext_scanner_entries_include_incompatible_packages() {
        let dir = sandbox();
        let workshop = dir.path().join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_zip(
            &workshop.join("Broken.rextpkg"),
            &[("manifest.yaml".to_string(), b"nope".to_vec())],
        );
        let (_game_dir, game) = game_sandbox();
        let report = scan(&game, Some(&workshop)).expect("scan");
        let broken = entry(&report, "Broken.rextpkg");
        assert!(broken.incompatible.is_some());
        assert!(broken.installed.is_none());
        assert!(broken.available.is_none());
    }

    #[test]
    fn rext_scanner_game_dir_missing_is_structured_error() {
        let dir = sandbox();
        let missing = dir.path().join("missing");
        let error = scan_game_dir(&missing).expect_err("missing game dir");
        assert_eq!(error.code(), "scanner.game_dir_missing");
        assert_eq!(error.spec_ref(), "§9.2");

        let error = scan(&missing, None).expect_err("combined scan must fail too");
        assert_eq!(error.code(), "scanner.game_dir_missing");
    }

    #[test]
    fn rext_scanner_game_path_file_is_structured_error() {
        let dir = sandbox();
        let path = dir.path().join("rwr_game.exe");
        fs::write(&path, "MZ").expect("write file");
        let error = scan_game_dir(&path).expect_err("file is not a game dir");
        assert_eq!(error.code(), "scanner.game_dir_not_directory");
    }

    #[test]
    fn rext_scanner_workshop_path_file_is_structured_error() {
        let dir = sandbox();
        let path = dir.path().join("workshop.rextpkg");
        fs::write(&path, "MZ").expect("write file");
        let error = scan_workshop_dir(&path, &InstalledView::default())
            .expect_err("file is not a workshop dir");
        assert_eq!(error.code(), "scanner.workshop_dir_not_directory");
    }

    #[test]
    fn rext_scanner_invalid_plugins_yaml_fails_closed() {
        let (_dir, game) = game_sandbox();
        write_plugins(&game, "enabled: [A, A]\n");
        let error = scan_game_dir(&game).expect_err("invalid plugins.yaml");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
        assert_eq!(error.spec_ref(), "§5.2");

        let error = scan(&game, None).expect_err("combined scan must fail too");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
    }

    #[derive(Debug, PartialEq, Eq)]
    enum SnapshotEntry {
        Directory,
        File(Vec<u8>),
    }

    fn snapshot(root: &Path) -> Vec<(String, SnapshotEntry)> {
        let mut entries = Vec::new();
        for entry in WalkDir::new(root) {
            let entry = entry.expect("walk fixture");
            let relative = entry
                .path()
                .strip_prefix(root)
                .expect("relative path")
                .to_string_lossy()
                .into_owned();
            if relative.is_empty() {
                continue;
            }
            if entry.file_type().is_dir() {
                entries.push((relative, SnapshotEntry::Directory));
            } else if entry.file_type().is_file() {
                entries.push((
                    relative,
                    SnapshotEntry::File(fs::read(entry.path()).expect("read fixture")),
                ));
            }
        }
        entries.sort_by(|first, second| first.0.cmp(&second.0));
        entries
    }

    #[test]
    fn rext_scanner_workshop_acceptance_mix() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "A", "1.0.0");
        write_plugins(&game, "enabled: [A]\n");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("Valid-2.0.0.rextpkg"),
            &PackageSpec::plugin("Valid", "2.0.0"),
        );
        write_package(
            &workshop.join("A-1.0.1.rextpkg"),
            &PackageSpec::plugin("A", "1.0.1"),
        );
        write_zip(
            &workshop.join("Invalid.rextpkg"),
            &[("manifest.yaml".to_string(), b"kind: nope".to_vec())],
        );
        write(&workshop.join("unrelated.zip"), "not a package");

        let report = scan(&game, Some(&workshop)).expect("scan");
        assert_eq!(report.workshop.packages.len(), 3);
        assert!(!available(&report.workshop, "Valid").needs_update);
        assert!(available(&report.workshop, "A").needs_update);
        assert!(report.workshop.packages.iter().any(|package| {
            matches!(package, WorkshopPackage::Incompatible(package) if package.path.ends_with("Invalid.rextpkg"))
        }));
        assert!(report
            .workshop
            .packages
            .iter()
            .all(|package| !package.path().ends_with("unrelated.zip")));
    }

    #[test]
    fn rext_scanner_is_read_only() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        install_plugin(&game, "A", "1.0.0");
        install_plugin(&game, "B", "1.0.0");
        write_plugins(&game, "enabled: [A]\n");
        let workshop = game.parent().expect("parent").join("workshop");
        fs::create_dir_all(&workshop).expect("workshop dir");
        write_package(
            &workshop.join("B-1.0.1.rextpkg"),
            &PackageSpec::plugin("B", "1.0.1"),
        );
        write_zip(
            &workshop.join("Broken.rextpkg"),
            &[("manifest.yaml".to_string(), b"nope".to_vec())],
        );

        let root = game.parent().expect("root");
        let before = snapshot(root);
        let report = scan(&game, Some(&workshop)).expect("scan");
        assert!(!report.entries.is_empty());
        let after = snapshot(root);
        assert_eq!(before, after, "scan modified the sandbox");
    }
}
