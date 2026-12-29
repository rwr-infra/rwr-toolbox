//! Strict `manifest.yaml` parsing and validation (spec §3.2, §6).
//!
//! The parser walks `yaml-rust2` events so that YAML constructs banned by the
//! spec (aliases, anchors, custom tags, multiple documents, duplicate keys)
//! can be rejected structurally.

use std::collections::{BTreeMap, HashSet};

use base64::Engine;
use serde::{Deserialize, Serialize};
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser, Tag};
use yaml_rust2::scanner::{Marker, TScalarStyle};

use super::compat::{StrictVersion, VersionParseError, VersionRange, VersionRangeError};

/// Reason codes for path rule failures (spec §3.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathErrorReason {
    /// Empty path.
    Empty,
    /// Empty path component (`a//b`, trailing `/`).
    EmptyComponent,
    /// Absolute path (`/foo`).
    Absolute,
    /// Windows path separator present.
    Backslash,
    /// `..` component present.
    ParentTraversal,
    /// `.` component present.
    CurrentDirectory,
    /// Drive letter prefix (`C:`).
    DriveLetter,
    /// Alternate data stream syntax (`file:stream`).
    AlternateDataStream,
    /// Windows reserved device name (`CON`, `NUL`, `COM1`, ...).
    WindowsDeviceName,
    /// Component ends with a dot or a space.
    TrailingDotOrSpace,
    /// Control character or Windows-invalid character present.
    InvalidCharacter,
}

impl PathErrorReason {
    /// Machine readable reason code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "path.empty",
            Self::EmptyComponent => "path.empty_component",
            Self::Absolute => "path.absolute",
            Self::Backslash => "path.backslash",
            Self::ParentTraversal => "path.parent_traversal",
            Self::CurrentDirectory => "path.current_directory",
            Self::DriveLetter => "path.drive_letter",
            Self::AlternateDataStream => "path.alternate_data_stream",
            Self::WindowsDeviceName => "path.windows_device_name",
            Self::TrailingDotOrSpace => "path.trailing_dot_or_space",
            Self::InvalidCharacter => "path.invalid_character",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(self) -> &'static str {
        "§3.2"
    }
}

/// Reason codes for plugin `name` / `entryDll` rule failures (spec §6.6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameErrorReason {
    /// Empty name.
    Empty,
    /// Name ends with a dot or a space.
    TrailingDotOrSpace,
    /// Name contains a path separator.
    PathSeparator,
    /// Name contains a colon (drive / ADS).
    Colon,
    /// Name is a Windows reserved device name.
    WindowsDeviceName,
    /// Name contains a control character or Windows-invalid character.
    InvalidCharacter,
}

impl NameErrorReason {
    /// Machine readable reason code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::Empty => "name.empty",
            Self::TrailingDotOrSpace => "name.trailing_dot_or_space",
            Self::PathSeparator => "name.path_separator",
            Self::Colon => "name.colon",
            Self::WindowsDeviceName => "name.windows_device_name",
            Self::InvalidCharacter => "name.invalid_character",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(self) -> &'static str {
        "§6.6"
    }
}

/// Reason codes for install target rule failures (spec §6.5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetErrorReason {
    /// `plugin` entry not under the plugin code directory.
    OutsidePluginDir,
    /// `config` entry not under `RExtPlugins/Configs/<name>/`.
    OutsideConfigDir,
    /// `gameFiles` entry targeting `rwr_game.exe` / `ogre_init.cfg` / `plugins.yaml`.
    ReservedGameFile,
    /// `gameFiles` entry targeting `.rext-manager/**`, `RExtCore/**`, `RExtPlugins/**`
    /// or another plugin directory.
    ManagedDirectory,
    /// Target is a directory, not a file.
    DirectoryTarget,
}

impl TargetErrorReason {
    /// Machine readable reason code.
    pub const fn code(self) -> &'static str {
        match self {
            Self::OutsidePluginDir => "manifest.target.outside_plugin_dir",
            Self::OutsideConfigDir => "manifest.target.outside_config_dir",
            Self::ReservedGameFile => "manifest.target.reserved_game_file",
            Self::ManagedDirectory => "manifest.target.managed_directory",
            Self::DirectoryTarget => "manifest.target.directory",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(self) -> &'static str {
        "§6.5"
    }
}

/// Structured manifest validation error: reason code + spec chapter reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManifestError {
    /// Manifest is not valid UTF-8 (spec §6.1).
    InvalidUtf8,
    /// Manifest starts with a UTF-8 BOM (spec §6.1).
    Bom,
    /// YAML syntax error (spec §6.1).
    YamlSyntax { message: String },
    /// More than one YAML document in the file (spec §6.1).
    MultipleDocuments { count: usize },
    /// No YAML document in the file (spec §6.1).
    NoDocument,
    /// YAML alias used (spec §6.1).
    AliasNotAllowed,
    /// YAML anchor used (spec §6.1).
    AnchorNotAllowed,
    /// Custom YAML tag used (spec §6.1).
    CustomTagNotAllowed,
    /// A mapping key is not a scalar (spec §6.1).
    NonScalarKey,
    /// Duplicate mapping key (spec §6.1).
    DuplicateKey { key: String },
    /// Root node is not a mapping (spec §6.2).
    RootNotMapping,
    /// Unknown field (strict schema, spec §6.2).
    UnknownField { field: String },
    /// Required field missing (spec §6.2).
    MissingField { field: String },
    /// Field has the wrong type (spec §6.2).
    InvalidType {
        field: String,
        expected: &'static str,
    },
    /// `schemaVersion` is not the supported `1` (spec §6.1).
    UnsupportedSchemaVersion { found: String },
    /// `kind` is neither `core` nor `plugin` (spec §6.2).
    InvalidKind { found: String },
    /// `name` / `entryDll` violates the name rules (spec §6.6).
    InvalidName {
        name: String,
        reason: NameErrorReason,
    },
    /// `version` / `rextcoreCompatVersion` is not strict `X.Y.Z` (spec §7.2).
    InvalidVersion {
        field: String,
        source: VersionParseError,
    },
    /// Dependency / conflict range is invalid (spec §7.4).
    InvalidVersionRange {
        field: String,
        source: VersionRangeError,
    },
    /// SHA-256 value is not 64 lowercase hex characters (spec §6.1).
    InvalidSha256 { field: String, value: String },
    /// Relative path violates the path rules (spec §3.2).
    InvalidPath {
        field: String,
        path: String,
        reason: PathErrorReason,
    },
    /// `path` is not under the source directory of its `files` section (spec §3.2).
    InvalidSourcePath {
        field: String,
        path: String,
        expected: &'static str,
    },
    /// `target` violates the install target rules (spec §6.5).
    InvalidTarget {
        field: String,
        target: String,
        reason: TargetErrorReason,
    },
    /// `entryDll` does not name a file in `payload/plugin/` (spec §6.2).
    EntryDllNotInPayload { entry_dll: String },
    /// `entryDll` is not installed into the plugin code directory (spec §6.2).
    EntryDllTargetMismatch {
        entry_dll: String,
        target: String,
        expected: String,
    },
    /// `kind: plugin` manifests must not contain `patchInfo` (spec §6.4).
    PatchInfoNotAllowed,
    /// Unsupported `patchProtocol` value (spec §8.2).
    UnsupportedPatchProtocol { found: String },
    /// Base64 payload in `patchInfo` could not be decoded (spec §8.2).
    InvalidBase64 { field: String },
    /// Base64 payload in `patchInfo` decodes to zero bytes (spec §8.2 rule 2).
    EmptyPatchWriteBytes { field: String },
    /// The same file is listed twice in `files` (spec §3.2).
    DuplicateFileEntry { field: String, value: String },
    /// Two `files` paths differ only in letter case (spec §3.2 / §6.5).
    FileCaseCollision {
        first_field: String,
        first: String,
        second_field: String,
        second: String,
    },
    /// `preview` is not a plain package root file name (spec §3.2).
    InvalidPreview {
        preview: String,
        reason: NameErrorReason,
    },
    /// `preview` shadows `manifest.yaml` (spec §3.2).
    PreviewNameConflict { preview: String },
}

impl ManifestError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "manifest.invalid_utf8",
            Self::Bom => "manifest.bom",
            Self::YamlSyntax { .. } => "manifest.yaml_syntax",
            Self::MultipleDocuments { .. } => "manifest.multiple_documents",
            Self::NoDocument => "manifest.no_document",
            Self::AliasNotAllowed => "manifest.alias_not_allowed",
            Self::AnchorNotAllowed => "manifest.anchor_not_allowed",
            Self::CustomTagNotAllowed => "manifest.custom_tag_not_allowed",
            Self::NonScalarKey => "manifest.non_scalar_key",
            Self::DuplicateKey { .. } => "manifest.duplicate_key",
            Self::RootNotMapping => "manifest.root_not_mapping",
            Self::UnknownField { .. } => "manifest.unknown_field",
            Self::MissingField { .. } => "manifest.missing_field",
            Self::InvalidType { .. } => "manifest.invalid_type",
            Self::UnsupportedSchemaVersion { .. } => "manifest.schema_version",
            Self::InvalidKind { .. } => "manifest.kind",
            Self::InvalidName { .. } => "manifest.name",
            Self::InvalidVersion { .. } => "manifest.version",
            Self::InvalidVersionRange { .. } => "manifest.version_range",
            Self::InvalidSha256 { .. } => "manifest.sha256",
            Self::InvalidPath { .. } => "manifest.invalid_path",
            Self::InvalidSourcePath { .. } => "manifest.file_source",
            Self::InvalidTarget { .. } => "manifest.invalid_target",
            Self::EntryDllNotInPayload { .. } => "manifest.entry_dll",
            Self::EntryDllTargetMismatch { .. } => "manifest.entry_dll",
            Self::PatchInfoNotAllowed => "manifest.patch_info_not_allowed",
            Self::UnsupportedPatchProtocol { .. } => "manifest.patch_protocol",
            Self::InvalidBase64 { .. } => "manifest.base64",
            Self::EmptyPatchWriteBytes { .. } => "manifest.base64_empty",
            Self::DuplicateFileEntry { .. } => "manifest.duplicate_file",
            Self::FileCaseCollision { .. } => "manifest.case_collision",
            Self::InvalidPreview { .. } | Self::PreviewNameConflict { .. } => "manifest.preview",
        }
    }

    /// Spec chapter this rule comes from.
    pub fn spec_ref(&self) -> &'static str {
        match self {
            Self::InvalidSha256 { .. } => "§6.1",
            Self::InvalidPath { .. } | Self::InvalidSourcePath { .. } => "§3.2",
            Self::InvalidTarget { .. } => "§6.5",
            Self::InvalidName { .. } => "§6.6",
            Self::InvalidVersion { .. } => "§7.2",
            Self::InvalidVersionRange { .. } => "§7.4",
            Self::PatchInfoNotAllowed => "§6.4",
            Self::UnsupportedPatchProtocol { .. } | Self::InvalidBase64 { .. } => "§8.2",
            Self::EmptyPatchWriteBytes { .. } => "§8.2",
            Self::DuplicateFileEntry { .. } => "§3.2",
            Self::FileCaseCollision { .. } => "§6.5",
            Self::InvalidPreview { .. } | Self::PreviewNameConflict { .. } => "§3.2",
            Self::EntryDllNotInPayload { .. } | Self::EntryDllTargetMismatch { .. } => "§6.2",
            Self::InvalidKind { .. } | Self::InvalidType { .. } | Self::MissingField { .. } => {
                "§6.2"
            }
            Self::UnsupportedSchemaVersion { .. } => "§6.1",
            Self::UnknownField { .. } => "§6.2",
            _ => "§6.1",
        }
    }
}

impl std::fmt::Display for ManifestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for ManifestError {}

/// A 64 lowercase hex SHA-256 value (spec §6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Sha256Hex([u8; 32]);

impl Sha256Hex {
    /// Build from raw digest bytes.
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Parse a 64 lowercase hex string.
    pub fn parse(text: &str) -> Option<Self> {
        if text.len() != 64 {
            return None;
        }
        let mut bytes = [0u8; 32];
        for (index, chunk) in text.as_bytes().chunks(2).enumerate() {
            let high = hex_digit(chunk[0])?;
            let low = hex_digit(chunk[1])?;
            bytes[index] = (high << 4) | low;
        }
        Some(Self(bytes))
    }

    /// Raw digest bytes.
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Display for Sha256Hex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

const fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        _ => None,
    }
}

/// Manifest `kind` (spec §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ManifestKind {
    /// RExtCore itself.
    Core,
    /// A sub-plugin.
    Plugin,
}

impl ManifestKind {
    /// The literal written into `kind`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Core => "core",
            Self::Plugin => "plugin",
        }
    }

    /// Parse the `kind` scalar.
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "core" => Some(Self::Core),
            "plugin" => Some(Self::Plugin),
            _ => None,
        }
    }
}

/// One `files` entry (spec §6.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileEntry {
    /// Package relative source path.
    pub path: String,
    /// Game relative install target.
    pub target: String,
    /// Expected SHA-256 of the source file.
    pub sha256: Sha256Hex,
}

/// The `files` sections (spec §6.5).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FileSections {
    /// `payload/plugin/**` files.
    pub plugin: Vec<FileEntry>,
    /// `payload/game_files/**` files.
    pub game_files: Vec<FileEntry>,
    /// `payload/config/**` files.
    pub config: Vec<FileEntry>,
}

/// Which `files` section an entry belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileSection {
    /// `files.plugin`.
    Plugin,
    /// `files.gameFiles`.
    GameFiles,
    /// `files.config`.
    Config,
}

impl FileSection {
    /// The `files` mapping key.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Plugin => "plugin",
            Self::GameFiles => "gameFiles",
            Self::Config => "config",
        }
    }
}

impl FileSections {
    /// Iterate over all entries in `plugin`, `gameFiles`, `config` order.
    pub fn all(&self) -> impl Iterator<Item = (FileSection, &FileEntry)> {
        self.plugin
            .iter()
            .map(|entry| (FileSection::Plugin, entry))
            .chain(
                self.game_files
                    .iter()
                    .map(|entry| (FileSection::GameFiles, entry)),
            )
            .chain(self.config.iter().map(|entry| (FileSection::Config, entry)))
    }
}

/// `originalInfo` (spec §6.3, §6.4, §7.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OriginalInfo {
    /// SHA-256 of the pristine `rwr_game.exe`.
    pub original_exe_sha256: Sha256Hex,
    /// Informational game version label (RExtCore only).
    pub game_version_label: Option<String>,
}

/// One `patchInfo.replacements` write (spec §8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchWrite {
    /// File offset of the replacement.
    pub foa: u64,
    /// Replacement bytes (already base64 decoded).
    pub bytes: Vec<u8>,
}

/// `patchInfo.replacements` entry (spec §8.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchReplacement {
    /// Fingerprint of the patched section; `None` in a fresh package (spec §8.3).
    pub patched_section_fingerprint: Option<Sha256Hex>,
    /// Replacement writes.
    pub writes: Vec<PatchWrite>,
}

/// `patchInfo` (spec §8.2); only legal in `kind: core` manifests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchInfo {
    /// Patch data format version; `1` is the only supported protocol.
    pub patch_protocol: u32,
    /// Per executable replacements.
    pub replacements: Vec<(String, PatchReplacement)>,
}

/// One `conflicts` entry (spec §6.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conflict {
    /// Conflicting plugin name.
    pub name: String,
    /// Conflicting product version range.
    pub version: VersionRange,
}

/// Optional human-readable manifest `description`.
///
/// Accepts either a plain string or a locale mapping (e.g. `zh-CN`, `en`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ManifestDescription {
    /// Single non-localized description string.
    Text(String),
    /// Locale-keyed description strings (`zh-CN`, `en`, ...).
    Localized(BTreeMap<String, String>),
}

/// A parsed and validated `manifest.yaml` (spec §6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    /// `schemaVersion`, always `1`.
    pub schema_version: u32,
    /// `kind`.
    pub kind: ManifestKind,
    /// `name` (display name, ID and install directory).
    pub name: String,
    /// `version` (product version).
    pub version: StrictVersion,
    /// `rextcoreCompatVersion`.
    pub rextcore_compat_version: StrictVersion,
    /// `entryDll` (file name inside `payload/plugin/`).
    pub entry_dll: String,
    /// `preview` (file name at package root).
    pub preview: Option<String>,
    /// Optional `description` (plain text or locale map).
    pub description: Option<ManifestDescription>,
    /// `originalInfo`.
    pub original_info: OriginalInfo,
    /// `patchInfo` (core only).
    pub patch_info: Option<PatchInfo>,
    /// `dependencies`.
    pub dependencies: Vec<(String, VersionRange)>,
    /// `conflicts`.
    pub conflicts: Vec<Conflict>,
    /// `files`.
    pub files: FileSections,
}

impl Manifest {
    /// Whether this is the RExtCore manifest.
    pub const fn is_core(&self) -> bool {
        matches!(self.kind, ManifestKind::Core)
    }

    /// Plugin code directory, game relative (spec §4).
    pub fn plugin_dir(&self) -> String {
        match self.kind {
            ManifestKind::Core => "RExtPlugins/RExtCore".to_string(),
            ManifestKind::Plugin => format!("RExtPlugins/SubPlugins/{}", self.name),
        }
    }

    /// Plugin config directory, game relative (spec §4).
    pub fn config_dir(&self) -> String {
        format!("RExtPlugins/Configs/{}", self.name)
    }
}

/// Whether two names collide case insensitively (spec §6.6).
pub fn names_conflict(first: &str, second: &str) -> bool {
    first.to_lowercase() == second.to_lowercase()
}

/// Validate a single path / name component (spec §3.2).
pub fn validate_name(text: &str) -> Result<(), NameErrorReason> {
    if text.is_empty() {
        return Err(NameErrorReason::Empty);
    }
    if text.ends_with('.') || text.ends_with(' ') {
        return Err(NameErrorReason::TrailingDotOrSpace);
    }
    if text.contains('/') || text.contains('\\') {
        return Err(NameErrorReason::PathSeparator);
    }
    if text.contains(':') {
        return Err(NameErrorReason::Colon);
    }
    if is_windows_device_name(text) {
        return Err(NameErrorReason::WindowsDeviceName);
    }
    if text.chars().any(is_invalid_path_char) {
        return Err(NameErrorReason::InvalidCharacter);
    }
    Ok(())
}

/// Validate a UTF-8 relative path (spec §3.2).
pub fn validate_relative_path(path: &str) -> Result<(), PathErrorReason> {
    if path.is_empty() {
        return Err(PathErrorReason::Empty);
    }
    if path.starts_with('/') {
        return Err(PathErrorReason::Absolute);
    }
    if path.contains('\\') {
        return Err(PathErrorReason::Backslash);
    }

    for (index, component) in path.split('/').enumerate() {
        if component.is_empty() {
            return Err(PathErrorReason::EmptyComponent);
        }
        match component {
            "." => return Err(PathErrorReason::CurrentDirectory),
            ".." => return Err(PathErrorReason::ParentTraversal),
            _ => {}
        }
        if component.ends_with('.') || component.ends_with(' ') {
            return Err(PathErrorReason::TrailingDotOrSpace);
        }
        if let Some(colon) = component.find(':') {
            if index == 0
                && colon == 1
                && component.starts_with(|byte: char| byte.is_ascii_alphabetic())
            {
                return Err(PathErrorReason::DriveLetter);
            }
            return Err(PathErrorReason::AlternateDataStream);
        }
        if is_windows_device_name(component) {
            return Err(PathErrorReason::WindowsDeviceName);
        }
        if component.chars().any(is_invalid_path_char) {
            return Err(PathErrorReason::InvalidCharacter);
        }
    }

    Ok(())
}

/// Trim a trailing `/` from a ZIP directory entry name.
pub fn trim_dir_suffix(name: &str) -> &str {
    name.strip_suffix('/').unwrap_or(name)
}

/// Structured failure of [`backfill_scalar`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BackfillError {
    /// The document is not valid UTF-8.
    InvalidUtf8,
    /// The target scalar was not found, or was found more than once.
    NotFound {
        /// Dotted path of the target scalar.
        key: String,
        /// Number of matching lines.
        matches: usize,
    },
}

impl BackfillError {
    /// Machine readable reason code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidUtf8 => "manifest.backfill_utf8",
            Self::NotFound { .. } => "manifest.backfill_key",
        }
    }

    /// Spec chapter this rule comes from.
    pub const fn spec_ref(&self) -> &'static str {
        "§8.2"
    }
}

impl std::fmt::Display for BackfillError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

pub(crate) fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Replace one YAML scalar in place, preserving comments and layout
/// (spec §8.2 rule 6).
///
/// `key_path` is the chain of mapping keys leading to the scalar
/// (`patchInfo` → `replacements` → `rwr_game.exe` → `patchedSectionFingerprint`)
/// and `value` replaces the scalar after the `key:`. The mapping indentation,
/// the key text, the whitespace around the value, any trailing `#` comment and
/// the line ending are kept, so the rewritten document stays byte-identical
/// outside the replaced scalar. The scalar must live on the same line as its
/// key and must be a plain or quoted scalar; anything else is reported as
/// [`BackfillError::NotFound`] instead of being guessed at.
pub fn backfill_scalar(
    text: &str,
    key_path: &[&str],
    value: &str,
) -> Result<String, BackfillError> {
    if key_path.is_empty() {
        return Err(BackfillError::NotFound {
            key: String::new(),
            matches: 0,
        });
    }
    let target = key_path[key_path.len() - 1];
    let mut rewritten = String::with_capacity(text.len() + 64);
    let mut ancestors: Vec<(usize, String)> = Vec::new();
    let mut matches = 0usize;
    let mut in_block_scalar = false;
    let mut block_indent = 0usize;

    for line in text.split_inclusive('\n') {
        let ending = line_ending(line);
        let content = &line[..line.len() - ending.len()];
        let trimmed = content.trim_start();
        let indent = indent_of(content);
        if in_block_scalar && (trimmed.is_empty() || indent > block_indent) {
            rewritten.push_str(line);
            continue;
        }
        in_block_scalar = false;
        if trimmed.is_empty() || trimmed.starts_with('#') {
            rewritten.push_str(line);
            continue;
        }

        let (key, colon, rest) = match split_key(trimmed) {
            Some(parts) => parts,
            None => {
                rewritten.push_str(line);
                continue;
            }
        };
        while ancestors
            .last()
            .is_some_and(|(ancestor_indent, _)| *ancestor_indent >= indent)
        {
            ancestors.pop();
        }
        let matches_path = ancestors.len() + 1 == key_path.len()
            && ancestors
                .iter()
                .zip(key_path)
                .all(|((_, actual), expected)| actual == expected)
            && key == target;
        if matches_path {
            let (pre, old, tail) = split_scalar(rest);
            if old.is_empty() || old.starts_with('|') || old.starts_with('>') {
                // A block scalar is not a value on this line: refuse instead
                // of corrupting the document.
                return Err(BackfillError::NotFound {
                    key: key_path.join("."),
                    matches: 0,
                });
            }
            matches += 1;
            let head = content.len() - trimmed.len() + colon + 1;
            rewritten.push_str(&content[..head]);
            rewritten.push_str(pre);
            rewritten.push_str(value);
            rewritten.push_str(tail);
            rewritten.push_str(ending);
            continue;
        }
        let (_, old, _) = split_scalar(rest);
        if old.is_empty() {
            ancestors.push((indent, key.to_string()));
        } else if old.starts_with('|') || old.starts_with('>') {
            in_block_scalar = true;
            block_indent = indent;
        }
        rewritten.push_str(line);
    }

    if matches != 1 {
        return Err(BackfillError::NotFound {
            key: key_path.join("."),
            matches,
        });
    }
    Ok(rewritten)
}

/// Backfill `patchInfo.replacements.<exe>.patchedSectionFingerprint` after a
/// patch is written (spec §8.2 rule 6). The rest of the document, including
/// comments and blank lines, is preserved.
pub fn backfill_patched_section_fingerprint(
    manifest_bytes: &[u8],
    exe_name: &str,
    fingerprint: &Sha256Hex,
) -> Result<Vec<u8>, BackfillError> {
    let text = std::str::from_utf8(manifest_bytes).map_err(|_| BackfillError::InvalidUtf8)?;
    let updated = backfill_scalar(
        text,
        &[
            "patchInfo",
            "replacements",
            exe_name,
            "patchedSectionFingerprint",
        ],
        &fingerprint.to_string(),
    )?;
    Ok(updated.into_bytes())
}

/// Split `key: value` at the first `:` outside quotes; `None` for sequence
/// items, plain scalars and keys that are not simple identifiers. Returns the
/// trimmed key, the index of the `:` and the text after it.
fn split_key(trimmed: &str) -> Option<(&str, usize, &str)> {
    if trimmed.starts_with('-') {
        return None;
    }
    let bytes = trimmed.as_bytes();
    let mut quote = 0u8;
    for (index, byte) in bytes.iter().enumerate() {
        match byte {
            b'\'' | b'"' if quote == 0 => quote = *byte,
            b'\'' | b'"' if quote == *byte => quote = 0,
            b':' if quote == 0 => {
                let key = trimmed[..index].trim_end();
                if key.is_empty() {
                    return None;
                }
                return Some((key, index, &trimmed[index + 1..]));
            }
            _ => {}
        }
    }
    None
}

/// Split the text after `key:` into the whitespace before the scalar, the
/// scalar itself and the tail after it (trailing whitespace plus any `#`
/// comment).
fn split_scalar(rest: &str) -> (&str, &str, &str) {
    let trimmed = rest.trim_start();
    let pre_len = rest.len() - trimmed.len();
    let scalar_len = match trimmed.as_bytes().first() {
        Some(quote @ (b'\'' | b'"')) => trimmed
            .as_bytes()
            .iter()
            .skip(1)
            .position(|byte| byte == quote)
            .map(|index| index + 2)
            .unwrap_or(trimmed.len()),
        _ => trimmed
            .find(|character: char| character.is_whitespace() || character == '#')
            .unwrap_or(trimmed.len()),
    };
    (
        &rest[..pre_len],
        &rest[pre_len..pre_len + scalar_len],
        &rest[pre_len + scalar_len..],
    )
}

fn line_ending(line: &str) -> &str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else if line.ends_with('\r') {
        "\r"
    } else {
        ""
    }
}

const fn is_invalid_path_char(character: char) -> bool {
    match character {
        '<' | '>' | '"' | '|' | '?' | '*' => true,
        value if (value as u32) < 0x20 => true,
        value if value as u32 == 0x7f => true,
        _ => false,
    }
}

fn is_windows_device_name(component: &str) -> bool {
    let base = component.split('.').next().unwrap_or(component);
    let upper = base.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "CLOCK$"
            | "CONIN$"
            | "CONOUT$"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Parse `manifest.yaml` bytes (UTF-8 without BOM).
pub fn parse_manifest_bytes(bytes: &[u8]) -> Result<Manifest, ManifestError> {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return Err(ManifestError::Bom);
    }
    let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::InvalidUtf8)?;
    parse_manifest_str(text)
}

/// Parse `manifest.yaml` text.
pub fn parse_manifest_str(text: &str) -> Result<Manifest, ManifestError> {
    let root = parse_yaml_document(text)?;
    Manifest::from_node(&root)
}

/// YAML node tree produced by the event walk.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Node {
    Scalar { value: String, plain: bool },
    Sequence(Vec<Node>),
    Mapping(Vec<(String, Node)>),
}

#[derive(Default)]
struct NodeBuilder {
    stack: Vec<Frame>,
    roots: Vec<Node>,
    documents: usize,
    has_alias: bool,
    has_anchor: bool,
    has_tag: bool,
    non_scalar_key: bool,
}

enum Frame {
    Sequence(Vec<Node>),
    Mapping {
        entries: Vec<(String, Node)>,
        pending_key: Option<String>,
    },
}

impl NodeBuilder {
    fn note_anchor_tag(&mut self, anchor: usize, tag: Option<Tag>) {
        if anchor != 0 {
            self.has_anchor = true;
        }
        if tag.is_some() {
            self.has_tag = true;
        }
    }

    fn attach(&mut self, node: Node) {
        match self.stack.last_mut() {
            None => self.roots.push(node),
            Some(Frame::Sequence(items)) => items.push(node),
            Some(Frame::Mapping {
                entries,
                pending_key,
            }) => {
                if let Some(key) = pending_key.take() {
                    entries.push((key, node));
                } else if let Node::Scalar { value: key, .. } = node {
                    *pending_key = Some(key);
                } else {
                    // Non-scalar keys are rejected, but the tree must stay well
                    // formed so the value can still be attached.
                    self.non_scalar_key = true;
                    *pending_key = Some("<non-scalar-key>".to_string());
                }
            }
        }
    }
}

impl MarkedEventReceiver for NodeBuilder {
    fn on_event(&mut self, event: Event, _marker: Marker) {
        match event {
            Event::Nothing | Event::StreamStart | Event::StreamEnd | Event::DocumentEnd => {}
            Event::DocumentStart => {
                self.documents += 1;
            }
            Event::Alias(_) => {
                self.has_alias = true;
                // Keep the tree well formed; the alias flag rejects it later.
                self.attach(Node::Scalar {
                    value: "<alias>".to_string(),
                    plain: true,
                });
            }
            Event::Scalar(value, style, anchor, tag) => {
                self.note_anchor_tag(anchor, tag);
                self.attach(Node::Scalar {
                    value,
                    plain: matches!(style, TScalarStyle::Plain),
                });
            }
            Event::SequenceStart(anchor, tag) => {
                self.note_anchor_tag(anchor, tag);
                self.stack.push(Frame::Sequence(Vec::new()));
            }
            Event::SequenceEnd => {
                if let Some(Frame::Sequence(items)) = self.stack.pop() {
                    self.attach(Node::Sequence(items));
                }
            }
            Event::MappingStart(anchor, tag) => {
                self.note_anchor_tag(anchor, tag);
                self.stack.push(Frame::Mapping {
                    entries: Vec::new(),
                    pending_key: None,
                });
            }
            Event::MappingEnd => {
                if let Some(Frame::Mapping {
                    entries,
                    pending_key,
                }) = self.stack.pop()
                {
                    debug_assert!(pending_key.is_none());
                    self.attach(Node::Mapping(entries));
                }
            }
        }
    }
}

fn parse_yaml_document(text: &str) -> Result<Node, ManifestError> {
    let mut builder = NodeBuilder::default();
    let mut parser = Parser::new_from_str(text);
    parser
        .load(&mut builder, true)
        .map_err(|error| ManifestError::YamlSyntax {
            message: error.to_string(),
        })?;

    if builder.has_alias {
        return Err(ManifestError::AliasNotAllowed);
    }
    if builder.has_anchor {
        return Err(ManifestError::AnchorNotAllowed);
    }
    if builder.has_tag {
        return Err(ManifestError::CustomTagNotAllowed);
    }
    if builder.non_scalar_key {
        return Err(ManifestError::NonScalarKey);
    }
    if builder.documents == 0 {
        return Err(ManifestError::NoDocument);
    }
    if builder.documents > 1 {
        return Err(ManifestError::MultipleDocuments {
            count: builder.documents,
        });
    }
    if builder.roots.len() != 1 {
        return Err(ManifestError::NoDocument);
    }

    let root = builder.roots.pop().expect("checked above");
    check_duplicate_keys(&root)?;
    Ok(root)
}

fn check_duplicate_keys(node: &Node) -> Result<(), ManifestError> {
    match node {
        Node::Scalar { .. } => Ok(()),
        Node::Sequence(items) => {
            for item in items {
                check_duplicate_keys(item)?;
            }
            Ok(())
        }
        Node::Mapping(entries) => {
            let mut seen: HashSet<&str> = HashSet::new();
            for (key, value) in entries {
                if !seen.insert(key.as_str()) {
                    return Err(ManifestError::DuplicateKey { key: key.clone() });
                }
                check_duplicate_keys(value)?;
            }
            Ok(())
        }
    }
}

type Mapping<'a> = &'a [(String, Node)];

fn expect_mapping<'a>(node: &'a Node, field: &str) -> Result<Mapping<'a>, ManifestError> {
    match node {
        Node::Mapping(entries) => Ok(entries),
        _ => Err(ManifestError::InvalidType {
            field: field.to_string(),
            expected: "mapping",
        }),
    }
}

fn expect_sequence<'a>(node: &'a Node, field: &str) -> Result<&'a [Node], ManifestError> {
    match node {
        Node::Sequence(items) => Ok(items),
        _ => Err(ManifestError::InvalidType {
            field: field.to_string(),
            expected: "sequence",
        }),
    }
}

fn expect_scalar<'a>(node: &'a Node, field: &str) -> Result<&'a str, ManifestError> {
    match node {
        Node::Scalar { value, .. } => Ok(value),
        _ => Err(ManifestError::InvalidType {
            field: field.to_string(),
            expected: "string",
        }),
    }
}

fn get<'a>(entries: Mapping<'a>, key: &str) -> Option<&'a Node> {
    entries
        .iter()
        .find(|(name, _)| name == key)
        .map(|(_, node)| node)
}

fn require<'a>(
    entries: Mapping<'a>,
    key: &'static str,
    field: &str,
) -> Result<&'a Node, ManifestError> {
    get(entries, key).ok_or_else(|| ManifestError::MissingField {
        field: field.to_string(),
    })
}

/// Lenient field validation (user feedback): unknown fields are ignored, not
/// rejected — forward-compatible with future manifest extensions. Known
/// optional metadata like `description` is parsed fail-soft. Structural
/// validation (required fields, types, values) stays strict; only the
/// unknown-key rule was relaxed, so `ManifestError::UnknownField` is now
/// unreachable from parsing.
fn parse_sha256(node: &Node, field: &str) -> Result<Sha256Hex, ManifestError> {
    let value = expect_scalar(node, field)?;
    Sha256Hex::parse(value).ok_or_else(|| ManifestError::InvalidSha256 {
        field: field.to_string(),
        value: value.to_string(),
    })
}

fn parse_version(node: &Node, field: &str) -> Result<StrictVersion, ManifestError> {
    let value = expect_scalar(node, field)?;
    StrictVersion::parse(value).map_err(|source| ManifestError::InvalidVersion {
        field: field.to_string(),
        source,
    })
}

fn parse_range(node: &Node, field: &str) -> Result<VersionRange, ManifestError> {
    let value = expect_scalar(node, field)?;
    VersionRange::parse(value).map_err(|source| ManifestError::InvalidVersionRange {
        field: field.to_string(),
        source,
    })
}

fn parse_name(node: &Node, field: &str) -> Result<String, ManifestError> {
    let value = expect_scalar(node, field)?.to_string();
    validate_name(&value).map_err(|reason| ManifestError::InvalidName {
        name: value.clone(),
        reason,
    })?;
    Ok(value)
}

fn parse_relative_path(node: &Node, field: &str) -> Result<String, ManifestError> {
    let value = expect_scalar(node, field)?.to_string();
    validate_relative_path(&value).map_err(|reason| ManifestError::InvalidPath {
        field: field.to_string(),
        path: value.clone(),
        reason,
    })?;
    Ok(value)
}

fn parse_u32_strict(node: &Node, field: &str) -> Result<u32, ManifestError> {
    let value = expect_scalar(node, field)?;
    parse_decimal_u32(value).ok_or_else(|| ManifestError::InvalidType {
        field: field.to_string(),
        expected: "u32",
    })
}

fn parse_decimal_u32(value: &str) -> Option<u32> {
    if value.is_empty() {
        return None;
    }
    if value.len() > 1 && value.starts_with('0') {
        return None;
    }
    if !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse::<u32>().ok()
}

fn parse_u64_strict(node: &Node, field: &str) -> Result<u64, ManifestError> {
    let value = expect_scalar(node, field)?;
    if value.is_empty()
        || !value.bytes().all(|byte| byte.is_ascii_digit())
        || (value.len() > 1 && value.starts_with('0'))
    {
        return Err(ManifestError::InvalidType {
            field: field.to_string(),
            expected: "u64",
        });
    }
    value
        .parse::<u64>()
        .map_err(|_| ManifestError::InvalidType {
            field: field.to_string(),
            expected: "u64",
        })
}

fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    path.strip_prefix(dir)?.strip_prefix('/')
}

fn validate_source_path(
    section: FileSection,
    path: &str,
    field: &str,
) -> Result<(), ManifestError> {
    let invalid = |expected: &'static str| ManifestError::InvalidSourcePath {
        field: field.to_string(),
        path: path.to_string(),
        expected,
    };

    match section {
        FileSection::Plugin => {
            let rest = strip_dir(path, "payload/plugin").ok_or(invalid("payload/plugin/"))?;
            if rest.is_empty() || rest.contains('/') {
                return Err(invalid("payload/plugin/"));
            }
        }
        FileSection::Config => {
            let rest = strip_dir(path, "payload/config").ok_or(invalid("payload/config/"))?;
            if rest.is_empty() || rest.contains('/') {
                return Err(invalid("payload/config/"));
            }
        }
        FileSection::GameFiles => {
            let rest =
                strip_dir(path, "payload/game_files").ok_or(invalid("payload/game_files/"))?;
            if rest.is_empty() {
                return Err(invalid("payload/game_files/"));
            }
        }
    }
    Ok(())
}

fn validate_target(
    section: FileSection,
    manifest: &ManifestDraft,
    target: &str,
    field: &str,
) -> Result<(), ManifestError> {
    let invalid = |reason: TargetErrorReason| ManifestError::InvalidTarget {
        field: field.to_string(),
        target: target.to_string(),
        reason,
    };

    match section {
        FileSection::Plugin | FileSection::Config => {
            let root = manifest.target_root(section);
            if target == root {
                return Err(invalid(TargetErrorReason::DirectoryTarget));
            }
            let rest = strip_dir(target, &root).ok_or_else(|| {
                invalid(match section {
                    FileSection::Plugin => TargetErrorReason::OutsidePluginDir,
                    _ => TargetErrorReason::OutsideConfigDir,
                })
            })?;
            if rest.is_empty() {
                return Err(invalid(TargetErrorReason::DirectoryTarget));
            }
        }
        FileSection::GameFiles => {
            validate_game_file_target(target).map_err(invalid)?;
        }
    }
    Ok(())
}

fn validate_game_file_target(target: &str) -> Result<(), TargetErrorReason> {
    let first = target.split('/').next().unwrap_or(target);
    let first_lower = first.to_lowercase();
    match first_lower.as_str() {
        "rwr_game.exe" | "ogre_init.cfg" | "plugins.yaml" => {
            return Err(TargetErrorReason::ReservedGameFile);
        }
        ".rext-manager" | "rextplugins" | "rextcore" => {
            return Err(TargetErrorReason::ManagedDirectory);
        }
        _ => {}
    }
    Ok(())
}

/// Name information gathered before `files` validation.
struct ManifestDraft {
    kind: ManifestKind,
    name: String,
}

impl ManifestDraft {
    fn target_root(&self, section: FileSection) -> String {
        match section {
            FileSection::Plugin => match self.kind {
                ManifestKind::Core => "RExtPlugins/RExtCore".to_string(),
                ManifestKind::Plugin => {
                    format!("RExtPlugins/SubPlugins/{}", self.name)
                }
            },
            FileSection::Config => format!("RExtPlugins/Configs/{}", self.name),
            FileSection::GameFiles => unreachable!("gameFiles has no fixed root"),
        }
    }
}

fn parse_file_entry(
    node: &Node,
    section: FileSection,
    index: usize,
    draft: &ManifestDraft,
) -> Result<(FileEntry, String, String), ManifestError> {
    let field_prefix = format!("files.{}[{index}]", section.as_str());
    let entries = expect_mapping(node, &field_prefix)?;

    let path_field = format!("{field_prefix}.path");
    let target_field = format!("{field_prefix}.target");
    let sha256_field = format!("{field_prefix}.sha256");

    let path = parse_relative_path(require(entries, "path", &path_field)?, &path_field)?;
    validate_source_path(section, &path, &path_field)?;

    let target = parse_relative_path(require(entries, "target", &target_field)?, &target_field)?;
    validate_target(section, draft, &target, &target_field)?;

    let sha256 = parse_sha256(require(entries, "sha256", &sha256_field)?, &sha256_field)?;

    Ok((
        FileEntry {
            path,
            target,
            sha256,
        },
        path_field,
        target_field,
    ))
}

/// `(field, value)` pairs collected for duplicate / case collision checks.
type FieldLocations = Vec<(String, String)>;

fn parse_file_section(
    entries: Mapping<'_>,
    key: &'static str,
    section: FileSection,
    draft: &ManifestDraft,
) -> Result<(Vec<FileEntry>, FieldLocations), ManifestError> {
    let mut files = Vec::new();
    let mut locations = Vec::new();
    let Some(node) = get(entries, key) else {
        return Ok((files, locations));
    };
    let field = format!("files.{key}");
    let items = expect_sequence(node, &field)?;
    for (index, item) in items.iter().enumerate() {
        let (entry, path_field, target_field) = parse_file_entry(item, section, index, draft)?;
        locations.push((path_field, entry.path.clone()));
        locations.push((target_field, entry.target.clone()));
        files.push(entry);
    }
    Ok((files, locations))
}

fn ensure_unique_entries(entries: FieldLocations) -> Result<(), ManifestError> {
    for first in 0..entries.len() {
        for second in (first + 1)..entries.len() {
            let (first_field, first_value) = &entries[first];
            let (second_field, second_value) = &entries[second];
            if first_value.to_lowercase() != second_value.to_lowercase() {
                continue;
            }
            if first_value == second_value {
                return Err(ManifestError::DuplicateFileEntry {
                    field: second_field.clone(),
                    value: second_value.clone(),
                });
            }
            return Err(ManifestError::FileCaseCollision {
                first_field: first_field.clone(),
                first: first_value.clone(),
                second_field: second_field.clone(),
                second: second_value.clone(),
            });
        }
    }
    Ok(())
}

fn parse_patch_info(node: &Node) -> Result<PatchInfo, ManifestError> {
    let entries = expect_mapping(node, "patchInfo")?;

    let protocol_node = require(entries, "patchProtocol", "patchInfo.patchProtocol")?;
    let patch_protocol = parse_u32_strict(protocol_node, "patchInfo.patchProtocol")?;
    if patch_protocol != 1 {
        return Err(ManifestError::UnsupportedPatchProtocol {
            found: patch_protocol.to_string(),
        });
    }

    let replacements_node = require(entries, "replacements", "patchInfo.replacements")?;
    let replacement_entries = expect_mapping(replacements_node, "patchInfo.replacements")?;
    let mut replacements = Vec::new();
    for (exe_name, value) in replacement_entries {
        validate_name(exe_name).map_err(|reason| ManifestError::InvalidName {
            name: exe_name.clone(),
            reason,
        })?;
        let prefix = format!("patchInfo.replacements.{exe_name}");
        let value_entries = expect_mapping(value, &prefix)?;

        let fingerprint_field = format!("{prefix}.patchedSectionFingerprint");
        let fingerprint_node = require(
            value_entries,
            "patchedSectionFingerprint",
            &fingerprint_field,
        )?;
        let patched_section_fingerprint = match expect_scalar(fingerprint_node, &fingerprint_field)?
        {
            "" | "null" | "Null" | "NULL" | "~" => None,
            value => Some(
                Sha256Hex::parse(value).ok_or_else(|| ManifestError::InvalidSha256 {
                    field: fingerprint_field.clone(),
                    value: value.to_string(),
                })?,
            ),
        };

        let writes_field = format!("{prefix}.writes");
        let writes_node = require(value_entries, "writes", &writes_field)?;
        let mut writes = Vec::new();
        for (index, item) in expect_sequence(writes_node, &writes_field)?
            .iter()
            .enumerate()
        {
            let item_prefix = format!("{writes_field}[{index}]");
            let item_entries = expect_mapping(item, &item_prefix)?;

            let foa_field = format!("{item_prefix}.foa");
            let bytes_field = format!("{item_prefix}.bytes");
            let foa = parse_u64_strict(require(item_entries, "foa", &foa_field)?, &foa_field)?;
            let bytes_value =
                expect_scalar(require(item_entries, "bytes", &bytes_field)?, &bytes_field)?;
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(bytes_value)
                .map_err(|_| ManifestError::InvalidBase64 {
                    field: bytes_field.clone(),
                })?;
            if bytes.is_empty() {
                // Spec §8.2 rule 2: a replacement write must not decode to zero bytes.
                return Err(ManifestError::EmptyPatchWriteBytes {
                    field: bytes_field.clone(),
                });
            }
            writes.push(PatchWrite { foa, bytes });
        }

        replacements.push((
            exe_name.clone(),
            PatchReplacement {
                patched_section_fingerprint,
                writes,
            },
        ));
    }

    Ok(PatchInfo {
        patch_protocol,
        replacements,
    })
}

impl Manifest {
    fn from_node(root: &Node) -> Result<Self, ManifestError> {
        let entries = match root {
            Node::Mapping(entries) => entries,
            Node::Scalar { .. } | Node::Sequence(_) => return Err(ManifestError::RootNotMapping),
        };

        let schema_version = {
            let node = require(entries, "schemaVersion", "schemaVersion")?;
            let value = expect_scalar(node, "schemaVersion")?;
            if parse_decimal_u32(value) != Some(1) {
                return Err(ManifestError::UnsupportedSchemaVersion {
                    found: value.to_string(),
                });
            }
            1u32
        };

        let kind = {
            let node = require(entries, "kind", "kind")?;
            let value = expect_scalar(node, "kind")?;
            ManifestKind::parse(value).ok_or_else(|| ManifestError::InvalidKind {
                found: value.to_string(),
            })?
        };

        let name = parse_name(require(entries, "name", "name")?, "name")?;
        let version = parse_version(require(entries, "version", "version")?, "version")?;
        let rextcore_compat_version = parse_version(
            require(entries, "rextcoreCompatVersion", "rextcoreCompatVersion")?,
            "rextcoreCompatVersion",
        )?;
        let entry_dll = parse_name(require(entries, "entryDll", "entryDll")?, "entryDll")?;

        let preview = match get(entries, "preview") {
            None => None,
            Some(node) => {
                let value = expect_scalar(node, "preview")?;
                validate_name(value).map_err(|reason| ManifestError::InvalidPreview {
                    preview: value.to_string(),
                    reason,
                })?;
                if value.eq_ignore_ascii_case("manifest.yaml") {
                    return Err(ManifestError::PreviewNameConflict {
                        preview: value.to_string(),
                    });
                }
                Some(value.to_string())
            }
        };

        // Optional, fail-soft metadata: unexpected shapes never reject a package.
        let description = get(entries, "description").and_then(parse_description);

        let original_info =
            parse_original_info(require(entries, "originalInfo", "originalInfo")?, kind)?;

        let patch_info = match get(entries, "patchInfo") {
            None => None,
            Some(node) => {
                if !matches!(kind, ManifestKind::Core) {
                    return Err(ManifestError::PatchInfoNotAllowed);
                }
                Some(parse_patch_info(node)?)
            }
        };

        let dependencies = match get(entries, "dependencies") {
            None => Vec::new(),
            Some(node) => {
                let dep_entries = expect_mapping(node, "dependencies")?;
                let mut dependencies = Vec::new();
                for (dep_name, value) in dep_entries {
                    validate_name(dep_name).map_err(|reason| ManifestError::InvalidName {
                        name: dep_name.clone(),
                        reason,
                    })?;
                    let field = format!("dependencies.{dep_name}");
                    dependencies.push((dep_name.clone(), parse_range(value, &field)?));
                }
                dependencies.sort_by(|first, second| first.0.cmp(&second.0));
                dependencies
            }
        };

        let conflicts = match get(entries, "conflicts") {
            None => Vec::new(),
            Some(node) => {
                let field = "conflicts";
                let items = expect_sequence(node, field)?;
                let mut conflicts = Vec::new();
                for (index, item) in items.iter().enumerate() {
                    let prefix = format!("{field}[{index}]");
                    let item_entries = expect_mapping(item, &prefix)?;
                    conflicts.push(Conflict {
                        name: parse_name(
                            require(item_entries, "name", &format!("{prefix}.name"))?,
                            &format!("{prefix}.name"),
                        )?,
                        version: parse_range(
                            require(item_entries, "version", &format!("{prefix}.version"))?,
                            &format!("{prefix}.version"),
                        )?,
                    });
                }
                conflicts
            }
        };

        let files_node = require(entries, "files", "files")?;
        let file_entries = expect_mapping(files_node, "files")?;

        let draft = ManifestDraft {
            kind,
            name: name.clone(),
        };
        let (plugin, mut locations) =
            parse_file_section(file_entries, "plugin", FileSection::Plugin, &draft)?;
        let (game_files, game_locations) =
            parse_file_section(file_entries, "gameFiles", FileSection::GameFiles, &draft)?;
        let (config, config_locations) =
            parse_file_section(file_entries, "config", FileSection::Config, &draft)?;
        locations.extend(game_locations);
        locations.extend(config_locations);
        ensure_unique_entries(locations)?;

        let files = FileSections {
            plugin,
            game_files,
            config,
        };

        // `entryDll` must be a file directly in `payload/plugin/` and must be
        // installed into the plugin code directory (spec §6.2).
        let entry_path = format!("payload/plugin/{entry_dll}");
        let expected_target = format!("{}/{entry_dll}", draft.target_root(FileSection::Plugin));
        let entry = files
            .all()
            .find(|(section, entry)| *section == FileSection::Plugin && entry.path == entry_path)
            .map(|(_, entry)| entry)
            .ok_or_else(|| ManifestError::EntryDllNotInPayload {
                entry_dll: entry_dll.clone(),
            })?;
        if entry.target != expected_target {
            return Err(ManifestError::EntryDllTargetMismatch {
                entry_dll: entry_dll.clone(),
                target: entry.target.clone(),
                expected: expected_target,
            });
        }

        Ok(Self {
            schema_version,
            kind,
            name,
            version,
            rextcore_compat_version,
            entry_dll,
            preview,
            description,
            original_info,
            patch_info,
            dependencies,
            conflicts,
            files,
        })
    }
}

/// Maximum aggregate UTF-8 bytes retained for optional manifest `description`
/// (including locale keys) so Workshop scans stay memory-bounded.
const MAX_DESCRIPTION_BYTES: usize = 4096;

fn parse_description(node: &Node) -> Option<ManifestDescription> {
    match node {
        Node::Scalar { value, plain } => {
            let text = normalize_description_text(value, *plain)?;
            (text.len() <= MAX_DESCRIPTION_BYTES).then_some(ManifestDescription::Text(text))
        }
        Node::Mapping(entries) => {
            let mut map = BTreeMap::new();
            let mut total_bytes = 0usize;
            for (locale, value) in entries {
                let key = locale.trim();
                if key.is_empty() {
                    continue;
                }
                if let Node::Scalar { value: raw, plain } = value {
                    if let Some(text) = normalize_description_text(raw, *plain) {
                        total_bytes = total_bytes
                            .saturating_add(key.len())
                            .saturating_add(text.len());
                        if total_bytes > MAX_DESCRIPTION_BYTES {
                            return None;
                        }
                        map.insert(key.to_string(), text);
                    }
                }
            }
            if map.is_empty() {
                None
            } else {
                Some(ManifestDescription::Localized(map))
            }
        }
        Node::Sequence(_) => None,
    }
}

fn normalize_description_text(raw: &str, plain: bool) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || (plain && matches!(trimmed, "null" | "Null" | "NULL" | "~")) {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn parse_original_info(node: &Node, kind: ManifestKind) -> Result<OriginalInfo, ManifestError> {
    let entries = expect_mapping(node, "originalInfo")?;

    let exe_node = require(entries, "rwr_game.exe", "originalInfo.rwr_game.exe")?;
    let exe_entries = expect_mapping(exe_node, "originalInfo.rwr_game.exe")?;

    // Spec §7.5: sub-plugins only keep the pristine EXE SHA-256, so the
    // informational label is rejected for `kind: plugin` like any unknown field.
    if kind == ManifestKind::Plugin && get(exe_entries, "gameVersionLabel").is_some() {
        return Err(ManifestError::UnknownField {
            field: "originalInfo.rwr_game.exe.gameVersionLabel".to_string(),
        });
    }

    let original_exe_sha256 = parse_sha256(
        require(
            exe_entries,
            "originalExeSha256",
            "originalInfo.rwr_game.exe.originalExeSha256",
        )?,
        "originalInfo.rwr_game.exe.originalExeSha256",
    )?;

    let game_version_label = match get(exe_entries, "gameVersionLabel") {
        None => None,
        Some(node) => {
            let value = expect_scalar(node, "originalInfo.rwr_game.exe.gameVersionLabel")?;
            if value.is_empty() {
                return Err(ManifestError::InvalidType {
                    field: "originalInfo.rwr_game.exe.gameVersionLabel".to_string(),
                    expected: "non-empty string",
                });
            }
            Some(value.to_string())
        }
    };

    Ok(OriginalInfo {
        original_exe_sha256,
        game_version_label,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn plugin_manifest(name: &str) -> String {
        format!(
            "schemaVersion: 1\n\
             kind: plugin\n\
             name: {name}\n\
             version: 1.2.2\n\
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

    fn core_manifest() -> String {
        format!(
            "schemaVersion: 1\n\
             kind: core\n\
             name: RExtCore\n\
             version: 1.2.2\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: RExtCore.dll\n\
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
             \x20 - path: payload/plugin/RExtCore.dll\n\
             \x20   target: RExtPlugins/RExtCore/RExtCore.dll\n\
             \x20   sha256: {SHA}\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        )
    }

    fn parse_error(text: &str) -> ManifestError {
        parse_manifest_str(text).expect_err("expected manifest failure")
    }

    #[test]
    fn rext_manifest_parses_plugin_with_unquoted_versions() {
        let manifest = parse_manifest_str(&plugin_manifest("TestPlugin")).expect("valid");
        assert_eq!(manifest.schema_version, 1);
        assert_eq!(manifest.kind, ManifestKind::Plugin);
        assert!(!manifest.is_core());
        assert_eq!(manifest.name, "TestPlugin");
        assert_eq!(manifest.version, StrictVersion::new(1, 2, 2));
        assert_eq!(
            manifest.rextcore_compat_version,
            StrictVersion::new(1, 0, 0)
        );
        assert_eq!(manifest.entry_dll, "TestPlugin.dll");
        assert!(manifest.preview.is_none());
        assert!(manifest.patch_info.is_none());
        assert_eq!(manifest.plugin_dir(), "RExtPlugins/SubPlugins/TestPlugin");
        assert_eq!(manifest.config_dir(), "RExtPlugins/Configs/TestPlugin");
        assert!(manifest.dependencies.is_empty());
        assert!(manifest.conflicts.is_empty());
        let entry = &manifest.files.plugin[0];
        assert_eq!(entry.path, "payload/plugin/TestPlugin.dll");
        assert_eq!(
            entry.target,
            "RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll"
        );
        assert_eq!(entry.sha256.to_string(), SHA);
        assert!(manifest.files.game_files.is_empty());
        assert!(manifest.files.config.is_empty());
        assert_eq!(manifest.original_info.original_exe_sha256.to_string(), SHA);
    }

    #[test]
    fn rext_manifest_parses_core_with_patch_info() {
        let manifest = parse_manifest_str(&core_manifest()).expect("valid");
        assert_eq!(manifest.kind, ManifestKind::Core);
        assert!(manifest.is_core());
        assert_eq!(manifest.plugin_dir(), "RExtPlugins/RExtCore");
        assert_eq!(
            manifest.original_info.game_version_label.as_deref(),
            Some("1.98.1")
        );
        let patch_info = manifest.patch_info.expect("patchInfo");
        assert_eq!(patch_info.patch_protocol, 1);
        assert_eq!(patch_info.replacements.len(), 1);
        let (exe_name, replacement) = &patch_info.replacements[0];
        assert_eq!(exe_name, "rwr_game.exe");
        assert!(replacement.patched_section_fingerprint.is_none());
        assert_eq!(replacement.writes.len(), 1);
        assert_eq!(replacement.writes[0].foa, 4461440);
        assert_eq!(replacement.writes[0].bytes, vec![0x6b]);
    }

    #[test]
    fn rext_manifest_parses_dependencies_conflicts_and_game_files() {
        let text = format!(
            "schemaVersion: 1\n\
             kind: plugin\n\
             name: TestPlugin\n\
             version: 1.2.2\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: TestPlugin.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA}\n\
             dependencies:\n\
             \x20 UTF8Ext: '>=1.2.2'\n\
             conflicts:\n\
             \x20 - name: IncompatiblePlugin\n\
             \x20   version: '>=1.0.0 <2.0.0'\n\
             files:\n\
             \x20 plugin:\n\
             \x20 - path: payload/plugin/TestPlugin.dll\n\
             \x20   target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll\n\
             \x20   sha256: {SHA}\n\
             \x20 gameFiles:\n\
             \x20 - path: payload/game_files/media/packages/vanilla/font.ttf\n\
             \x20   target: media/packages/vanilla/font.ttf\n\
             \x20   sha256: {SHA}\n\
             \x20 config:\n\
             \x20 - path: payload/config/test.yaml\n\
             \x20   target: RExtPlugins/Configs/TestPlugin/test.yaml\n\
             \x20   sha256: {SHA}\n"
        );

        let manifest = parse_manifest_str(&text).expect("valid");
        assert_eq!(manifest.dependencies.len(), 1);
        assert_eq!(manifest.dependencies[0].0, "UTF8Ext");
        assert!(manifest.dependencies[0]
            .1
            .matches(StrictVersion::new(1, 2, 2)));
        assert!(!manifest.dependencies[0]
            .1
            .matches(StrictVersion::new(1, 2, 1)));
        assert_eq!(manifest.conflicts.len(), 1);
        assert_eq!(manifest.conflicts[0].name, "IncompatiblePlugin");
        assert_eq!(manifest.files.game_files.len(), 1);
        assert_eq!(
            manifest.files.game_files[0].target,
            "media/packages/vanilla/font.ttf"
        );
        assert_eq!(manifest.files.config.len(), 1);
        assert_eq!(
            manifest.files.config[0].target,
            "RExtPlugins/Configs/TestPlugin/test.yaml"
        );
    }

    #[test]
    fn rext_manifest_rejects_patch_info_for_plugin() {
        let text = format!(
            "{}patchInfo:\n  patchProtocol: 1\n  replacements: {{}}\n",
            plugin_manifest("TestPlugin")
        );
        let error = parse_error(&text);
        assert_eq!(error, ManifestError::PatchInfoNotAllowed);
        assert_eq!(error.code(), "manifest.patch_info_not_allowed");
        assert_eq!(error.spec_ref(), "§6.4");
    }

    #[test]
    fn rext_manifest_rejects_uppercase_sha256_and_bad_length() {
        let text = plugin_manifest("TestPlugin").replace(SHA, &SHA.to_uppercase());
        let error = parse_error(&text);
        assert!(matches!(error, ManifestError::InvalidSha256 { .. }));
        assert_eq!(error.code(), "manifest.sha256");

        let text = plugin_manifest("TestPlugin").replace(SHA, &SHA[..63]);
        let error = parse_error(&text);
        assert_eq!(error.code(), "manifest.sha256");
    }

    #[test]
    fn rext_manifest_rejects_path_rules() {
        let cases = [
            (
                "payload/plugin/../evil.dll",
                PathErrorReason::ParentTraversal,
            ),
            ("payload/plugin/./x.dll", PathErrorReason::CurrentDirectory),
            ("payload/plugin//x.dll", PathErrorReason::EmptyComponent),
            ("payload/plugin/C:\\x.dll", PathErrorReason::Backslash),
            ("C:/x.dll", PathErrorReason::DriveLetter),
            ("C:x.dll", PathErrorReason::DriveLetter),
            ("/abs/x.dll", PathErrorReason::Absolute),
            (
                "payload/plugin/x.dll:stream",
                PathErrorReason::AlternateDataStream,
            ),
            ("payload/plugin/CON.dll", PathErrorReason::WindowsDeviceName),
            ("payload/plugin/com1", PathErrorReason::WindowsDeviceName),
            ("payload/plugin/x.dll.", PathErrorReason::TrailingDotOrSpace),
            ("payload/plugin/x.dll ", PathErrorReason::TrailingDotOrSpace),
            ("payload/plugin/x*.dll", PathErrorReason::InvalidCharacter),
        ];
        for (path, reason) in cases {
            // Quoted so YAML preserves trailing spaces and backslashes verbatim.
            let text = plugin_manifest("TestPlugin")
                .replace("payload/plugin/TestPlugin.dll", &format!("'{path}'"));
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidPath {
                    field: "files.plugin[0].path".to_string(),
                    path: path.to_string(),
                    reason,
                },
                "unexpected result for {path:?}"
            );
            assert_eq!(error.code(), "manifest.invalid_path");
        }
    }

    #[test]
    fn rext_manifest_rejects_path_case_collisions() {
        // Two source paths that differ only in letter case.
        let text = plugin_manifest("TestPlugin").replace(
            "  gameFiles: []",
            "  - path: payload/plugin/testplugin.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/lower.dll\n    sha256: {SHA}\n  gameFiles: []"
                .replace("{SHA}", SHA)
                .as_str(),
        );
        let error = parse_error(&text);
        assert!(matches!(error, ManifestError::FileCaseCollision { .. }));
        assert_eq!(error.code(), "manifest.case_collision");
        assert_eq!(error.spec_ref(), "§6.5");

        // Two targets that differ only in letter case.
        let text = plugin_manifest("TestPlugin").replace(
            "  gameFiles: []",
            "  - path: payload/plugin/other.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.DLL\n    sha256: {SHA}\n  gameFiles: []"
                .replace("{SHA}", SHA)
                .as_str(),
        );
        let error = parse_error(&text);
        assert!(matches!(error, ManifestError::FileCaseCollision { .. }));

        // The exact same source path listed twice.
        let text = plugin_manifest("TestPlugin").replace(
            "  gameFiles: []",
            "  - path: payload/plugin/TestPlugin.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/dup.dll\n    sha256: {SHA}\n  gameFiles: []"
                .replace("{SHA}", SHA)
                .as_str(),
        );
        let error = parse_error(&text);
        assert!(matches!(error, ManifestError::DuplicateFileEntry { .. }));
        assert_eq!(error.code(), "manifest.duplicate_file");
    }

    #[test]
    fn rext_manifest_rejects_target_rules() {
        let cases = [
            ("somewhere/evil.dll", TargetErrorReason::OutsidePluginDir),
            (
                "RExtPlugins/SubPlugins/Other/evil.dll",
                TargetErrorReason::OutsidePluginDir,
            ),
            (
                "RExtPlugins/RExtCore/evil.dll",
                TargetErrorReason::OutsidePluginDir,
            ),
            (
                "RExtPlugins/SubPlugins/TestPlugin",
                TargetErrorReason::DirectoryTarget,
            ),
        ];
        for (target, reason) in cases {
            let text = plugin_manifest("TestPlugin")
                .replace("RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll", target);
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidTarget {
                    field: "files.plugin[0].target".to_string(),
                    target: target.to_string(),
                    reason,
                },
                "unexpected result for {target:?}"
            );
            assert_eq!(error.code(), "manifest.invalid_target");
            assert_eq!(error.spec_ref(), "§6.5");
        }

        let config_cases = [
            (
                "RExtPlugins/Configs/Other/test.yaml",
                TargetErrorReason::OutsideConfigDir,
            ),
            (
                "RExtPlugins/Configs/TestPlugin",
                TargetErrorReason::DirectoryTarget,
            ),
        ];
        for (target, reason) in config_cases {
            let text = format!(
                "schemaVersion: 1\nkind: plugin\nname: TestPlugin\nversion: 1.2.2\nrextcoreCompatVersion: 1.0.0\nentryDll: TestPlugin.dll\noriginalInfo:\n  rwr_game.exe:\n    originalExeSha256: {SHA}\nfiles:\n  plugin:\n  - path: payload/plugin/TestPlugin.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll\n    sha256: {SHA}\n  gameFiles: []\n  config:\n  - path: payload/config/test.yaml\n    target: {target}\n    sha256: {SHA}\n"
            );
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidTarget {
                    field: "files.config[0].target".to_string(),
                    target: target.to_string(),
                    reason,
                },
                "unexpected result for {target:?}"
            );
        }
    }

    #[test]
    fn rext_manifest_rejects_reserved_game_file_targets() {
        let reserved = [
            "rwr_game.exe",
            "ogre_init.cfg",
            "plugins.yaml",
            "RWR_GAME.EXE",
        ];
        for target in reserved {
            let text = game_file_manifest(target);
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidTarget {
                    field: "files.gameFiles[0].target".to_string(),
                    target: target.to_string(),
                    reason: TargetErrorReason::ReservedGameFile,
                },
                "unexpected result for {target:?}"
            );
        }

        let managed = [
            ".rext-manager/state.yaml",
            ".rext-manager/journal/entry.json",
            "RExtPlugins/plugins.yaml",
            "RExtPlugins/RExtCore/RExtCore.dll",
            "RExtPlugins/SubPlugins/Other/Other.dll",
            "RExtPlugins/Configs/TestPlugin/x.yaml",
            "RExtCore/RExtCore.dll",
        ];
        for target in managed {
            let text = game_file_manifest(target);
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidTarget {
                    field: "files.gameFiles[0].target".to_string(),
                    target: target.to_string(),
                    reason: TargetErrorReason::ManagedDirectory,
                },
                "unexpected result for {target:?}"
            );
        }

        let text = game_file_manifest("media/packages/vanilla/x.txt");
        assert!(parse_manifest_str(&text).is_ok());
    }

    fn game_file_manifest(target: &str) -> String {
        format!(
            "schemaVersion: 1\nkind: plugin\nname: TestPlugin\nversion: 1.2.2\nrextcoreCompatVersion: 1.0.0\nentryDll: TestPlugin.dll\noriginalInfo:\n  rwr_game.exe:\n    originalExeSha256: {SHA}\nfiles:\n  plugin:\n  - path: payload/plugin/TestPlugin.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll\n    sha256: {SHA}\n  gameFiles:\n  - path: payload/game_files/x.txt\n    target: {target}\n    sha256: {SHA}\n  config: []\n"
        )
    }

    #[test]
    fn rext_manifest_rejects_bad_schema_version_and_kind() {
        for value in ["2", "01", "1.0", "0"] {
            let text = plugin_manifest("TestPlugin")
                .replace("schemaVersion: 1", &format!("schemaVersion: {value}"));
            let error = parse_error(&text);
            assert_eq!(error.code(), "manifest.schema_version");
        }

        let text = plugin_manifest("TestPlugin").replace("kind: plugin", "kind: tool");
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::InvalidKind {
                found: "tool".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.kind");
    }

    #[test]
    fn rext_manifest_rejects_bad_names() {
        let cases = [
            ("", NameErrorReason::Empty),
            ("Bad.", NameErrorReason::TrailingDotOrSpace),
            ("Bad ", NameErrorReason::TrailingDotOrSpace),
            ("a/b", NameErrorReason::PathSeparator),
            ("a\\b", NameErrorReason::PathSeparator),
            ("CON", NameErrorReason::WindowsDeviceName),
            ("com1", NameErrorReason::WindowsDeviceName),
            ("aux", NameErrorReason::WindowsDeviceName),
            ("a:b", NameErrorReason::Colon),
            ("a*b", NameErrorReason::InvalidCharacter),
        ];
        for (name, reason) in cases {
            let text = plugin_manifest("TestPlugin")
                .replace("name: TestPlugin", &format!("name: '{name}'"));
            let error = parse_error(&text);
            assert_eq!(
                error,
                ManifestError::InvalidName {
                    name: name.to_string(),
                    reason,
                },
                "unexpected result for {name:?}"
            );
            assert_eq!(error.code(), "manifest.name");
            assert_eq!(error.spec_ref(), "§6.6");
        }
    }

    #[test]
    fn rext_manifest_rejects_non_strict_versions() {
        for bad in [
            "01.0.0",
            "1.0",
            "1.0.0.0",
            "v1.0.0",
            "1.0.0-beta",
            "4294967296.0.0",
        ] {
            for field in ["version", "rextcoreCompatVersion"] {
                let text = format!(
                    "schemaVersion: 1\n\
                     kind: plugin\n\
                     name: TestPlugin\n\
                     version: {version}\n\
                     rextcoreCompatVersion: {compat}\n\
                     entryDll: TestPlugin.dll\n\
                     originalInfo:\n\
                     \x20 rwr_game.exe:\n\
                     \x20   originalExeSha256: {SHA}\n\
                     files:\n\
                     \x20 plugin:\n\
                     \x20 - path: payload/plugin/TestPlugin.dll\n\
                     \x20   target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll\n\
                     \x20   sha256: {SHA}\n\
                     \x20 gameFiles: []\n\
                     \x20 config: []\n",
                    version = if field == "version" { bad } else { "1.2.2" },
                    compat = if field == "rextcoreCompatVersion" {
                        bad
                    } else {
                        "1.0.0"
                    },
                );
                let error = parse_error(&text);
                assert_eq!(
                    error,
                    ManifestError::InvalidVersion {
                        field: field.to_string(),
                        source: StrictVersion::parse(bad).expect_err("bad version"),
                    },
                    "unexpected result for {field}={bad}"
                );
                assert_eq!(error.code(), "manifest.version");
                assert_eq!(error.spec_ref(), "§7.2");
            }
        }
    }

    #[test]
    fn rext_manifest_rejects_duplicate_keys_alias_anchor_tag_and_multidoc() {
        let error = parse_error(&format!("{}name: Other\n", plugin_manifest("TestPlugin")));
        assert_eq!(error.code(), "manifest.duplicate_key");
        assert_eq!(error.spec_ref(), "§6.1");

        let error = parse_error("schemaVersion: 1\nkind: plugin\nname: &anchor TestPlugin\n");
        assert_eq!(error.code(), "manifest.anchor_not_allowed");

        let error = parse_error(
            "schemaVersion: 1\nkind: plugin\nname: &anchor TestPlugin\naliasRef: *anchor\n",
        );
        assert_eq!(error.code(), "manifest.alias_not_allowed");

        let error = parse_error(
            "schemaVersion: 1\nkind: plugin\nname: &anchor TestPlugin\naliasRef: *missing\n",
        );
        assert!(
            matches!(
                error,
                ManifestError::AliasNotAllowed | ManifestError::YamlSyntax { .. }
            ),
            "unexpected error: {error:?}"
        );

        let error = parse_error("schemaVersion: 1\nkind: !!str plugin\n");
        assert_eq!(error.code(), "manifest.custom_tag_not_allowed");

        let error = parse_error(&format!(
            "{}\n---\n{}\n",
            plugin_manifest("TestPlugin"),
            plugin_manifest("TestPlugin")
        ));
        assert_eq!(error.code(), "manifest.multiple_documents");

        let error = parse_error("");
        assert_eq!(error.code(), "manifest.no_document");
    }

    #[test]
    fn rext_manifest_rejects_bom_and_invalid_utf8() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
        bytes.extend_from_slice(plugin_manifest("TestPlugin").as_bytes());
        let error = parse_manifest_bytes(&bytes).expect_err("rejected");
        assert_eq!(error.code(), "manifest.bom");

        let error = parse_manifest_bytes(&[0xff, 0xfe, 0xfd]).expect_err("rejected");
        assert_eq!(error.code(), "manifest.invalid_utf8");
    }

    #[test]
    /// Optional `description` parses fail-soft (bounded, quoted nulls kept),
    /// unknown fields are ignored, and missing required fields still reject.
    fn rext_manifest_ignores_unknown_and_rejects_missing_fields() {
        // Optional `description` accepts plain text, localized maps, or blank values.
        let missing = parse_manifest_bytes(plugin_manifest("TestPlugin").as_bytes())
            .expect("missing description parses");
        assert_eq!(missing.description, None);

        let text = format!("{}description: My plugin\n", plugin_manifest("TestPlugin"));
        let manifest = parse_manifest_bytes(text.as_bytes()).expect("lenient parse");
        assert_eq!(manifest.name.as_str(), "TestPlugin");
        assert_eq!(
            manifest.description,
            Some(ManifestDescription::Text("My plugin".to_string()))
        );

        let localized = format!(
            "{}description:\n  zh-CN: 中文简介\n  en: English summary\n  fr: \"  \"\n",
            plugin_manifest("TestPlugin")
        );
        assert_eq!(
            parse_manifest_bytes(localized.as_bytes())
                .expect("localized description parses")
                .description,
            Some(ManifestDescription::Localized(BTreeMap::from([
                ("en".to_string(), "English summary".to_string()),
                ("zh-CN".to_string(), "中文简介".to_string()),
            ])))
        );

        let unexpected = format!("{}description:\n  - item\n", plugin_manifest("TestPlugin"));
        assert_eq!(
            parse_manifest_bytes(unexpected.as_bytes())
                .expect("non-map description is ignored")
                .description,
            None
        );

        let plain_null = format!("{}description: null\n", plugin_manifest("TestPlugin"));
        assert_eq!(
            parse_manifest_bytes(plain_null.as_bytes())
                .expect("plain null parses")
                .description,
            None
        );

        let quoted_null = format!("{}description: \"null\"\n", plugin_manifest("TestPlugin"));
        assert_eq!(
            parse_manifest_bytes(quoted_null.as_bytes())
                .expect("quoted null preserved")
                .description,
            Some(ManifestDescription::Text("null".to_string()))
        );

        let quoted_tilde = format!("{}description: '~'\n", plugin_manifest("TestPlugin"));
        assert_eq!(
            parse_manifest_bytes(quoted_tilde.as_bytes())
                .expect("quoted tilde preserved")
                .description,
            Some(ManifestDescription::Text("~".to_string()))
        );

        let oversized = format!(
            "{}description: \"{}\"\n",
            plugin_manifest("TestPlugin"),
            "a".repeat(MAX_DESCRIPTION_BYTES + 1)
        );
        assert_eq!(
            parse_manifest_bytes(oversized.as_bytes())
                .expect("oversized description dropped without rejecting package")
                .description,
            None
        );

        let unknown = format!("{}futureField: value\n", plugin_manifest("TestPlugin"));
        let unknown_manifest = parse_manifest_bytes(unknown.as_bytes()).expect("unknown ignored");
        assert_eq!(unknown_manifest.description, None);

        // The plugin-only `gameVersionLabel` constraint (spec §7.5) still
        // rejects, even though unknown keys in general are ignored.
        let text = plugin_manifest("TestPlugin").replace(
            &format!("originalExeSha256: {SHA}\n"),
            &format!("originalExeSha256: {SHA}\n    gameVersionLabel: 1.98.1\n"),
        );
        let error = parse_error(&text);
        assert_eq!(error.code(), "manifest.unknown_field");

        let text = plugin_manifest("TestPlugin").replace("entryDll: TestPlugin.dll\n", "");
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::MissingField {
                field: "entryDll".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.missing_field");
    }

    #[test]
    fn rext_manifest_rejects_bad_entry_dll_placement() {
        let text = plugin_manifest("TestPlugin")
            .replace(
                "payload/plugin/TestPlugin.dll",
                "payload/plugin/sub/TestPlugin.dll",
            )
            .replace(
                "RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll",
                "RExtPlugins/SubPlugins/TestPlugin/sub/TestPlugin.dll",
            );
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::InvalidSourcePath {
                field: "files.plugin[0].path".to_string(),
                path: "payload/plugin/sub/TestPlugin.dll".to_string(),
                expected: "payload/plugin/",
            }
        );

        let text = plugin_manifest("TestPlugin")
            .replace("payload/plugin/TestPlugin.dll", "payload/plugin/Other.dll");
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::EntryDllNotInPayload {
                entry_dll: "TestPlugin.dll".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.entry_dll");

        let text = plugin_manifest("TestPlugin").replace(
            "RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll",
            "RExtPlugins/SubPlugins/TestPlugin/sub/TestPlugin.dll",
        );
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::EntryDllTargetMismatch {
                entry_dll: "TestPlugin.dll".to_string(),
                target: "RExtPlugins/SubPlugins/TestPlugin/sub/TestPlugin.dll".to_string(),
                expected: "RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll".to_string(),
            }
        );
    }

    #[test]
    fn rext_manifest_rejects_entry_dll_missing_from_files_plugin() {
        // `files.plugin` is empty, so `entryDll: TestPlugin.dll` cannot be
        // resolved to a `payload/plugin/` file (spec §6.2).
        let text = format!(
            "schemaVersion: 1\n\
             kind: plugin\n\
             name: TestPlugin\n\
             version: 1.2.2\n\
             rextcoreCompatVersion: 1.0.0\n\
             entryDll: TestPlugin.dll\n\
             originalInfo:\n\
             \x20 rwr_game.exe:\n\
             \x20   originalExeSha256: {SHA}\n\
             files:\n\
             \x20 plugin: []\n\
             \x20 gameFiles: []\n\
             \x20 config: []\n"
        );
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::EntryDllNotInPayload {
                entry_dll: "TestPlugin.dll".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.entry_dll");
        assert_eq!(error.spec_ref(), "§6.2");
    }

    #[test]
    fn rext_manifest_rejects_invalid_dependency_ranges() {
        for bad in [">=1.2.0-beta", ">=1.2.0+build", "^1.2.3", ""] {
            let text = format!(
                "schemaVersion: 1\nkind: plugin\nname: TestPlugin\nversion: 1.2.2\nrextcoreCompatVersion: 1.0.0\nentryDll: TestPlugin.dll\noriginalInfo:\n  rwr_game.exe:\n    originalExeSha256: {SHA}\ndependencies:\n  UTF8Ext: '{bad}'\nfiles:\n  plugin:\n  - path: payload/plugin/TestPlugin.dll\n    target: RExtPlugins/SubPlugins/TestPlugin/TestPlugin.dll\n    sha256: {SHA}\n  gameFiles: []\n  config: []\n"
            );
            let error = parse_error(&text);
            assert_eq!(error.code(), "manifest.version_range", "for {bad:?}");
            assert_eq!(error.spec_ref(), "§7.4");
        }
    }

    #[test]
    fn rext_manifest_names_conflict_case_insensitively() {
        assert!(names_conflict("UTF8Ext", "utf8ext"));
        assert!(!names_conflict("UTF8Ext", "IMExt"));
    }

    #[test]
    fn rext_manifest_rejects_empty_patch_write_bytes() {
        // `bytes: ''` decodes to zero bytes (spec §8.2 rule 2).
        let text = core_manifest().replace("bytes: aw==", "bytes: ''");
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::EmptyPatchWriteBytes {
                field: "patchInfo.replacements.rwr_game.exe.writes[0].bytes".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.base64_empty");
        assert_eq!(error.spec_ref(), "§8.2");
    }

    #[test]
    fn rext_manifest_preview_conflict_is_case_insensitive() {
        let text = plugin_manifest("TestPlugin").replace(
            "entryDll: TestPlugin.dll",
            "entryDll: TestPlugin.dll\npreview: MANIFEST.YAML",
        );
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::PreviewNameConflict {
                preview: "MANIFEST.YAML".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.preview");
        assert_eq!(error.spec_ref(), "§3.2");
    }

    #[test]
    fn rext_manifest_rejects_game_version_label_for_plugin() {
        // Spec §7.5: sub-plugins only keep the pristine EXE SHA-256.
        let text = plugin_manifest("TestPlugin").replace(
            &format!("originalExeSha256: {SHA}"),
            &format!("originalExeSha256: {SHA}\n\x20   gameVersionLabel: 1.98.1"),
        );
        let error = parse_error(&text);
        assert_eq!(
            error,
            ManifestError::UnknownField {
                field: "originalInfo.rwr_game.exe.gameVersionLabel".to_string()
            }
        );
        assert_eq!(error.code(), "manifest.unknown_field");
        assert_eq!(error.spec_ref(), "§6.2");

        // Core keeps the current behavior: the label is accepted when present…
        let manifest = parse_manifest_str(&core_manifest()).expect("core with label");
        assert_eq!(
            manifest.original_info.game_version_label.as_deref(),
            Some("1.98.1")
        );
        // …and the manifest is still valid without it.
        let without_label = core_manifest().replace("\x20   gameVersionLabel: 1.98.1\n", "");
        let manifest = parse_manifest_str(&without_label).expect("core without label");
        assert_eq!(manifest.original_info.game_version_label, None);
    }

    #[test]
    fn rext_manifest_rejects_sha256_edge_cases() {
        let cases = [
            (String::new(), "empty"),
            (format!("g{}", &SHA[1..]), "non-hex character"),
            (format!("{SHA}a"), "65 characters"),
        ];
        for (value, label) in cases {
            let text = plugin_manifest("TestPlugin").replace(SHA, &value);
            let error = parse_error(&text);
            assert!(
                matches!(error, ManifestError::InvalidSha256 { .. }),
                "unexpected error for {label}: {error:?}"
            );
            assert_eq!(error.code(), "manifest.sha256", "for {label}");
        }
    }

    #[test]
    fn rext_manifest_rejects_non_scalar_yaml_keys() {
        for text in ["[a]: b\n", "{a: b}: c\n"] {
            let error = parse_error(text);
            assert_eq!(
                error,
                ManifestError::NonScalarKey,
                "unexpected error for {text:?}"
            );
            assert_eq!(error.code(), "manifest.non_scalar_key");
            assert_eq!(error.spec_ref(), "§6.1");
        }
    }

    #[test]
    fn rext_manifest_validate_relative_path_rules() {
        assert!(validate_relative_path("payload/plugin/x.dll").is_ok());
        assert!(validate_relative_path("media/a/b.txt").is_ok());
        assert_eq!(
            validate_relative_path("..\\evil"),
            Err(PathErrorReason::Backslash)
        );
        assert_eq!(validate_relative_path(""), Err(PathErrorReason::Empty));
    }

    const FINGERPRINT: &str = "22743f71e8412bfca0d817234bff74abcc53398a0af8f3739280337c82934b27";

    #[test]
    fn rext_manifest_backfill_scalar_replaces_only_the_target_value() {
        let text = core_manifest().replace(
            "patchedSectionFingerprint: null\n",
            "patchedSectionFingerprint: null  # filled by the toolbox\n",
        );
        let out = backfill_scalar(
            &text,
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect("backfill");
        assert_eq!(
            out,
            text.replace(
                "patchedSectionFingerprint: null  # filled by the toolbox",
                &format!("patchedSectionFingerprint: {FINGERPRINT}  # filled by the toolbox")
            )
        );
        // The manifest still parses and reads back the fingerprint.
        let manifest = parse_manifest_str(&out).expect("parse backfilled");
        let replacement = &manifest.patch_info.expect("patchInfo").replacements[0].1;
        assert_eq!(
            replacement
                .patched_section_fingerprint
                .map(|value| value.to_string()),
            Some(FINGERPRINT.to_string())
        );
    }

    #[test]
    fn rext_manifest_backfill_scalar_preserves_crlf_and_quoted_values() {
        let text = "patchInfo:\r\n\
                    \x20 replacements:\r\n\
                    \x20   rwr_game.exe:\r\n\
                    \x20     patchedSectionFingerprint: 'null' # old\r\n";
        let out = backfill_scalar(
            text,
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect("backfill");
        assert_eq!(
            out,
            format!(
                "patchInfo:\r\n\
                 \x20 replacements:\r\n\
                 \x20   rwr_game.exe:\r\n\
                 \x20     patchedSectionFingerprint: {FINGERPRINT} # old\r\n"
            )
        );
    }

    #[test]
    fn rext_manifest_backfill_scalar_reports_missing_and_ambiguous_keys() {
        let error = backfill_scalar(
            "files:\n  gameFiles: []\n",
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect_err("missing key");
        assert_eq!(error.code(), "manifest.backfill_key");
        assert_eq!(error.spec_ref(), "§8.2");

        let twice = "patchInfo:\n\
                     \x20 replacements:\n\
                     \x20   rwr_game.exe:\n\
                     \x20     patchedSectionFingerprint: null\n\
                     \x20     patchedSectionFingerprint: null\n";
        let error = backfill_scalar(
            twice,
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect_err("ambiguous key");
        assert!(matches!(error, BackfillError::NotFound { matches: 2, .. }));

        // A same-named scalar under another exe is not the target.
        let other = "patchInfo:\n\
                     \x20 replacements:\n\
                     \x20   other.exe:\n\
                     \x20     patchedSectionFingerprint: null\n\
                     \x20   rwr_game.exe:\n\
                     \x20     patchedSectionFingerprint: null\n";
        let out = backfill_scalar(
            other,
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect("backfill the right exe");
        assert!(out.contains(&format!("patchedSectionFingerprint: {FINGERPRINT}")));
        assert!(
            out.contains("patchedSectionFingerprint: null"),
            "other.exe must be untouched"
        );
        assert_eq!(
            out.matches(&format!("patchedSectionFingerprint: {FINGERPRINT}"))
                .count(),
            1
        );
    }

    #[test]
    fn rext_manifest_backfill_scalar_rejects_block_scalar_targets() {
        let text = "patchInfo:\n\
                    \x20 replacements:\n\
                    \x20   rwr_game.exe:\n\
                    \x20     patchedSectionFingerprint: |\n\
                    \x20       null\n\
                    \x20     writes: []\n";
        let error = backfill_scalar(
            text,
            &[
                "patchInfo",
                "replacements",
                "rwr_game.exe",
                "patchedSectionFingerprint",
            ],
            FINGERPRINT,
        )
        .expect_err("block scalar target must be rejected");
        assert_eq!(error.code(), "manifest.backfill_key");
        assert_eq!(error.spec_ref(), "§8.2");
    }

    #[test]
    fn rext_manifest_backfill_patched_section_fingerprint_round_trips() {
        let manifest = core_manifest().replace(
            "patchedSectionFingerprint: null",
            "patchedSectionFingerprint: null  # filled after patching",
        );
        let fingerprint = Sha256Hex::parse(FINGERPRINT).expect("fingerprint");
        let bytes =
            backfill_patched_section_fingerprint(manifest.as_bytes(), "rwr_game.exe", &fingerprint)
                .expect("backfill");
        let text = String::from_utf8(bytes).expect("utf-8");
        assert!(!text.contains("patchedSectionFingerprint: null"));
        assert!(text.contains(&format!(
            "patchedSectionFingerprint: {FINGERPRINT}  # filled after patching"
        )));
        let parsed = parse_manifest_str(&text).expect("parse backfilled manifest");
        let replacement = &parsed.patch_info.expect("patchInfo").replacements[0].1;
        assert_eq!(
            replacement
                .patched_section_fingerprint
                .map(|value| value.to_string()),
            Some(FINGERPRINT.to_string())
        );

        let error = backfill_patched_section_fingerprint(b"\xff\xfe", "rwr_game.exe", &fingerprint)
            .expect_err("not utf-8");
        assert_eq!(error.code(), "manifest.backfill_utf8");
    }
}
