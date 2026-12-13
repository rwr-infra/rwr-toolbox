//! Installed state derivation and `plugins.yaml` persistence (spec §5.2 / §9.1).
//!
//! The toolbox is the only writer of `RExtPlugins/plugins.yaml`. Reads tolerate
//! comments and blank lines but reject duplicate names and non-string items;
//! writes regenerate the whole file and commit it through a same-volume
//! temporary file plus rename, then read it back for verification.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::Marker;
use yaml_rust2::{Yaml, YamlLoader};

use super::compat::StrictVersion;
use super::manifest::{
    names_conflict, parse_manifest_bytes, validate_name, Manifest, ManifestError, ManifestKind,
    NameErrorReason,
};
use super::pe::{identify_exe, section_fingerprint, ExeIdentity};

/// Header written at the top of every regenerated `plugins.yaml` (spec §5.2).
const PLUGINS_YAML_HEADER: &str = "# 仅列出需要加载的子插件；顺序就是实际加载顺序。\n";

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Structured `plugins.yaml` failure: reason code + spec chapter reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PluginsConfigError {
    /// File system failure while reading or replacing the file.
    Io {
        /// What was being accessed.
        context: String,
        /// Underlying error text.
        message: String,
    },
    /// The file starts with a UTF-8 BOM; the toolbox never writes one.
    Bom,
    /// The file is a symbolic link or junction; it is never followed or
    /// replaced.
    SymlinkedConfig {
        /// The rejected path.
        path: String,
    },
    /// The file is not valid UTF-8.
    InvalidUtf8,
    /// YAML syntax error, including duplicate mapping keys.
    YamlSyntax {
        /// Parser message.
        message: String,
    },
    /// YAML alias used (spec §6.1).
    AliasNotAllowed,
    /// YAML anchor used (spec §6.1).
    AnchorNotAllowed,
    /// More than one YAML document.
    MultipleDocuments {
        /// Document count.
        count: usize,
    },
    /// The document root is not a mapping.
    RootNotMapping,
    /// The mapping has no `enabled` key.
    MissingEnabled,
    /// The mapping contains a key other than `enabled`.
    UnknownKey {
        /// The unexpected key.
        key: String,
    },
    /// `enabled` (or one of its items) is not a string.
    InvalidType {
        /// Item index inside `enabled`; `None` when `enabled` itself is not a
        /// sequence.
        index: Option<usize>,
    },
    /// An enabled entry is not a valid plugin name (spec §6.6).
    InvalidName {
        /// The rejected entry.
        name: String,
        /// Name rule that failed.
        reason: NameErrorReason,
    },
    /// The same plugin name appears more than once (case insensitively).
    DuplicateEntry {
        /// The repeated entry.
        name: String,
    },
    /// The file read back after the atomic replace differs from what was
    /// written.
    VerificationMismatch {
        /// Intended list.
        expected: Vec<String>,
        /// List read back from disk.
        actual: Vec<String>,
    },
}

impl PluginsConfigError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "plugins_yaml.io",
            Self::Bom => "plugins_yaml.bom",
            Self::SymlinkedConfig { .. } => "plugins_yaml.symlink",
            Self::InvalidUtf8 => "plugins_yaml.utf8",
            Self::YamlSyntax { .. } => "plugins_yaml.yaml_syntax",
            Self::AliasNotAllowed => "plugins_yaml.alias_not_allowed",
            Self::AnchorNotAllowed => "plugins_yaml.anchor_not_allowed",
            Self::MultipleDocuments { .. } => "plugins_yaml.multiple_documents",
            Self::RootNotMapping => "plugins_yaml.root_not_mapping",
            Self::MissingEnabled => "plugins_yaml.missing_enabled",
            Self::UnknownKey { .. } => "plugins_yaml.unknown_key",
            Self::InvalidType { .. } => "plugins_yaml.invalid_type",
            Self::InvalidName { .. } => "plugins_yaml.invalid_name",
            Self::DuplicateEntry { .. } => "plugins_yaml.duplicate_entry",
            Self::VerificationMismatch { .. } => "plugins_yaml.verification",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        match self {
            Self::AliasNotAllowed | Self::AnchorNotAllowed => "§6.1",
            _ => "§5.2",
        }
    }
}

impl std::fmt::Display for PluginsConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for PluginsConfigError {}

/// Read `plugins.yaml` (spec §5.2).
///
/// A missing file is the first-install state and yields an empty list. An
/// existing but empty (or comment-only) file is treated the same way.
pub fn read_plugins_yaml(path: &Path) -> Result<Vec<String>, PluginsConfigError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata_is_link(&metadata) => {
            return Err(PluginsConfigError::SymlinkedConfig {
                path: path.display().to_string(),
            })
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(PluginsConfigError::Io {
                context: format!("stat {}", path.display()),
                message: error.to_string(),
            })
        }
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => {
            return Err(PluginsConfigError::Io {
                context: format!("read {}", path.display()),
                message: error.to_string(),
            })
        }
    };
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(PluginsConfigError::Bom);
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| PluginsConfigError::InvalidUtf8)?;
    parse_plugins_yaml_str(text)
}

fn parse_plugins_yaml_str(text: &str) -> Result<Vec<String>, PluginsConfigError> {
    let probe = probe_yaml_structure(text)?;
    if probe.has_alias {
        return Err(PluginsConfigError::AliasNotAllowed);
    }
    if probe.has_anchor {
        return Err(PluginsConfigError::AnchorNotAllowed);
    }
    let documents =
        YamlLoader::load_from_str(text).map_err(|error| PluginsConfigError::YamlSyntax {
            message: error.to_string(),
        })?;
    match documents.len() {
        0 => return Ok(Vec::new()),
        1 => {}
        count => return Err(PluginsConfigError::MultipleDocuments { count }),
    }

    let root = &documents[0];
    // An empty document (`---` with no content) is an empty list as well.
    if matches!(root, Yaml::BadValue) {
        return Ok(Vec::new());
    }
    let Yaml::Hash(entries) = root else {
        return Err(PluginsConfigError::RootNotMapping);
    };

    let mut enabled = None;
    for (key, value) in entries {
        let key = match key {
            Yaml::String(key) => key.as_str(),
            _ => {
                return Err(PluginsConfigError::UnknownKey {
                    key: format!("{key:?}"),
                })
            }
        };
        if key != "enabled" {
            return Err(PluginsConfigError::UnknownKey {
                key: key.to_string(),
            });
        }
        enabled = Some(value);
    }
    let Some(value) = enabled else {
        return Err(PluginsConfigError::MissingEnabled);
    };
    let Yaml::Array(items) = value else {
        return Err(PluginsConfigError::InvalidType { index: None });
    };

    let mut names: Vec<String> = Vec::with_capacity(items.len());
    for (index, item) in items.iter().enumerate() {
        let Yaml::String(name) = item else {
            return Err(PluginsConfigError::InvalidType { index: Some(index) });
        };
        validate_name(name).map_err(|reason| PluginsConfigError::InvalidName {
            name: name.clone(),
            reason,
        })?;
        if names.iter().any(|existing| names_conflict(existing, name)) {
            return Err(PluginsConfigError::DuplicateEntry { name: name.clone() });
        }
        names.push(name.clone());
    }
    Ok(names)
}

/// Finds YAML aliases and anchors so `plugins.yaml` can reject them before the
/// loader resolves them (spec §6.1 strictness).
#[derive(Debug, Default)]
struct YamlStructureProbe {
    has_alias: bool,
    has_anchor: bool,
}

impl MarkedEventReceiver for YamlStructureProbe {
    fn on_event(&mut self, event: Event, _marker: Marker) {
        match event {
            Event::Alias(_) => self.has_alias = true,
            Event::Scalar(_, _, anchor, _)
            | Event::SequenceStart(anchor, _)
            | Event::MappingStart(anchor, _)
                if anchor != 0 =>
            {
                self.has_anchor = true;
            }
            _ => {}
        }
    }
}

fn probe_yaml_structure(text: &str) -> Result<YamlStructureProbe, PluginsConfigError> {
    let mut probe = YamlStructureProbe::default();
    let mut parser = Parser::new_from_str(text);
    parser
        .load(&mut probe, true)
        .map_err(|error| PluginsConfigError::YamlSyntax {
            message: error.to_string(),
        })?;
    Ok(probe)
}

/// Regenerate `plugins.yaml` and commit it atomically (spec §5.2).
///
/// The file is fully regenerated, so comments written by someone else are not
/// preserved. The commit is a same-volume temporary file + rename; afterwards
/// the file is read back and compared with `enabled`.
pub fn write_plugins_yaml(path: &Path, enabled: &[String]) -> Result<(), PluginsConfigError> {
    validate_entries(enabled)?;
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata_is_link(&metadata) => {
            return Err(PluginsConfigError::SymlinkedConfig {
                path: path.display().to_string(),
            })
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(PluginsConfigError::Io {
                context: format!("stat {}", path.display()),
                message: error.to_string(),
            })
        }
    }
    let content = render_plugins_yaml(enabled);
    // Guarantee the generated document round-trips before replacing a valid
    // file with it.
    let rendered = parse_plugins_yaml_str(&content)?;
    if rendered.as_slice() != enabled {
        return Err(PluginsConfigError::VerificationMismatch {
            expected: enabled.to_vec(),
            actual: rendered,
        });
    }
    let parent = path.parent().ok_or_else(|| PluginsConfigError::Io {
        context: format!("resolve parent of {}", path.display()),
        message: "path has no parent directory".to_string(),
    })?;
    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| PluginsConfigError::Io {
            context: format!("resolve file name of {}", path.display()),
            message: "file name is missing or not valid UTF-8".to_string(),
        })?;
    let temp_path = parent.join(format!(
        ".{file_name}.tmp-{}-{}",
        std::process::id(),
        TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));

    let write_result = (|| -> std::io::Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temp_path);
        return Err(PluginsConfigError::Io {
            context: format!("write {}", temp_path.display()),
            message: error.to_string(),
        });
    }
    if let Err(error) = fs::rename(&temp_path, path) {
        let _ = fs::remove_file(&temp_path);
        return Err(PluginsConfigError::Io {
            context: format!("replace {}", path.display()),
            message: error.to_string(),
        });
    }

    let actual = read_plugins_yaml(path)?;
    if actual.as_slice() != enabled {
        return Err(PluginsConfigError::VerificationMismatch {
            expected: enabled.to_vec(),
            actual,
        });
    }
    Ok(())
}

fn validate_entries(enabled: &[String]) -> Result<(), PluginsConfigError> {
    let mut seen: Vec<&str> = Vec::with_capacity(enabled.len());
    for name in enabled {
        validate_name(name).map_err(|reason| PluginsConfigError::InvalidName {
            name: name.clone(),
            reason,
        })?;
        if seen.iter().any(|existing| names_conflict(existing, name)) {
            return Err(PluginsConfigError::DuplicateEntry { name: name.clone() });
        }
        seen.push(name);
    }
    Ok(())
}

/// Render the `plugins.yaml` document for `enabled` (spec §5.2). Exposed so
/// the installer can stage the first-install empty file inside its transaction
/// instead of writing it out of band.
pub(crate) fn render_plugins_yaml(enabled: &[String]) -> String {
    let mut text = String::from(PLUGINS_YAML_HEADER);
    if enabled.is_empty() {
        text.push_str("enabled: []\n");
        return text;
    }
    text.push_str("enabled:\n");
    for name in enabled {
        text.push_str("  - ");
        text.push_str(&render_scalar(name));
        text.push('\n');
    }
    text
}

/// Render one name so the parser reads it back as the same string. Names that
/// would be type-resolved (numbers, booleans, null, ...) or reinterpreted
/// (comments, indicators) are single quoted.
fn render_scalar(name: &str) -> String {
    if scalar_reads_back_as_string(name) {
        name.to_string()
    } else {
        format!("'{}'", name.replace('\'', "''"))
    }
}

fn scalar_reads_back_as_string(text: &str) -> bool {
    let Ok(documents) = YamlLoader::load_from_str(&format!("- {text}")) else {
        return false;
    };
    matches!(
        documents.as_slice(),
        [Yaml::Array(items)]
            if items.len() == 1
                && matches!(&items[0], Yaml::String(value) if value == text)
    )
}

/// What a path is for installed-state scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScanPathKind {
    /// A real directory, safe to scan.
    Directory,
    /// A symbolic link or junction; never followed.
    Symlink,
    /// A regular file or any other object.
    Other,
}

/// Pure file-type classification used by the scanner (spec §9.2).
fn classify_scan_path(is_symlink: bool, is_dir: bool) -> ScanPathKind {
    if is_symlink {
        ScanPathKind::Symlink
    } else if is_dir {
        ScanPathKind::Directory
    } else {
        ScanPathKind::Other
    }
}

fn file_type_is_link(file_type: &fs::FileType) -> bool {
    if file_type.is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileTypeExt;
        if file_type.is_symlink_dir() || file_type.is_symlink_file() {
            return true;
        }
    }
    false
}

fn metadata_is_link(metadata: &fs::Metadata) -> bool {
    file_type_is_link(&metadata.file_type())
}

/// Classify a path without following symbolic links or junctions.
fn scan_path_kind(path: &Path) -> Result<Option<ScanPathKind>, StateError> {
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            let file_type = metadata.file_type();
            Ok(Some(classify_scan_path(
                file_type_is_link(&file_type),
                file_type.is_dir(),
            )))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(StateError::Io {
            context: format!("stat {}", path.display()),
            message: error.to_string(),
        }),
    }
}

/// RExtCore status derived from disk (spec §9.1).
///
/// `Active` / `Disabled` are derived at scan time from the EXE state (spec
/// §8.5): with the manifest and entry DLL complete, a managed modification
/// means the core is active and the pristine original means it is disabled.
/// Nothing is persisted for this; the EXE itself is the state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CoreStatus {
    /// Files are present and the manifest / entry DLL validate.
    Installed,
    /// Files are complete and `rwr_game.exe` is a managed modification.
    Active,
    /// Files are complete and `rwr_game.exe` is the pristine original.
    Disabled,
    /// Files are present but need repair.
    Broken,
}

impl CoreStatus {
    /// Whether the core files themselves are complete (spec §9.1).
    pub const fn files_complete(self) -> bool {
        matches!(self, Self::Installed | Self::Active | Self::Disabled)
    }
}

/// Sub-plugin status derived from disk and `plugins.yaml` (spec §9.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PluginStatus {
    /// Installed and listed in `plugins.yaml`.
    Enabled,
    /// Installed but not enabled.
    Installed,
    /// Installed files are incomplete or invalid and need repair.
    Broken,
}

/// Why an installed item is classified as broken (spec §9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokenReason {
    /// `manifest.yaml` does not exist.
    ManifestMissing,
    /// `manifest.yaml` exists but could not be read.
    ManifestUnreadable {
        /// Underlying error text.
        message: String,
    },
    /// `manifest.yaml` failed parsing / validation.
    ManifestInvalid(ManifestError),
    /// The file named by `entryDll` is missing from the plugin directory.
    EntryDllMissing {
        /// Declared entry DLL file name.
        entry_dll: String,
    },
    /// The directory name and the manifest name are not the same identity
    /// (spec §6.6).
    NameMismatch {
        /// Directory name.
        directory: String,
        /// Manifest name.
        manifest_name: String,
    },
    /// A core manifest lives under `SubPlugins/` (or vice versa).
    KindMismatch {
        /// Kind implied by the install location.
        expected: ManifestKind,
        /// Kind declared by the manifest.
        actual: ManifestKind,
    },
    /// A core manifest does not identify itself as RExtCore (spec §9.4.1).
    CoreIdentityMismatch {
        /// Manifest `name`.
        name: String,
        /// Manifest `entryDll`.
        entry_dll: String,
    },
    /// The path exists but is not a directory.
    DirectoryExpected {
        /// The offending path.
        path: String,
    },
    /// The path is a symbolic link or junction and was not followed.
    SymlinkedDirectory {
        /// The offending path.
        path: String,
    },
    /// A sub-plugin directory name violates the name rules (spec §6.6).
    InvalidDirectoryName {
        /// The offending directory name.
        directory: String,
        /// Name rule that failed.
        reason: NameErrorReason,
    },
    /// The game executable is missing (spec §8.5).
    GameExeMissing {
        /// Game relative path.
        path: String,
        /// Underlying error text.
        message: String,
    },
    /// The game executable is neither a known original nor a managed
    /// modification (spec §8.5).
    GameExeUnknown {
        /// Game relative path.
        path: String,
        /// Why the EXE could not be classified.
        detail: String,
    },
}

impl BrokenReason {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ManifestMissing => "state.manifest_missing",
            Self::ManifestUnreadable { .. } => "state.manifest_unreadable",
            Self::ManifestInvalid(_) => "state.manifest_invalid",
            Self::EntryDllMissing { .. } => "state.entry_dll_missing",
            Self::NameMismatch { .. } => "state.name_mismatch",
            Self::KindMismatch { .. } => "state.kind_mismatch",
            Self::CoreIdentityMismatch { .. } => "state.core_identity_mismatch",
            Self::DirectoryExpected { .. } => "state.directory_expected",
            Self::SymlinkedDirectory { .. } => "state.symlinked_directory",
            Self::InvalidDirectoryName { .. } => "state.invalid_directory_name",
            Self::GameExeMissing { .. } => "state.game_exe_missing",
            Self::GameExeUnknown { .. } => "state.game_exe_unknown",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        match self {
            Self::CoreIdentityMismatch { .. } => "§9.4.1",
            Self::InvalidDirectoryName { .. } => "§6.6",
            Self::GameExeMissing { .. } | Self::GameExeUnknown { .. } => "§8.5",
            _ => "§9.1",
        }
    }
}

/// RExtCore installed view (spec §9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreView {
    /// Derived status.
    pub status: CoreStatus,
    /// Parsed manifest, when it could be parsed.
    pub manifest: Option<Manifest>,
    /// Why the core is broken; empty when installed.
    pub broken_reasons: Vec<BrokenReason>,
}

/// One sub-plugin directory as found on disk (spec §9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledPlugin {
    /// Install directory name, which is the plugin ID (spec §6.6).
    pub name: String,
    /// Parsed manifest, when it could be parsed.
    pub manifest: Option<Manifest>,
    /// Derived status.
    pub status: PluginStatus,
    /// Why the plugin is broken; empty when not broken.
    pub broken_reasons: Vec<BrokenReason>,
}

impl InstalledPlugin {
    /// Whether the plugin is listed in `plugins.yaml`.
    pub const fn is_enabled(&self) -> bool {
        matches!(self.status, PluginStatus::Enabled)
    }

    /// Installed version, when the manifest parsed.
    pub fn version(&self) -> Option<StrictVersion> {
        self.manifest.as_ref().map(|manifest| manifest.version)
    }
}

/// A fail-soft problem found while reading installed state (spec §9.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanWarning {
    /// `plugins.yaml` lists a plugin that is not installed. The entry is
    /// removed from the effective enabled list.
    EnabledGhost {
        /// The unknown name from `plugins.yaml`.
        name: String,
    },
    /// `RExtPlugins/SubPlugins` exists but is not a directory; no plugins are
    /// considered installed.
    SubPluginsNotDirectory {
        /// The offending path.
        path: String,
    },
    /// `RExtPlugins/SubPlugins` is a symbolic link or junction; it is not
    /// followed and no plugins are considered installed.
    SubPluginsSymlinked {
        /// The offending path.
        path: String,
    },
    /// The game-root `ogre_init.cfg` (the pristine executable's plugin list,
    /// read independently of the patched executable) enables `RExtCore`.
    /// Disabling or uninstalling the core through the toolbox cannot stop
    /// that load source; the disable/uninstall flows comment the line.
    ExternalCoreLoadLine {
        /// Game-root relative path of the offending file.
        path: String,
    },
}

impl ScanWarning {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::EnabledGhost { .. } => "state.enabled_ghost",
            Self::SubPluginsNotDirectory { .. } => "state.subplugins_not_directory",
            Self::SubPluginsSymlinked { .. } => "state.subplugins_symlinked",
            Self::ExternalCoreLoadLine { .. } => "state.external_core_load_source",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        match self {
            Self::EnabledGhost { .. } => "§5.2",
            Self::SubPluginsNotDirectory { .. } | Self::SubPluginsSymlinked { .. } => "§9.1",
            Self::ExternalCoreLoadLine { .. } => "§9.5",
        }
    }
}

/// The un-commented `Plugin=RExtCore` line the pristine executable's plugin
/// list (`ogre_init.cfg` in the game root, the RWR-native plugin mechanism)
/// would load independently of the patched executable (spec §9.5).
pub const EXTERNAL_CORE_LOAD_LINE: &str = "Plugin=RExtCore";
/// The game-root relative path of the pristine executable's plugin list.
pub const GAME_ROOT_OGRE_INIT_REL: &str = "ogre_init.cfg";

/// Whether a `ogre_init.cfg` content line enables `RExtCore`.
fn is_external_core_load_line(line: &str) -> bool {
    let trimmed = line.trim();
    !trimmed.starts_with('#') && trimmed.eq_ignore_ascii_case(EXTERNAL_CORE_LOAD_LINE)
}

/// Comment out the `Plugin=RExtCore` line inside a `ogre_init.cfg` content,
/// returning `None` when no such line is present. Every other byte — line
/// endings included (`str::lines()` would normalize CRLF to LF) — is
/// preserved verbatim.
pub fn comment_external_core_load_line(content: &str) -> Option<String> {
    let mut found = false;
    let mut rebuilt = String::with_capacity(content.len() + 2);
    for chunk in content.split_inclusive('\n') {
        if !found && is_external_core_load_line(chunk) {
            found = true;
            rebuilt.push_str("# ");
        }
        rebuilt.push_str(chunk);
    }
    found.then_some(rebuilt)
}

/// Detect an un-commented `Plugin=RExtCore` line in the game-root
/// `ogre_init.cfg` (spec §9.5). Missing files yield no finding.
pub fn detect_external_core_load_line(game_dir: &Path) -> Option<String> {
    let path = game_dir.join(GAME_ROOT_OGRE_INIT_REL);
    let content = fs::read_to_string(path).ok()?;
    if content.lines().any(is_external_core_load_line) {
        Some(GAME_ROOT_OGRE_INIT_REL.to_string())
    } else {
        None
    }
}

impl std::fmt::Display for ScanWarning {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::EnabledGhost { name } => {
                write!(
                    f,
                    "{} ({}): {} is not installed",
                    self.code(),
                    self.spec_ref(),
                    name
                )
            }
            Self::SubPluginsNotDirectory { path } | Self::SubPluginsSymlinked { path } => {
                write!(
                    f,
                    "{} ({}): {} is not a scannable directory",
                    self.code(),
                    self.spec_ref(),
                    path
                )
            }
            Self::ExternalCoreLoadLine { path } => {
                write!(
                    f,
                    "{} ({}): {} enables RExtCore for the pristine executable",
                    self.code(),
                    self.spec_ref(),
                    path
                )
            }
        }
    }
}

/// Installed view of one game directory (spec §9.1 / §9.2).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InstalledView {
    /// RExtCore state; `None` when not installed.
    pub core: Option<CoreView>,
    /// Sub-plugin directories, sorted case insensitively by name.
    pub plugins: Vec<InstalledPlugin>,
    /// Effective enabled list after ghost filtering, in `plugins.yaml` order.
    pub enabled: Vec<String>,
    /// Fail-soft findings.
    pub warnings: Vec<ScanWarning>,
}

impl InstalledView {
    /// Find an installed sub-plugin by name, case insensitively (spec §6.6).
    pub fn plugin(&self, name: &str) -> Option<&InstalledPlugin> {
        self.plugins
            .iter()
            .find(|plugin| names_conflict(&plugin.name, name))
    }
}

/// Structured failure while reading installed state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StateError {
    /// The game directory does not exist.
    GameDirectoryMissing {
        /// Absolute or caller supplied path.
        path: String,
    },
    /// The game directory exists but is not a directory.
    GameDirectoryNotDirectory {
        /// Absolute or caller supplied path.
        path: String,
    },
    /// File system failure other than the two directory cases above.
    Io {
        /// What was being accessed.
        context: String,
        /// Underlying error text.
        message: String,
    },
    /// `plugins.yaml` is not trustworthy; the scan fails closed.
    PluginsConfig(PluginsConfigError),
}

impl StateError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::GameDirectoryMissing { .. } => "state.game_dir_missing",
            Self::GameDirectoryNotDirectory { .. } => "state.game_dir_not_directory",
            Self::Io { .. } => "state.io",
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

impl std::fmt::Display for StateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for StateError {}

impl From<PluginsConfigError> for StateError {
    fn from(source: PluginsConfigError) -> Self {
        Self::PluginsConfig(source)
    }
}

/// Derive the installed view of one game directory (spec §9.1 / §9.2).
///
/// `plugins.yaml` is read fail-closed: an unparsable or invalid file is a
/// structured error instead of an empty list. Only names that do not match any
/// installed plugin are filtered out with a warning.
pub fn read_installed_view(game_dir: &Path) -> Result<InstalledView, StateError> {
    let metadata = fs::metadata(game_dir).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            StateError::GameDirectoryMissing {
                path: game_dir.display().to_string(),
            }
        } else {
            StateError::Io {
                context: format!("stat {}", game_dir.display()),
                message: error.to_string(),
            }
        }
    })?;
    if !metadata.is_dir() {
        return Err(StateError::GameDirectoryNotDirectory {
            path: game_dir.display().to_string(),
        });
    }

    let rext_root = game_dir.join("RExtPlugins");
    let configured = read_plugins_yaml(&rext_root.join("plugins.yaml"))?;
    let core = read_core_view(game_dir, &rext_root)?;
    let mut warnings = Vec::new();
    // The pristine executable loads plugins from the game-root
    // `ogre_init.cfg` (RWR-native mechanism) independently of the patched
    // executable; an enabling line there survives every disable (§9.5).
    if let Some(path) = detect_external_core_load_line(game_dir) {
        warnings.push(ScanWarning::ExternalCoreLoadLine { path });
    }
    let mut plugins = read_subplugins(&rext_root, &mut warnings)?;

    let mut enabled = Vec::with_capacity(configured.len());
    for name in configured {
        if plugins
            .iter()
            .any(|plugin| names_conflict(&plugin.name, &name))
        {
            enabled.push(name);
        } else {
            warnings.push(ScanWarning::EnabledGhost { name });
        }
    }
    for plugin in &mut plugins {
        if matches!(plugin.status, PluginStatus::Installed)
            && enabled
                .iter()
                .any(|name| names_conflict(name, &plugin.name))
        {
            plugin.status = PluginStatus::Enabled;
        }
    }
    plugins.sort_by(|first, second| {
        first
            .name
            .to_lowercase()
            .cmp(&second.name.to_lowercase())
            .then_with(|| first.name.cmp(&second.name))
    });

    Ok(InstalledView {
        core,
        plugins,
        enabled,
        warnings,
    })
}

fn read_core_view(game_dir: &Path, rext_root: &Path) -> Result<Option<CoreView>, StateError> {
    let core_dir = rext_root.join("RExtCore");
    match scan_path_kind(&core_dir)? {
        None => return Ok(None),
        Some(ScanPathKind::Directory) => {}
        Some(ScanPathKind::Symlink) => {
            return Ok(Some(broken_core(vec![BrokenReason::SymlinkedDirectory {
                path: core_dir.display().to_string(),
            }])))
        }
        Some(ScanPathKind::Other) => {
            return Ok(Some(broken_core(vec![BrokenReason::DirectoryExpected {
                path: core_dir.display().to_string(),
            }])))
        }
    }

    let manifest_path = core_dir.join("manifest.yaml");
    let bytes = match fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Some(broken_core(vec![BrokenReason::ManifestMissing])))
        }
        Err(error) => {
            return Ok(Some(broken_core(vec![BrokenReason::ManifestUnreadable {
                message: error.to_string(),
            }])))
        }
    };
    let manifest = match parse_manifest_bytes(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => {
            return Ok(Some(broken_core(vec![BrokenReason::ManifestInvalid(
                error,
            )])))
        }
    };

    let mut broken_reasons = Vec::new();
    if manifest.name != "RExtCore" || manifest.entry_dll != "RExtCore.dll" {
        broken_reasons.push(BrokenReason::CoreIdentityMismatch {
            name: manifest.name.clone(),
            entry_dll: manifest.entry_dll.clone(),
        });
    }
    if !manifest.is_core() {
        broken_reasons.push(BrokenReason::KindMismatch {
            expected: ManifestKind::Core,
            actual: manifest.kind,
        });
    }
    if !core_dir.join(&manifest.entry_dll).is_file() {
        broken_reasons.push(BrokenReason::EntryDllMissing {
            entry_dll: manifest.entry_dll.clone(),
        });
    }
    let mut status = CoreStatus::Broken;
    if broken_reasons.is_empty() {
        // §9.1 / §8.5: the EXE itself decides `active` vs `disabled`; an
        // unreadable or unclassifiable EXE leaves the core broken.
        status = core_exe_status(game_dir, &manifest, &mut broken_reasons);
    }
    Ok(Some(CoreView {
        status,
        manifest: Some(manifest),
        broken_reasons,
    }))
}

/// Derive `active` / `disabled` from the game EXE identity (spec §8.5).
///
/// A missing or unclassifiable EXE is reported as [`CoreStatus::Broken`] with
/// a structured reason instead of a silent `installed`.
fn core_exe_status(
    game_dir: &Path,
    manifest: &Manifest,
    broken_reasons: &mut Vec<BrokenReason>,
) -> CoreStatus {
    let exe_path = game_dir.join("rwr_game.exe");
    let bytes = match fs::read(&exe_path) {
        Ok(bytes) => bytes,
        Err(error) => {
            broken_reasons.push(BrokenReason::GameExeMissing {
                path: exe_path.display().to_string(),
                message: error.to_string(),
            });
            return CoreStatus::Broken;
        }
    };
    let known_original = [manifest.original_info.original_exe_sha256];
    let declared_fingerprint = manifest
        .patch_info
        .as_ref()
        .and_then(|info| {
            info.replacements
                .iter()
                .find(|(exe, _)| exe == "rwr_game.exe")
        })
        .and_then(|(_, replacement)| replacement.patched_section_fingerprint);
    match identify_exe(&bytes, &known_original) {
        Ok(ExeIdentity::Managed(_)) => CoreStatus::Active,
        Ok(ExeIdentity::Original) => CoreStatus::Disabled,
        Ok(ExeIdentity::Unknown)
            if section_fingerprint(&bytes).is_ok_and(|actual| {
                declared_fingerprint.is_some_and(|expected| actual == expected)
            }) =>
        {
            // Pristine build of the declared game version with the patch not
            // applied (e.g. the shipped plugin test tree): the core is
            // installed but the EXE modification is not, which is the
            // disabled state.
            CoreStatus::Disabled
        }
        Ok(ExeIdentity::Unknown) => {
            broken_reasons.push(BrokenReason::GameExeUnknown {
                path: exe_path.display().to_string(),
                detail: "no known original hash, no complete VERSIONINFO tags, and the \
                         section fingerprint does not match the declared \
                         patchedSectionFingerprint"
                    .to_string(),
            });
            CoreStatus::Broken
        }
        Err(error) => {
            broken_reasons.push(BrokenReason::GameExeUnknown {
                path: exe_path.display().to_string(),
                detail: error.to_string(),
            });
            CoreStatus::Broken
        }
    }
}

fn broken_core(broken_reasons: Vec<BrokenReason>) -> CoreView {
    CoreView {
        status: CoreStatus::Broken,
        manifest: None,
        broken_reasons,
    }
}

fn read_subplugins(
    rext_root: &Path,
    warnings: &mut Vec<ScanWarning>,
) -> Result<Vec<InstalledPlugin>, StateError> {
    let sub_dir = rext_root.join("SubPlugins");
    match scan_path_kind(&sub_dir)? {
        None => return Ok(Vec::new()),
        Some(ScanPathKind::Directory) => {}
        Some(ScanPathKind::Symlink) => {
            warnings.push(ScanWarning::SubPluginsSymlinked {
                path: sub_dir.display().to_string(),
            });
            return Ok(Vec::new());
        }
        Some(ScanPathKind::Other) => {
            warnings.push(ScanWarning::SubPluginsNotDirectory {
                path: sub_dir.display().to_string(),
            });
            return Ok(Vec::new());
        }
    }

    let entries = fs::read_dir(&sub_dir).map_err(|error| StateError::Io {
        context: format!("read {}", sub_dir.display()),
        message: error.to_string(),
    })?;
    let mut plugins = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|error| StateError::Io {
            context: format!("read {}", sub_dir.display()),
            message: error.to_string(),
        })?;
        let file_type = entry.file_type().map_err(|error| StateError::Io {
            context: format!("stat {}", entry.path().display()),
            message: error.to_string(),
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        match classify_scan_path(file_type_is_link(&file_type), file_type.is_dir()) {
            ScanPathKind::Directory => {
                if let Err(reason) = validate_name(&name) {
                    plugins.push(broken_plugin(
                        name.clone(),
                        vec![BrokenReason::InvalidDirectoryName {
                            directory: name,
                            reason,
                        }],
                    ));
                    continue;
                }
                plugins.push(read_subplugin(&entry.path(), name));
            }
            ScanPathKind::Symlink => {
                plugins.push(broken_plugin(
                    name,
                    vec![BrokenReason::SymlinkedDirectory {
                        path: entry.path().display().to_string(),
                    }],
                ));
            }
            ScanPathKind::Other => {}
        }
    }
    Ok(plugins)
}

fn read_subplugin(dir: &Path, directory_name: String) -> InstalledPlugin {
    let manifest_path = dir.join("manifest.yaml");
    let bytes = match fs::read(&manifest_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return broken_plugin(directory_name, vec![BrokenReason::ManifestMissing])
        }
        Err(error) => {
            return broken_plugin(
                directory_name,
                vec![BrokenReason::ManifestUnreadable {
                    message: error.to_string(),
                }],
            )
        }
    };
    let manifest = match parse_manifest_bytes(&bytes) {
        Ok(manifest) => manifest,
        Err(error) => {
            return broken_plugin(directory_name, vec![BrokenReason::ManifestInvalid(error)])
        }
    };

    let mut broken_reasons = Vec::new();
    if !names_conflict(&directory_name, &manifest.name) {
        broken_reasons.push(BrokenReason::NameMismatch {
            directory: directory_name.clone(),
            manifest_name: manifest.name.clone(),
        });
    }
    if manifest.is_core() {
        broken_reasons.push(BrokenReason::KindMismatch {
            expected: ManifestKind::Plugin,
            actual: ManifestKind::Core,
        });
    }
    if !dir.join(&manifest.entry_dll).is_file() {
        broken_reasons.push(BrokenReason::EntryDllMissing {
            entry_dll: manifest.entry_dll.clone(),
        });
    }
    InstalledPlugin {
        name: directory_name,
        manifest: Some(manifest),
        status: if broken_reasons.is_empty() {
            PluginStatus::Installed
        } else {
            PluginStatus::Broken
        },
        broken_reasons,
    }
}

fn broken_plugin(directory_name: String, broken_reasons: Vec<BrokenReason>) -> InstalledPlugin {
    InstalledPlugin {
        name: directory_name,
        manifest: None,
        status: PluginStatus::Broken,
        broken_reasons,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rext::pe::tests::managed_exe_fixture;
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;
    use tempfile::TempDir;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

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

    fn write(path: &Path, text: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("create parent");
        }
        fs::write(path, text).expect("write fixture");
    }

    /// The game-root `ogre_init.cfg` enables `Plugin=RExtCore`: the scan
    /// must surface a fail-soft warning naming the external load source
    /// (spec §9.5).
    #[test]
    fn read_installed_view_warns_on_external_core_load_line() {
        let dir = sandbox();
        let game = dir.path().join("game");
        fs::create_dir_all(game.join("RExtPlugins")).expect("rext root");
        write(&game.join("RExtPlugins/plugins.yaml"), "enabled: []\n");
        write(
            &game.join("ogre_init.cfg"),
            "PluginFolder=.\\plugins\r\nPlugin=RExtCore\r\nPlugin=OtherMod\r\n",
        );

        let view = read_installed_view(&game).expect("scan");
        let finding = view
            .warnings
            .iter()
            .find(|warning| warning.code() == "state.external_core_load_source")
            .expect("external load source warning");
        assert_eq!(finding.spec_ref(), "§9.5");

        // A commented line is not a finding.
        write(
            &game.join("ogre_init.cfg"),
            "PluginFolder=.\\plugins\r\n# Plugin=RExtCore\r\n",
        );
        let view = read_installed_view(&game).expect("scan");
        assert!(
            view.warnings
                .iter()
                .all(|warning| warning.code() != "state.external_core_load_source"),
            "commented line must not warn"
        );

        // The comment transform only touches the one line.
        let commented =
            comment_external_core_load_line("PluginFolder=.\\plugins\r\nPlugin=RExtCore\r\n")
                .expect("line present");
        assert_eq!(
            commented,
            "PluginFolder=.\\plugins\r\n# Plugin=RExtCore\r\n"
        );
        assert!(comment_external_core_load_line("Plugin=RExtCore.dll\r\n").is_none());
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
             \x20   originalExeSha256: {SHA}\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/{name}.dll\n\
             \x20   target: RExtPlugins/SubPlugins/{name}/{name}.dll\n\
             \x20   sha256: {SHA}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn core_manifest(version: &str) -> String {
        core_manifest_with("RExtCore", version, "RExtCore.dll")
    }

    fn core_manifest_with(name: &str, version: &str, entry_dll: &str) -> String {
        format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: {name}\n\
             version: {version}\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: {entry_dll}\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA}\n\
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
             \x20 - path: payload/plugin/{entry_dll}\n\
             \x20   target: RExtPlugins/RExtCore/{entry_dll}\n\
             \x20   sha256: {SHA}\n\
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

    fn plugin<'a>(view: &'a InstalledView, name: &str) -> &'a InstalledPlugin {
        view.plugins
            .iter()
            .find(|plugin| plugin.name == name)
            .unwrap_or_else(|| panic!("missing plugin {name}"))
    }

    /// Symlink creation needs extra privileges on Windows; callers skip the
    /// end-to-end assertion when this returns false.
    fn try_symlink_file(target: &Path, link: &Path) -> bool {
        #[cfg(windows)]
        {
            std::os::windows::fs::symlink_file(target, link).is_ok()
        }
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(target, link).is_ok()
        }
    }

    /// Directory symlinks need extra privileges on Windows; junctions are used
    /// as an unprivileged fallback because the scanner must reject both.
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

    /// Creates a directory whose name is invalid under Win32 normalization by
    /// using the verbatim `\\?\` prefix; Unix needs no special handling.
    fn create_invalid_named_dir(path: &Path) -> bool {
        #[cfg(windows)]
        {
            // Verbatim paths accept only backslashes.
            let normalized = path.display().to_string().replace('/', "\\");
            fs::create_dir(PathBuf::from(format!(r"\\?\{normalized}"))).is_ok()
        }
        #[cfg(unix)]
        {
            fs::create_dir(path).is_ok()
        }
    }

    fn remove_invalid_named_dir(path: &Path) {
        #[cfg(windows)]
        {
            let normalized = path.display().to_string().replace('/', "\\");
            let _ = fs::remove_dir(PathBuf::from(format!(r"\\?\{normalized}")));
        }
        #[cfg(unix)]
        {
            let _ = fs::remove_dir(path);
        }
    }

    #[test]
    fn rext_plugins_yaml_read_missing_file_is_empty() {
        let dir = sandbox();
        let names = read_plugins_yaml(&dir.path().join("plugins.yaml")).expect("missing is empty");
        assert!(names.is_empty());
    }

    #[test]
    fn rext_plugins_yaml_reads_comments_blanks_and_order() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(
            &path,
            "# loader config\n\nenabled:\n  - UTF8Ext\n\n# keep this order\n  - IMExt\n",
        );
        assert_eq!(
            read_plugins_yaml(&path).expect("valid config"),
            vec!["UTF8Ext".to_string(), "IMExt".to_string()]
        );
    }

    #[test]
    fn rext_plugins_yaml_read_empty_file_is_empty() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "");
        assert!(read_plugins_yaml(&path).expect("empty file").is_empty());
        write(&path, "# only a comment\n\n");
        assert!(read_plugins_yaml(&path).expect("comment only").is_empty());
    }

    #[test]
    fn rext_plugins_yaml_rejects_duplicate_entries() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "enabled:\n  - A\n  - B\n  - A\n");
        let error = read_plugins_yaml(&path).expect_err("duplicates rejected");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
        assert_eq!(error.spec_ref(), "§5.2");
    }

    #[test]
    fn rext_plugins_yaml_rejects_case_insensitive_duplicate_entries() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "enabled: [A, a]\n");
        let error = read_plugins_yaml(&path).expect_err("case duplicates rejected");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
    }

    #[test]
    fn rext_plugins_yaml_rejects_non_string_entries() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        for text in [
            "enabled: [A, 123]\n",
            "enabled: [A, true]\n",
            "enabled: [A, null]\n",
            "enabled: [A, [B]]\n",
            "enabled: [A, {name: B}]\n",
        ] {
            write(&path, text);
            let error = read_plugins_yaml(&path).expect_err("non-string rejected");
            assert_eq!(
                error.code(),
                "plugins_yaml.invalid_type",
                "unexpected code for {text:?}: {error:?}"
            );
        }
    }

    #[test]
    fn rext_plugins_yaml_rejects_invalid_structure() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");

        write(&path, "- A\n");
        assert_eq!(
            read_plugins_yaml(&path).expect_err("root list").code(),
            "plugins_yaml.root_not_mapping"
        );

        write(&path, "other: []\n");
        assert_eq!(
            read_plugins_yaml(&path).expect_err("unknown key").code(),
            "plugins_yaml.unknown_key"
        );

        write(&path, "{}\n");
        assert_eq!(
            read_plugins_yaml(&path)
                .expect_err("missing enabled")
                .code(),
            "plugins_yaml.missing_enabled"
        );

        write(&path, "enabled: [A]\nenabled: [B]\n");
        assert_eq!(
            read_plugins_yaml(&path).expect_err("duplicate key").code(),
            "plugins_yaml.yaml_syntax"
        );

        write(&path, "enabled: not-a-list\n");
        assert_eq!(
            read_plugins_yaml(&path).expect_err("not a list").code(),
            "plugins_yaml.invalid_type"
        );
    }

    #[test]
    fn rext_plugins_yaml_rejects_invalid_names() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "enabled: [A/B]\n");
        let error = read_plugins_yaml(&path).expect_err("invalid name");
        assert_eq!(error.code(), "plugins_yaml.invalid_name");
        assert_eq!(error.spec_ref(), "§5.2");
    }

    #[test]
    fn rext_plugins_yaml_rejects_anchors_and_aliases() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");

        write(&path, "enabled: &names [A]\n");
        let error = read_plugins_yaml(&path).expect_err("anchor rejected");
        assert_eq!(error.code(), "plugins_yaml.anchor_not_allowed");
        assert_eq!(error.spec_ref(), "§6.1");

        write(&path, "defaults: &names [A]\nenabled: *names\n");
        let error = read_plugins_yaml(&path).expect_err("alias rejected");
        assert_eq!(error.code(), "plugins_yaml.alias_not_allowed");
        assert_eq!(error.spec_ref(), "§6.1");
    }

    #[test]
    fn rext_plugins_yaml_rejects_multiple_documents() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "enabled: [A]\n---\nenabled: [B]\n");
        let error = read_plugins_yaml(&path).expect_err("multiple documents rejected");
        assert_eq!(error.code(), "plugins_yaml.multiple_documents");
    }

    #[test]
    fn rext_plugins_yaml_rejects_bom() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        fs::write(&path, b"\xEF\xBB\xBFenabled: [A]\n").expect("write BOM fixture");
        let error = read_plugins_yaml(&path).expect_err("BOM rejected");
        assert_eq!(error.code(), "plugins_yaml.bom");
    }

    #[test]
    fn rext_plugins_yaml_roundtrip_preserves_order() {
        let dir = sandbox();
        let path = dir.path().join("RExtPlugins/plugins.yaml");
        let sibling = dir.path().join("RExtPlugins/keep.bin");
        write(&sibling, "keep me");
        let names: Vec<String> = ["UTF8Ext", "IMExt", "EnhancedUX"]
            .iter()
            .map(|name| (*name).to_string())
            .collect();

        write_plugins_yaml(&path, &names).expect("write");
        assert_eq!(read_plugins_yaml(&path).expect("read back"), names);
        let text = fs::read_to_string(&path).expect("read text");
        assert!(text.starts_with(PLUGINS_YAML_HEADER));
        assert!(text.contains("enabled:\n  - UTF8Ext\n  - IMExt\n  - EnhancedUX\n"));
        assert!(!text.contains('\r'));
        assert_eq!(
            fs::read_to_string(&sibling).expect("sibling intact"),
            "keep me"
        );

        let leftover: Vec<String> = fs::read_dir(path.parent().expect("parent"))
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary files left behind: {leftover:?}"
        );
    }

    #[test]
    fn rext_plugins_yaml_roundtrip_empty_list() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write_plugins_yaml(&path, &[]).expect("write empty");
        assert!(read_plugins_yaml(&path).expect("read back").is_empty());
        let text = fs::read_to_string(&path).expect("read text");
        assert!(text.contains("enabled: []\n"));
    }

    #[test]
    fn rext_plugins_yaml_roundtrip_quotes_ambiguous_scalars() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        for name in ["123", "true", "null", "C#Ext", "with space", "it's"] {
            let names = vec![name.to_string()];
            write_plugins_yaml(&path, &names).expect("write");
            assert_eq!(
                read_plugins_yaml(&path).expect("read back"),
                names,
                "roundtrip failed for {name:?}"
            );
        }
    }

    #[test]
    fn rext_plugins_yaml_rewrites_existing_file() {
        let dir = sandbox();
        let parent = dir.path().join("RExtPlugins");
        fs::create_dir_all(&parent).expect("parent dir");
        let path = parent.join("plugins.yaml");
        write_plugins_yaml(&path, &["A".to_string()]).expect("first write");
        write_plugins_yaml(&path, &["B".to_string(), "C".to_string()]).expect("second write");
        assert_eq!(
            read_plugins_yaml(&path).expect("read back"),
            vec!["B".to_string(), "C".to_string()]
        );
        let leftover: Vec<String> = fs::read_dir(&parent)
            .expect("read dir")
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .filter(|name| name.contains(".tmp-"))
            .collect();
        assert!(
            leftover.is_empty(),
            "temporary files left behind: {leftover:?}"
        );
    }

    #[test]
    fn rext_plugins_yaml_write_rejects_duplicates_without_touching_file() {
        let dir = sandbox();
        let path = dir.path().join("plugins.yaml");
        write(&path, "enabled:\n  - A\n");
        let before = fs::read(&path).expect("read before");
        let error = write_plugins_yaml(&path, &["B".to_string(), "b".to_string()])
            .expect_err("duplicates rejected");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
        assert_eq!(fs::read(&path).expect("read after"), before);
    }

    #[test]
    fn rext_state_derives_core_and_enabled_plugins() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        install_plugin(&game, "A", "1.0.0");
        install_plugin(&game, "B", "2.0.0");
        write_plugins(&game, "enabled:\n  - A\n  - B\n");

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core installed");
        // The fixture game EXE is a managed modification (spec §8.5).
        assert_eq!(core.status, CoreStatus::Active);
        assert_eq!(
            core.manifest.as_ref().expect("core manifest").version,
            StrictVersion::new(1, 2, 2)
        );
        assert_eq!(view.enabled, vec!["A".to_string(), "B".to_string()]);
        assert!(view.warnings.is_empty());
        assert_eq!(plugin(&view, "A").status, PluginStatus::Enabled);
        assert_eq!(plugin(&view, "B").status, PluginStatus::Enabled);
        assert_eq!(
            plugin(&view, "A").version(),
            Some(StrictVersion::new(1, 0, 0))
        );
        assert!(view
            .plugins
            .iter()
            .all(|plugin| plugin.broken_reasons.is_empty()));
    }

    #[test]
    fn rext_state_enabled_subset_leaves_others_installed() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        install_plugin(&game, "A", "1.0.0");
        install_plugin(&game, "B", "1.0.0");
        write_plugins(&game, "enabled: [A]\n");

        let view = read_installed_view(&game).expect("installed view");
        assert_eq!(plugin(&view, "A").status, PluginStatus::Enabled);
        assert_eq!(plugin(&view, "B").status, PluginStatus::Installed);
        assert!(!plugin(&view, "B").is_enabled());
    }

    #[test]
    fn rext_state_missing_plugins_yaml_is_empty_enabled() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        install_plugin(&game, "A", "1.0.0");

        let view = read_installed_view(&game).expect("installed view");
        assert!(view.enabled.is_empty());
        assert!(view.warnings.is_empty());
        assert_eq!(plugin(&view, "A").status, PluginStatus::Installed);
    }

    #[test]
    fn rext_state_ghost_enabled_is_filtered_with_warning() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "A", "1.0.0");
        write_plugins(&game, "enabled:\n  - A\n  - Ghost\n");

        let view = read_installed_view(&game).expect("installed view");
        assert_eq!(view.enabled, vec!["A".to_string()]);
        assert_eq!(view.warnings.len(), 1);
        assert!(matches!(
            &view.warnings[0],
            ScanWarning::EnabledGhost { name } if name == "Ghost"
        ));
        assert_eq!(view.warnings[0].code(), "state.enabled_ghost");
        assert_eq!(view.warnings[0].spec_ref(), "§5.2");
        assert_eq!(plugin(&view, "A").status, PluginStatus::Enabled);
    }

    #[test]
    fn rext_state_enabled_match_is_case_insensitive() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "UTF8Ext", "1.0.0");
        write_plugins(&game, "enabled: [utf8ext]\n");

        let view = read_installed_view(&game).expect("installed view");
        assert_eq!(view.enabled, vec!["utf8ext".to_string()]);
        assert_eq!(plugin(&view, "UTF8Ext").status, PluginStatus::Enabled);
    }

    #[test]
    fn rext_state_subplugin_missing_manifest_is_broken() {
        let (_dir, game) = game_sandbox();
        fs::create_dir_all(game.join("RExtPlugins/SubPlugins/Broken")).expect("broken dir");

        let view = read_installed_view(&game).expect("installed view");
        let broken = plugin(&view, "Broken");
        assert_eq!(broken.status, PluginStatus::Broken);
        assert_eq!(broken.broken_reasons[0].code(), "state.manifest_missing");
        assert_eq!(broken.broken_reasons[0].spec_ref(), "§9.1");
    }

    #[test]
    fn rext_state_subplugin_missing_entry_dll_is_broken() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "Broken", "1.0.0");
        fs::remove_file(game.join("RExtPlugins/SubPlugins/Broken/Broken.dll")).expect("remove dll");

        let view = read_installed_view(&game).expect("installed view");
        let broken = plugin(&view, "Broken");
        assert_eq!(broken.status, PluginStatus::Broken);
        assert!(broken.broken_reasons.iter().any(|reason| {
            reason.code() == "state.entry_dll_missing"
                && matches!(reason, BrokenReason::EntryDllMissing { entry_dll } if entry_dll == "Broken.dll")
        }));
    }

    #[test]
    fn rext_state_core_missing_manifest_is_broken() {
        let (_dir, game) = game_sandbox();
        fs::create_dir_all(game.join("RExtPlugins/RExtCore")).expect("core dir");

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core directory exists");
        assert_eq!(core.status, CoreStatus::Broken);
        assert_eq!(core.broken_reasons[0].code(), "state.manifest_missing");
    }

    #[test]
    fn rext_state_manifest_name_mismatch_is_broken() {
        let (_dir, game) = game_sandbox();
        let dir = game.join("RExtPlugins/SubPlugins/Directory");
        fs::create_dir_all(&dir).expect("plugin dir");
        write(
            &dir.join("manifest.yaml"),
            &plugin_manifest("Other", "1.0.0"),
        );
        write(&dir.join("Other.dll"), "MZ");

        let view = read_installed_view(&game).expect("installed view");
        let mismatch = plugin(&view, "Directory");
        assert_eq!(mismatch.status, PluginStatus::Broken);
        assert!(mismatch.broken_reasons.iter().any(|reason| {
            matches!(
                reason,
                BrokenReason::NameMismatch { directory, manifest_name }
                    if directory == "Directory" && manifest_name == "Other"
            )
        }));
    }

    #[test]
    fn rext_state_subplugin_invalid_manifest_is_broken() {
        let (_dir, game) = game_sandbox();
        let dir = game.join("RExtPlugins/SubPlugins/Broken");
        fs::create_dir_all(&dir).expect("plugin dir");
        write(&dir.join("manifest.yaml"), "kind: [unterminated");

        let view = read_installed_view(&game).expect("installed view");
        let broken = plugin(&view, "Broken");
        assert_eq!(broken.status, PluginStatus::Broken);
        assert!(broken
            .broken_reasons
            .iter()
            .any(|reason| reason.code() == "state.manifest_invalid"));
    }

    #[test]
    fn rext_state_game_path_file_is_structured_error() {
        let dir = sandbox();
        let path = dir.path().join("rwr_game.exe");
        write(&path, "MZ");
        let error = read_installed_view(&path).expect_err("file is not a game dir");
        assert_eq!(error.code(), "state.game_dir_not_directory");
    }

    #[test]
    fn rext_state_core_identity_mismatch_is_broken() {
        for (name, entry_dll) in [("WrongCore", "RExtCore.dll"), ("RExtCore", "Other.dll")] {
            let (_dir, game) = game_sandbox();
            let core = game.join("RExtPlugins/RExtCore");
            write(
                &core.join("manifest.yaml"),
                &core_manifest_with(name, "1.2.2", entry_dll),
            );
            write(&core.join(entry_dll), "MZ");

            let view = read_installed_view(&game).expect("installed view");
            let core = view.core.as_ref().expect("core directory exists");
            assert_eq!(core.status, CoreStatus::Broken, "{name}/{entry_dll}");
            let identity = core
                .broken_reasons
                .iter()
                .find(|reason| matches!(reason, BrokenReason::CoreIdentityMismatch { .. }))
                .unwrap_or_else(|| panic!("missing identity reason for {name}/{entry_dll}"));
            assert!(matches!(
                identity,
                BrokenReason::CoreIdentityMismatch {
                    name: actual_name,
                    entry_dll: actual_entry
                } if actual_name == name && actual_entry == entry_dll
            ));
            assert_eq!(identity.code(), "state.core_identity_mismatch");
            assert_eq!(identity.spec_ref(), "§9.4.1");
        }
    }

    #[test]
    fn rext_state_core_path_file_is_broken() {
        let (_dir, game) = game_sandbox();
        write(&game.join("RExtPlugins/RExtCore"), "not a directory");

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core entry exists");
        assert_eq!(core.status, CoreStatus::Broken);
        assert!(core
            .broken_reasons
            .iter()
            .any(|reason| reason.code() == "state.directory_expected"));
    }

    #[test]
    fn rext_state_subplugins_path_file_is_warning_not_error() {
        let (_dir, game) = game_sandbox();
        install_core(&game, "1.2.2");
        write(&game.join("RExtPlugins/SubPlugins"), "not a directory");

        let view = read_installed_view(&game).expect("view still returned");
        assert_eq!(view.core.as_ref().expect("core").status, CoreStatus::Active);
        assert!(view.plugins.is_empty());
        let warning = view
            .warnings
            .iter()
            .find(|warning| matches!(warning, ScanWarning::SubPluginsNotDirectory { .. }))
            .expect("subplugins warning");
        assert_eq!(warning.code(), "state.subplugins_not_directory");
        assert_eq!(warning.spec_ref(), "§9.1");
    }

    #[test]
    fn rext_state_scan_path_classification_rejects_links() {
        assert_eq!(classify_scan_path(true, true), ScanPathKind::Symlink);
        assert_eq!(classify_scan_path(true, false), ScanPathKind::Symlink);
        assert_eq!(classify_scan_path(false, true), ScanPathKind::Directory);
        assert_eq!(classify_scan_path(false, false), ScanPathKind::Other);
    }

    #[test]
    fn rext_state_invalid_subplugin_directory_name_is_broken() {
        let (_dir, game) = game_sandbox();
        let sub = game.join("RExtPlugins/SubPlugins");
        fs::create_dir_all(&sub).expect("subplugins dir");
        let invalid = sub.join("Bad.");
        assert!(
            create_invalid_named_dir(&invalid),
            "could not create invalid-name fixture"
        );

        let view = read_installed_view(&game).expect("installed view");
        let broken = plugin(&view, "Bad.");
        assert_eq!(broken.status, PluginStatus::Broken);
        assert!(broken.broken_reasons.iter().any(|reason| matches!(
            reason,
            BrokenReason::InvalidDirectoryName { directory, .. } if directory == "Bad."
        )));
        assert_eq!(
            broken.broken_reasons[0].code(),
            "state.invalid_directory_name"
        );
        assert_eq!(broken.broken_reasons[0].spec_ref(), "§6.6");
        remove_invalid_named_dir(&invalid);
    }

    #[test]
    fn rext_state_symlinked_core_directory_is_broken_when_supported() {
        let (_dir, game) = game_sandbox();
        let real_core = game.parent().expect("sandbox").join("linked-core");
        fs::create_dir_all(&real_core).expect("real core");
        write(&real_core.join("manifest.yaml"), &core_manifest("1.2.2"));
        write(&real_core.join("RExtCore.dll"), "MZ");
        fs::create_dir_all(game.join("RExtPlugins")).expect("rext root");
        let link = game.join("RExtPlugins/RExtCore");
        if !try_symlink_dir(&real_core, &link) {
            eprintln!(
                "skipping symlinked core directory test: cannot create directory symlink in sandbox"
            );
            return;
        }

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core entry exists");
        assert_eq!(core.status, CoreStatus::Broken);
        assert!(core
            .broken_reasons
            .iter()
            .any(|reason| matches!(reason, BrokenReason::SymlinkedDirectory { .. })));
    }

    #[test]
    fn rext_state_symlinked_subplugin_directory_is_broken_when_supported() {
        let (_dir, game) = game_sandbox();
        let real_plugin = game.parent().expect("sandbox").join("linked-plugin");
        fs::create_dir_all(&real_plugin).expect("real plugin");
        write(
            &real_plugin.join("manifest.yaml"),
            &plugin_manifest("Linked", "1.0.0"),
        );
        write(&real_plugin.join("Linked.dll"), "MZ");
        let sub = game.join("RExtPlugins/SubPlugins");
        fs::create_dir_all(&sub).expect("subplugins dir");
        let link = sub.join("Linked");
        if !try_symlink_dir(&real_plugin, &link) {
            eprintln!(
                "skipping symlinked subplugin directory test: cannot create directory symlink in sandbox"
            );
            return;
        }

        let view = read_installed_view(&game).expect("installed view");
        let broken = plugin(&view, "Linked");
        assert_eq!(broken.status, PluginStatus::Broken);
        assert!(broken
            .broken_reasons
            .iter()
            .any(|reason| matches!(reason, BrokenReason::SymlinkedDirectory { .. })));
    }

    #[test]
    fn rext_state_symlinked_subplugins_directory_is_warned_when_supported() {
        let (_dir, game) = game_sandbox();
        let real_sub = game.parent().expect("sandbox").join("linked-subplugins");
        fs::create_dir_all(&real_sub).expect("real subplugins");
        fs::create_dir_all(game.join("RExtPlugins")).expect("rext root");
        let link = game.join("RExtPlugins/SubPlugins");
        if !try_symlink_dir(&real_sub, &link) {
            eprintln!(
                "skipping symlinked SubPlugins directory test: cannot create directory symlink in sandbox"
            );
            return;
        }

        let view = read_installed_view(&game).expect("installed view");
        assert!(view.plugins.is_empty());
        let warning = view
            .warnings
            .iter()
            .find(|warning| matches!(warning, ScanWarning::SubPluginsSymlinked { .. }))
            .expect("subplugins symlink warning");
        assert_eq!(warning.code(), "state.subplugins_symlinked");
    }

    #[test]
    fn rext_plugins_yaml_rejects_symlinked_config_when_supported() {
        let dir = sandbox();
        let root = dir.path().join("RExtPlugins");
        fs::create_dir_all(&root).expect("rext root");
        let real = root.join("real-plugins.yaml");
        write(&real, "enabled: [A]\n");
        let link = root.join("plugins.yaml");
        if !try_symlink_file(&real, &link) {
            eprintln!(
                "skipping symlinked plugins.yaml test: cannot create file symlink in sandbox"
            );
            return;
        }

        let error = read_plugins_yaml(&link).expect_err("symlink read rejected");
        assert_eq!(error.code(), "plugins_yaml.symlink");
        let error =
            write_plugins_yaml(&link, &["B".to_string()]).expect_err("symlink write rejected");
        assert_eq!(error.code(), "plugins_yaml.symlink");
        assert_eq!(
            fs::read_to_string(&real).expect("real file intact"),
            "enabled: [A]\n"
        );
    }

    #[test]
    fn rext_state_plugins_are_sorted_case_insensitively() {
        let (_dir, game) = game_sandbox();
        install_plugin(&game, "b", "1.0.0");
        install_plugin(&game, "A", "1.0.0");
        install_plugin(&game, "c", "1.0.0");

        let view = read_installed_view(&game).expect("installed view");
        let names: Vec<&str> = view
            .plugins
            .iter()
            .map(|plugin| plugin.name.as_str())
            .collect();
        assert_eq!(names, vec!["A", "b", "c"]);
    }

    #[test]
    fn rext_state_rextplugins_missing_is_empty_view() {
        let (_dir, game) = game_sandbox();
        let view = read_installed_view(&game).expect("installed view");
        assert!(view.core.is_none());
        assert!(view.plugins.is_empty());
        assert!(view.enabled.is_empty());
        assert!(view.warnings.is_empty());
    }

    #[test]
    fn rext_state_game_dir_missing_is_structured_error() {
        let dir = sandbox();
        let error = read_installed_view(&dir.path().join("missing"))
            .expect_err("missing game dir must fail");
        assert_eq!(error.code(), "state.game_dir_missing");
        assert_eq!(error.spec_ref(), "§9.2");
    }

    #[test]
    fn rext_state_invalid_plugins_yaml_fails_closed() {
        let (_dir, game) = game_sandbox();
        write_plugins(&game, "enabled: [A, A]\n");
        let error = read_installed_view(&game).expect_err("invalid plugins.yaml must fail");
        assert_eq!(error.code(), "plugins_yaml.duplicate_entry");
        assert_eq!(error.spec_ref(), "§5.2");
    }

    // Fix 2: the game EXE decides `active` / `disabled`; a missing or
    // unclassifiable EXE is `broken` with a structured reason (spec §8.5).
    #[test]
    fn rext_state_core_exe_missing_is_broken_with_structured_reason() {
        let (_dir, game) = game_sandbox();
        let core = game.join("RExtPlugins/RExtCore");
        write(&core.join("manifest.yaml"), &core_manifest("1.2.2"));
        write(&core.join("RExtCore.dll"), "MZ");

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core installed");
        assert_eq!(core.status, CoreStatus::Broken);
        let reason = core
            .broken_reasons
            .iter()
            .find(|reason| matches!(reason, BrokenReason::GameExeMissing { .. }))
            .expect("missing EXE reason");
        assert_eq!(reason.code(), "state.game_exe_missing");
        assert_eq!(reason.spec_ref(), "§8.5");
    }

    #[test]
    fn rext_state_core_unknown_exe_is_broken_with_structured_reason() {
        let (_dir, game) = game_sandbox();
        let core = game.join("RExtPlugins/RExtCore");
        write(&core.join("manifest.yaml"), &core_manifest("1.2.2"));
        write(&core.join("RExtCore.dll"), "MZ");
        // Not a known original and without complete tags: unknown
        // modification (spec §8.5).
        write(&game.join("rwr_game.exe"), "not a managed modification");
        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core installed");
        assert_eq!(core.status, CoreStatus::Broken);
        let reason = core
            .broken_reasons
            .iter()
            .find(|reason| matches!(reason, BrokenReason::GameExeUnknown { .. }))
            .expect("unknown EXE reason");
        assert_eq!(reason.code(), "state.game_exe_unknown");
        assert_eq!(reason.spec_ref(), "§8.5");
    }

    #[test]
    fn rext_state_core_original_exe_derives_disabled() {
        let (_dir, game) = game_sandbox();
        let exe = "pristine game executable";
        let mut hasher = Sha256::new();
        hasher.update(exe.as_bytes());
        let original_sha: String = hasher
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        write(&game.join("rwr_game.exe"), exe);
        let core = game.join("RExtPlugins/RExtCore");
        write(
            &core.join("manifest.yaml"),
            &core_manifest("1.2.2").replace(SHA, &original_sha),
        );
        write(&core.join("RExtCore.dll"), "MZ");

        let view = read_installed_view(&game).expect("installed view");
        let core = view.core.as_ref().expect("core installed");
        assert_eq!(core.status, CoreStatus::Disabled);
        assert!(core.broken_reasons.is_empty());
    }
}
