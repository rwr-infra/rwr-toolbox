//! `.rextpkg` package structure and hash validation (spec §3.2).
//!
//! Only one archive layer is validated: the root must contain `manifest.yaml`,
//! the optional `preview` image and `payload/`; `payload/` must only contain
//! `plugin/`, `game_files/` and `config/`; every payload file must be listed in
//! `manifest.files` and its SHA-256 must match.

use std::collections::HashMap;
use std::fs::File;
use std::io::{Read, Seek};
use std::path::Path;

use sha2::{Digest, Sha256};
use zip::ZipArchive;

use super::manifest::{
    parse_manifest_bytes, trim_dir_suffix, validate_relative_path, FileEntry, FileSection,
    Manifest, ManifestError, PathErrorReason, Sha256Hex,
};

/// Maximum number of ZIP entries in one package (spec §3.2).
const MAX_ENTRY_COUNT: usize = 10_000;
/// Maximum uncompressed size of a single ZIP entry (spec §3.2).
const MAX_ENTRY_UNCOMPRESSED_SIZE: u64 = 256 * 1024 * 1024;
/// Maximum total uncompressed size of all ZIP entries (spec §3.2).
const MAX_TOTAL_UNCOMPRESSED_SIZE: u64 = 1024 * 1024 * 1024;

/// Structured package validation error: reason code + spec chapter reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackageError {
    /// File system failure while opening / reading the package.
    Io {
        /// What was being read.
        context: String,
        /// Underlying error text.
        message: String,
    },
    /// The file is not a readable ZIP archive.
    Zip {
        /// Underlying error text.
        message: String,
    },
    /// The embedded `manifest.yaml` is invalid.
    Manifest {
        /// Nested manifest error.
        source: ManifestError,
    },
    /// `manifest.yaml` is missing from the package root.
    MissingManifest,
    /// ZIP entry name is not valid UTF-8 (spec §3.2).
    EntryNameEncoding {
        /// Lossy rendering of the offending name.
        name: String,
    },
    /// ZIP entry path violates the path rules (spec §3.2).
    InvalidEntryPath {
        /// Offending entry name.
        name: String,
        /// Why it was rejected.
        reason: PathErrorReason,
    },
    /// Two ZIP entries collide case insensitively (spec §3.2).
    DuplicateEntry {
        /// The colliding name.
        name: String,
    },
    /// Entry at the package root is not `manifest.yaml`, the preview or `payload/`.
    UnexpectedRootEntry {
        /// Offending entry name.
        name: String,
    },
    /// `payload/` contains something other than `plugin/`, `game_files/`, `config/`.
    UnexpectedPayloadDirectory {
        /// Offending entry name.
        name: String,
    },
    /// The declared `preview` file is missing.
    PreviewMissing {
        /// Declared preview file name.
        name: String,
    },
    /// A `manifest.files` entry has no matching payload file.
    MissingPayloadFile {
        /// Manifest `path` value.
        path: String,
    },
    /// A payload file is not listed in `manifest.files`.
    UnlistedPayloadFile {
        /// Offending payload path.
        path: String,
    },
    /// Manifest `path` and ZIP entry differ only in letter case (spec §3.2).
    CaseMismatch {
        /// Manifest `path` value.
        manifest_path: String,
        /// ZIP entry name.
        zip_path: String,
    },
    /// Payload file SHA-256 does not match `manifest.files[].sha256` (spec §6.1).
    HashMismatch {
        /// Payload path.
        path: String,
        /// Expected hash.
        expected: String,
        /// Actual hash.
        actual: String,
    },
    /// The archive has more entries than the protocol allows (spec §3.2).
    EntryCountLimit {
        /// Actual entry count.
        count: usize,
        /// Allowed maximum.
        limit: usize,
    },
    /// A single entry declares more uncompressed bytes than allowed (spec §3.2).
    EntrySizeLimit {
        /// Offending entry name.
        name: String,
        /// Declared uncompressed size.
        size: u64,
        /// Allowed maximum.
        limit: u64,
    },
    /// The archive declares more total uncompressed bytes than allowed (spec §3.2).
    TotalSizeLimit {
        /// Declared total uncompressed size.
        total: u64,
        /// Allowed maximum.
        limit: u64,
    },
}

impl PackageError {
    /// Machine readable reason code; manifest failures delegate to the nested code.
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Io { .. } => "package.io",
            Self::Zip { .. } => "package.zip",
            Self::Manifest { source } => source.code(),
            Self::MissingManifest => "package.missing_manifest",
            Self::EntryNameEncoding { .. } => "package.entry_name_encoding",
            Self::InvalidEntryPath { .. } => "package.invalid_entry_path",
            Self::DuplicateEntry { .. } => "package.duplicate_entry",
            Self::UnexpectedRootEntry { .. } => "package.unexpected_root_entry",
            Self::UnexpectedPayloadDirectory { .. } => "package.unexpected_payload_directory",
            Self::PreviewMissing { .. } => "package.preview_missing",
            Self::MissingPayloadFile { .. } => "package.missing_payload_file",
            Self::UnlistedPayloadFile { .. } => "package.unlisted_payload_file",
            Self::CaseMismatch { .. } => "package.case_mismatch",
            Self::HashMismatch { .. } => "package.hash_mismatch",
            Self::EntryCountLimit { .. } => "package.entry_count_limit",
            Self::EntrySizeLimit { .. } => "package.entry_size_limit",
            Self::TotalSizeLimit { .. } => "package.total_size_limit",
        }
    }

    /// Spec chapter this rule comes from; manifest failures delegate.
    pub fn spec_ref(&self) -> &'static str {
        match self {
            Self::Manifest { source } => source.spec_ref(),
            Self::MissingManifest => "§3.2",
            Self::HashMismatch { .. } => "§6.1",
            _ => "§3.2",
        }
    }
}

impl std::fmt::Display for PackageError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({}): {:?}", self.code(), self.spec_ref(), self)
    }
}

impl std::error::Error for PackageError {}

impl From<ManifestError> for PackageError {
    fn from(source: ManifestError) -> Self {
        Self::Manifest { source }
    }
}

/// A payload file that passed structure and hash validation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedEntry {
    /// Which `files` section the entry belongs to.
    pub section: FileSection,
    /// Package relative source path.
    pub path: String,
    /// Game relative install target.
    pub target: String,
    /// Verified SHA-256.
    pub sha256: Sha256Hex,
    /// Uncompressed size in bytes.
    pub size: u64,
}

/// A `.rextpkg` package that passed all protocol level checks (spec §3.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedPackage {
    /// Parsed manifest (spec §6).
    pub manifest: Manifest,
    /// Verified payload entries in `files` order.
    pub entries: Vec<ValidatedEntry>,
    /// Raw preview image bytes, when `preview` is declared.
    pub preview: Option<Vec<u8>>,
}

/// Validate a `.rextpkg` file on disk.
pub fn validate_package(path: &Path) -> Result<ValidatedPackage, PackageError> {
    let file = File::open(path).map_err(|error| PackageError::Io {
        context: format!("open {}", path.display()),
        message: error.to_string(),
    })?;
    validate_package_reader(file)
}

/// Validate a `.rextpkg` archive from any seekable reader.
pub fn validate_package_reader<R: Read + Seek>(
    reader: R,
) -> Result<ValidatedPackage, PackageError> {
    let mut archive = ZipArchive::new(reader).map_err(|error| PackageError::Zip {
        message: error.to_string(),
    })?;

    // Resource limits are checked before any entry is read, so the manifest
    // read, the payload hashing and the preview extraction are all covered.
    if archive.len() > MAX_ENTRY_COUNT {
        return Err(PackageError::EntryCountLimit {
            count: archive.len(),
            limit: MAX_ENTRY_COUNT,
        });
    }

    let mut entries = Vec::with_capacity(archive.len());
    let mut total_uncompressed = 0u64;
    for index in 0..archive.len() {
        let file = archive.by_index_raw(index).map_err(zip_error)?;
        if file.size() > MAX_ENTRY_UNCOMPRESSED_SIZE {
            return Err(PackageError::EntrySizeLimit {
                name: String::from_utf8_lossy(file.name_raw()).into_owned(),
                size: file.size(),
                limit: MAX_ENTRY_UNCOMPRESSED_SIZE,
            });
        }
        total_uncompressed = total_uncompressed.saturating_add(file.size());
        if total_uncompressed > MAX_TOTAL_UNCOMPRESSED_SIZE {
            return Err(PackageError::TotalSizeLimit {
                total: total_uncompressed,
                limit: MAX_TOTAL_UNCOMPRESSED_SIZE,
            });
        }
        let raw_name = file.name_raw();
        if std::str::from_utf8(raw_name).is_err() {
            return Err(PackageError::EntryNameEncoding {
                name: String::from_utf8_lossy(raw_name).into_owned(),
            });
        }
        let name = file.name().map_err(zip_error)?.into_owned();
        let is_dir = file.is_dir();
        let normalized = trim_dir_suffix(&name).to_string();
        validate_relative_path(&normalized).map_err(|reason| PackageError::InvalidEntryPath {
            name: name.clone(),
            reason,
        })?;
        entries.push(EntryInfo {
            index,
            name,
            normalized,
            is_dir,
        });
    }

    // ZIP entries must be unique and must not collide case insensitively.
    let mut seen: HashMap<String, String> = HashMap::new();
    for entry in &entries {
        let key = entry.normalized.to_lowercase();
        if let Some(previous) = seen.get(&key) {
            return Err(PackageError::DuplicateEntry {
                name: if previous == &entry.normalized {
                    entry.normalized.clone()
                } else {
                    format!("{previous} / {}", entry.normalized)
                },
            });
        }
        seen.insert(key, entry.normalized.clone());
    }

    let manifest_entry = entries
        .iter()
        .find(|entry| !entry.is_dir && entry.normalized == "manifest.yaml")
        .ok_or(PackageError::MissingManifest)?;
    let manifest_bytes = read_entry_bytes(&mut archive, manifest_entry)?;
    let manifest = parse_manifest_bytes(&manifest_bytes)?;

    let preview_entry = manifest.preview.as_deref().and_then(|preview| {
        entries
            .iter()
            .find(|entry| !entry.is_dir && entry.normalized.eq_ignore_ascii_case(preview))
    });
    if manifest.preview.is_some() && preview_entry.is_none() {
        return Err(PackageError::PreviewMissing {
            name: manifest.preview.clone().expect("preview is declared above"),
        });
    }

    // Root layout and payload directories (spec §3.2).
    let mut payload_files = Vec::new();
    for entry in &entries {
        if entry.index == manifest_entry.index
            || preview_entry.is_some_and(|preview| preview.index == entry.index)
        {
            continue;
        }
        if entry.is_dir {
            if entry.normalized == "payload" || entry.normalized.starts_with("payload/") {
                if !is_allowed_payload_dir(&entry.normalized) {
                    return Err(PackageError::UnexpectedPayloadDirectory {
                        name: entry.name.clone(),
                    });
                }
            } else {
                return Err(PackageError::UnexpectedRootEntry {
                    name: entry.name.clone(),
                });
            }
            continue;
        }
        if let Some(rest) = entry.normalized.strip_prefix("payload/") {
            if rest.is_empty() {
                return Err(PackageError::UnexpectedPayloadDirectory {
                    name: entry.name.clone(),
                });
            }
            payload_files.push(entry);
        } else {
            return Err(PackageError::UnexpectedRootEntry {
                name: entry.name.clone(),
            });
        }
    }

    // Every manifest entry must exist exactly; every payload file must be listed.
    let manifest_by_exact: HashMap<&str, (FileSection, &FileEntry)> = manifest
        .files
        .all()
        .map(|(section, entry)| (entry.path.as_str(), (section, entry)))
        .collect();
    let manifest_by_lower: HashMap<String, &str> = manifest
        .files
        .all()
        .map(|(_, entry)| (entry.path.to_lowercase(), entry.path.as_str()))
        .collect();
    let zip_by_exact: HashMap<&str, &EntryInfo> = payload_files
        .iter()
        .map(|entry| (entry.normalized.as_str(), *entry))
        .collect();
    let zip_by_lower: HashMap<String, &EntryInfo> = payload_files
        .iter()
        .map(|entry| (entry.normalized.to_lowercase(), *entry))
        .collect();

    let mut matched: Vec<(FileSection, &FileEntry, &EntryInfo)> =
        Vec::with_capacity(manifest_by_exact.len());
    for (section, entry) in manifest.files.all() {
        match zip_by_exact.get(entry.path.as_str()) {
            Some(zip_entry) => matched.push((section, entry, *zip_entry)),
            None => {
                if let Some(zip_entry) = zip_by_lower.get(&entry.path.to_lowercase()) {
                    return Err(PackageError::CaseMismatch {
                        manifest_path: entry.path.clone(),
                        zip_path: zip_entry.normalized.clone(),
                    });
                }
                return Err(PackageError::MissingPayloadFile {
                    path: entry.path.clone(),
                });
            }
        }
    }
    for entry in &payload_files {
        if manifest_by_exact.contains_key(entry.normalized.as_str()) {
            continue;
        }
        if let Some(manifest_path) = manifest_by_lower.get(&entry.normalized.to_lowercase()) {
            return Err(PackageError::CaseMismatch {
                manifest_path: (*manifest_path).to_string(),
                zip_path: entry.normalized.clone(),
            });
        }
        return Err(PackageError::UnlistedPayloadFile {
            path: entry.normalized.clone(),
        });
    }

    // Hash verification (spec §6.1).
    let mut validated = Vec::with_capacity(matched.len());
    for (section, entry, zip_entry) in matched {
        let mut hasher = Sha256::new();
        let size = copy_entry_hashed(&mut archive, zip_entry, &mut hasher)?;
        let actual = Sha256Hex::from_bytes(hasher.finalize().into());
        if actual != entry.sha256 {
            return Err(PackageError::HashMismatch {
                path: entry.path.clone(),
                expected: entry.sha256.to_string(),
                actual: actual.to_string(),
            });
        }
        validated.push(ValidatedEntry {
            section,
            path: entry.path.clone(),
            target: entry.target.clone(),
            sha256: actual,
            size,
        });
    }

    let preview = match preview_entry {
        Some(entry) => Some(read_entry_bytes(&mut archive, entry)?),
        None => None,
    };

    Ok(ValidatedPackage {
        manifest,
        entries: validated,
        preview,
    })
}

struct EntryInfo {
    index: usize,
    name: String,
    normalized: String,
    is_dir: bool,
}

fn is_allowed_payload_dir(normalized: &str) -> bool {
    matches!(
        normalized,
        "payload" | "payload/plugin" | "payload/game_files" | "payload/config"
    ) || normalized
        .strip_prefix("payload/game_files/")
        .is_some_and(|rest| !rest.is_empty())
}

fn zip_error(error: zip::result::ZipError) -> PackageError {
    match error {
        zip::result::ZipError::Io(error) => PackageError::Io {
            context: "read zip entry".to_string(),
            message: error.to_string(),
        },
        other => PackageError::Zip {
            message: other.to_string(),
        },
    }
}

fn read_entry_bytes<R: Read + Seek>(
    archive: &mut ZipArchive<R>,
    entry: &EntryInfo,
) -> Result<Vec<u8>, PackageError> {
    let mut buffer = Vec::new();
    copy_entry_hashed(archive, entry, &mut SinkHasher(&mut buffer))?;
    Ok(buffer)
}

/// Streams an entry through a hasher (or a `Vec<u8>` sink) without buffering.
fn copy_entry_hashed<R, W>(
    archive: &mut ZipArchive<R>,
    entry: &EntryInfo,
    hasher: &mut W,
) -> Result<u64, PackageError>
where
    R: Read + Seek,
    W: HashSink,
{
    let mut file = archive.by_index(entry.index).map_err(zip_error)?;
    let mut buffer = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let read = file.read(&mut buffer).map_err(|error| PackageError::Io {
            context: format!("read {}", entry.name),
            message: error.to_string(),
        })?;
        if read == 0 {
            break;
        }
        hasher.absorb(&buffer[..read]);
        total += read as u64;
    }
    Ok(total)
}

/// Minimal sink abstraction so hashing and preview extraction share one loop.
trait HashSink {
    fn absorb(&mut self, data: &[u8]);
}

impl HashSink for Sha256 {
    fn absorb(&mut self, data: &[u8]) {
        <Sha256 as Digest>::update(self, data);
    }
}

struct SinkHasher<'a>(&'a mut Vec<u8>);

impl HashSink for SinkHasher<'_> {
    fn absorb(&mut self, data: &[u8]) {
        self.0.extend_from_slice(data);
    }
}

#[cfg(test)]
mod tests {
    use super::super::compat::StrictVersion;
    use super::super::manifest::{ManifestKind, PatchInfo};
    use super::*;
    use std::io::{Cursor, Write};
    use std::path::PathBuf;
    use tempfile::TempDir;

    const DLL: &[u8] = b"MZ\x90\x00 synthetic payload for rext package tests";
    const OTHER: &[u8] = b"MZ\x90\x00 different payload so hashes mismatch";

    fn sha256_hex(data: &[u8]) -> String {
        let mut hasher = Sha256::new();
        hasher.absorb(data);
        let digest = hasher.finalize();
        digest.iter().map(|byte| format!("{byte:02x}")).collect()
    }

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

    fn write_zip(path: &Path, entries: &[(String, Vec<u8>)]) {
        let file = File::create(path).expect("create zip");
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

    /// Build the same archive in memory so header fields can be tampered with.
    fn zip_bytes(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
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
        zip.finish().expect("finish zip").into_inner()
    }

    /// Rewrite the declared compressed/uncompressed sizes in the central
    /// directory records (in entry order) to simulate decompression bombs
    /// without allocating the declared bytes.
    fn patch_declared_sizes(data: &mut [u8], sizes: &[u64]) {
        const SIGNATURE: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
        let mut patched = 0usize;
        let mut pos = 0usize;
        while pos + 46 <= data.len() {
            if data[pos..pos + 4] == SIGNATURE {
                let size = u32::try_from(sizes[patched]).expect("size fits u32");
                data[pos + 20..pos + 24].copy_from_slice(&size.to_le_bytes());
                data[pos + 24..pos + 28].copy_from_slice(&size.to_le_bytes());
                patched += 1;
                if patched == sizes.len() {
                    return;
                }
            }
            pos += 1;
        }
        panic!("only patched {patched} central directory records");
    }

    struct ManifestSpec {
        kind: &'static str,
        name: String,
        entry_dll: String,
        preview: Option<&'static str>,
        /// Raw YAML inserted just before `files:`.
        extra: String,
        plugin: Vec<(String, String)>,
        game_files: Vec<(String, String)>,
        config: Vec<(String, String)>,
    }

    impl ManifestSpec {
        fn plugin(name: &str) -> Self {
            Self {
                kind: "plugin",
                name: name.to_string(),
                entry_dll: format!("{name}.dll"),
                preview: None,
                extra: String::new(),
                plugin: vec![(
                    format!("payload/plugin/{name}.dll"),
                    format!("RExtPlugins/SubPlugins/{name}/{name}.dll"),
                )],
                game_files: Vec::new(),
                config: Vec::new(),
            }
        }

        fn core() -> Self {
            Self {
                kind: "core",
                name: "RExtCore".to_string(),
                entry_dll: "RExtCore.dll".to_string(),
                preview: None,
                extra: "patchInfo:\n  patchProtocol: 1\n  replacements:\n    rwr_game.exe:\n      patchedSectionFingerprint: null\n      writes:\n      - foa: 4461440\n        bytes: aw==\n".to_string(),
                plugin: vec![(
                    "payload/plugin/RExtCore.dll".to_string(),
                    "RExtPlugins/RExtCore/RExtCore.dll".to_string(),
                )],
                game_files: Vec::new(),
                config: Vec::new(),
            }
        }

        fn yaml(&self) -> String {
            let sha = sha256_hex(DLL);
            let mut text = format!(
                "schemaVersion: 1\n\
                 kind: {kind}\n\
                 name: {name}\n\
                 version: 1.2.2\n\
                 rextcoreCompatVersion: 1.0.0\n\
                 entryDll: {entry_dll}\n\
                 originalInfo:\n\
                 \x20 rwr_game.exe:\n\
                 \x20   originalExeSha256: {sha}\n",
                kind = self.kind,
                name = self.name,
                entry_dll = self.entry_dll,
            );
            if let Some(preview) = self.preview {
                text.push_str(&format!("preview: {preview}\n"));
            }
            text.push_str(&self.extra);
            text.push_str("files:\n");
            for (section, files) in [
                ("plugin", &self.plugin),
                ("gameFiles", &self.game_files),
                ("config", &self.config),
            ] {
                if files.is_empty() {
                    text.push_str(&format!("  {section}: []\n"));
                    continue;
                }
                text.push_str(&format!("  {section}:\n"));
                for (path, target) in files {
                    text.push_str(&format!(
                        "  - path: {path}\n    target: {target}\n    sha256: {sha}\n"
                    ));
                }
            }
            text
        }

        /// ZIP entries matching `files` plus explicit directory entries.
        fn payload_entries(&self) -> Vec<(String, Vec<u8>)> {
            let mut entries = vec![
                ("payload/".to_string(), Vec::new()),
                ("payload/plugin/".to_string(), Vec::new()),
                ("payload/game_files/".to_string(), Vec::new()),
                ("payload/config/".to_string(), Vec::new()),
            ];
            for (path, _) in self
                .plugin
                .iter()
                .chain(&self.game_files)
                .chain(&self.config)
            {
                entries.push((path.clone(), DLL.to_vec()));
            }
            entries
        }
    }

    fn package_entries(spec: &ManifestSpec) -> Vec<(String, Vec<u8>)> {
        let mut entries = spec.payload_entries();
        entries.push(("manifest.yaml".to_string(), spec.yaml().into_bytes()));
        entries
    }

    fn error_of(spec: &ManifestSpec, extra: Vec<(String, Vec<u8>)>) -> PackageError {
        let dir = sandbox();
        let mut entries = package_entries(spec);
        entries.extend(extra);
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &entries);
        validate_package(&path).expect_err("expected package failure")
    }

    #[test]
    fn rext_package_accepts_core_package_with_preview() {
        let mut spec = ManifestSpec::core();
        spec.preview = Some("preview.png");
        spec.config.push((
            "payload/config/rextcore_config.yaml".to_string(),
            "RExtPlugins/Configs/RExtCore/rextcore_config.yaml".to_string(),
        ));
        let dir = sandbox();
        let mut entries = package_entries(&spec);
        entries.push(("preview.png".to_string(), b"PNGDATA".to_vec()));
        let path = dir.path().join("RExtCore-1.2.2.rextpkg");
        write_zip(&path, &entries);

        let package = validate_package(&path).expect("valid package");
        assert!(package.manifest.is_core());
        assert_eq!(package.manifest.name, "RExtCore");
        assert_eq!(package.manifest.entry_dll, "RExtCore.dll");
        assert_eq!(package.manifest.plugin_dir(), "RExtPlugins/RExtCore");
        assert_eq!(
            package.manifest.files.plugin[0].target,
            "RExtPlugins/RExtCore/RExtCore.dll"
        );
        assert_eq!(package.manifest.files.config.len(), 1);
        let patch_info: &PatchInfo = package.manifest.patch_info.as_ref().expect("patchInfo");
        assert_eq!(patch_info.patch_protocol, 1);
        assert_eq!(package.entries.len(), 2);
        assert_eq!(package.entries[0].section, FileSection::Plugin);
        assert_eq!(package.entries[0].size, DLL.len() as u64);
        assert_eq!(package.entries[0].sha256.to_string(), sha256_hex(DLL));
        assert_eq!(package.entries[1].section, FileSection::Config);
        assert_eq!(package.preview.as_deref(), Some(&b"PNGDATA"[..]));
    }

    #[test]
    fn rext_package_accepts_plugin_package_with_all_sections() {
        let mut spec = ManifestSpec::plugin("Test");
        spec.game_files.push((
            "payload/game_files/media/packages/vanilla/font.ttf".to_string(),
            "media/packages/vanilla/font.ttf".to_string(),
        ));
        spec.config.push((
            "payload/config/test.yaml".to_string(),
            "RExtPlugins/Configs/Test/test.yaml".to_string(),
        ));
        spec.extra = "dependencies:\n  UTF8Ext: '>=1.2.2'\n".to_string();
        let dir = sandbox();
        let path = dir.path().join("Test-1.2.2.rextpkg");
        write_zip(&path, &package_entries(&spec));

        let package = validate_package(&path).expect("valid package");
        assert_eq!(package.manifest.kind, ManifestKind::Plugin);
        assert_eq!(package.manifest.name, "Test");
        assert_eq!(package.entries.len(), 3);
        assert_eq!(package.preview, None);
        let sections: Vec<FileSection> =
            package.entries.iter().map(|entry| entry.section).collect();
        assert_eq!(
            sections,
            vec![
                FileSection::Plugin,
                FileSection::GameFiles,
                FileSection::Config
            ]
        );
        assert_eq!(package.manifest.dependencies.len(), 1);
        assert_eq!(package.manifest.dependencies[0].0, "UTF8Ext");
        assert_eq!(package.manifest.dependencies[0].1.to_string(), ">=1.2.2");
    }

    #[test]
    fn rext_package_rejects_hash_mismatch() {
        let spec = ManifestSpec::plugin("Test");
        let dir = sandbox();
        let mut entries = package_entries(&spec);
        for entry in &mut entries {
            if entry.0 == "payload/plugin/Test.dll" {
                entry.1 = OTHER.to_vec();
            }
        }
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &entries);

        let error = validate_package(&path).expect_err("hash mismatch");
        assert_eq!(error.code(), "package.hash_mismatch");
        assert_eq!(error.spec_ref(), "§6.1");
        assert!(matches!(
            error,
            PackageError::HashMismatch {
                ref path,
                ref expected,
                ref actual,
            } if path == "payload/plugin/Test.dll"
                && *expected == sha256_hex(DLL)
                && *actual == sha256_hex(OTHER)
        ));
    }

    #[test]
    fn rext_package_rejects_unlisted_payload_file() {
        let spec = ManifestSpec::plugin("Test");
        let error = error_of(
            &spec,
            vec![("payload/plugin/Sneaky.dll".to_string(), DLL.to_vec())],
        );
        assert_eq!(error.code(), "package.unlisted_payload_file");
        assert_eq!(
            error,
            PackageError::UnlistedPayloadFile {
                path: "payload/plugin/Sneaky.dll".to_string()
            }
        );
    }

    #[test]
    fn rext_package_rejects_missing_payload_file() {
        let mut spec = ManifestSpec::plugin("Test");
        spec.plugin.push((
            "payload/plugin/Extra.dll".to_string(),
            "RExtPlugins/SubPlugins/Test/Extra.dll".to_string(),
        ));
        let dir = sandbox();
        let mut entries = package_entries(&spec);
        entries.retain(|(name, _)| name != "payload/plugin/Extra.dll");
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &entries);

        let error = validate_package(&path).expect_err("missing payload");
        assert_eq!(error.code(), "package.missing_payload_file");
        assert_eq!(
            error,
            PackageError::MissingPayloadFile {
                path: "payload/plugin/Extra.dll".to_string()
            }
        );
    }

    #[test]
    fn rext_package_rejects_unexpected_root_entry() {
        let spec = ManifestSpec::plugin("Test");
        for (name, is_dir) in [("notes.txt", false), ("docs/", true)] {
            let error = error_of(
                &spec,
                vec![(
                    name.to_string(),
                    if is_dir { Vec::new() } else { DLL.to_vec() },
                )],
            );
            assert_eq!(error.code(), "package.unexpected_root_entry", "for {name}");
        }
    }

    #[test]
    fn rext_package_rejects_unexpected_payload_directory() {
        let spec = ManifestSpec::plugin("Test");
        for name in ["payload/bin/", "payload/plugin/sub/", "payload/config/sub/"] {
            let error = error_of(&spec, vec![(name.to_string(), Vec::new())]);
            assert_eq!(
                error.code(),
                "package.unexpected_payload_directory",
                "for {name}"
            );
        }
    }

    #[test]
    fn rext_package_rejects_missing_manifest() {
        let dir = sandbox();
        let path = dir.path().join("test.rextpkg");
        write_zip(
            &path,
            &[("payload/plugin/Test.dll".to_string(), DLL.to_vec())],
        );
        let error = validate_package(&path).expect_err("missing manifest");
        assert_eq!(error.code(), "package.missing_manifest");
    }

    #[test]
    fn rext_package_rejects_missing_preview() {
        let mut spec = ManifestSpec::plugin("Test");
        spec.preview = Some("preview.png");
        let error = error_of(&spec, Vec::new());
        assert_eq!(error.code(), "package.preview_missing");
        assert_eq!(
            error,
            PackageError::PreviewMissing {
                name: "preview.png".to_string()
            }
        );
    }

    #[test]
    fn rext_package_rejects_path_rule_violations_in_entries() {
        let spec = ManifestSpec::plugin("Test");
        let cases = [
            ("../evil.dll", PathErrorReason::ParentTraversal),
            (
                "payload/plugin/../evil.dll",
                PathErrorReason::ParentTraversal,
            ),
            ("/evil.dll", PathErrorReason::Absolute),
            (
                "payload/plugin/x.dll:stream",
                PathErrorReason::AlternateDataStream,
            ),
            ("payload/plugin/CON.dll", PathErrorReason::WindowsDeviceName),
            ("payload/plugin/x.dll.", PathErrorReason::TrailingDotOrSpace),
        ];
        for (name, reason) in cases {
            let error = error_of(&spec, vec![(name.to_string(), DLL.to_vec())]);
            assert_eq!(
                error,
                PackageError::InvalidEntryPath {
                    name: name.to_string(),
                    reason,
                },
                "unexpected result for {name:?}"
            );
            assert_eq!(error.code(), "package.invalid_entry_path");
            assert_eq!(error.spec_ref(), "§3.2");
        }
    }

    #[test]
    fn rext_package_rejects_case_mismatch_between_manifest_and_zip() {
        let spec = ManifestSpec::plugin("Test");
        let dir = sandbox();
        let mut entries = package_entries(&spec);
        for entry in &mut entries {
            if entry.0 == "payload/plugin/Test.dll" {
                entry.0 = "payload/plugin/test.dll".to_string();
            }
        }
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &entries);

        let error = validate_package(&path).expect_err("case mismatch");
        assert_eq!(error.code(), "package.case_mismatch");
        assert_eq!(
            error,
            PackageError::CaseMismatch {
                manifest_path: "payload/plugin/Test.dll".to_string(),
                zip_path: "payload/plugin/test.dll".to_string(),
            }
        );
    }

    #[test]
    fn rext_package_matches_preview_case_insensitively() {
        // Windows semantics: the ZIP entry only has to match the declared
        // `preview` name case insensitively.
        let mut spec = ManifestSpec::plugin("Test");
        spec.preview = Some("Preview.PNG");
        let dir = sandbox();
        let mut entries = package_entries(&spec);
        entries.push(("preview.png".to_string(), b"PNGDATA".to_vec()));
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &entries);

        let package = validate_package(&path).expect("valid package");
        assert_eq!(package.preview.as_deref(), Some(&b"PNGDATA"[..]));
    }

    #[test]
    fn rext_package_rejects_entry_count_limit() {
        let dir = sandbox();
        let entries: Vec<(String, Vec<u8>)> = (0..=MAX_ENTRY_COUNT)
            .map(|index| (format!("f{index}"), b"x".to_vec()))
            .collect();
        let path = dir.path().join("count.rextpkg");
        write_zip(&path, &entries);

        let error = validate_package(&path).expect_err("entry count limit");
        assert_eq!(error.code(), "package.entry_count_limit");
        assert_eq!(error.spec_ref(), "§3.2");
        assert_eq!(
            error,
            PackageError::EntryCountLimit {
                count: MAX_ENTRY_COUNT + 1,
                limit: MAX_ENTRY_COUNT,
            }
        );
    }

    #[test]
    fn rext_package_rejects_entry_size_limit() {
        let mut bytes = zip_bytes(&[("big".to_string(), b"x".to_vec())]);
        patch_declared_sizes(&mut bytes, &[MAX_ENTRY_UNCOMPRESSED_SIZE + 1]);

        let error = validate_package_reader(Cursor::new(bytes)).expect_err("entry size limit");
        assert_eq!(error.code(), "package.entry_size_limit");
        assert_eq!(
            error,
            PackageError::EntrySizeLimit {
                name: "big".to_string(),
                size: MAX_ENTRY_UNCOMPRESSED_SIZE + 1,
                limit: MAX_ENTRY_UNCOMPRESSED_SIZE,
            }
        );
    }

    #[test]
    fn rext_package_rejects_total_size_limit() {
        // Five entries of 240 MiB: each passes the per-entry limit but the
        // declared total exceeds 1 GiB before anything is read.
        let entries: Vec<(String, Vec<u8>)> = (0..5)
            .map(|index| (format!("f{index}"), b"x".to_vec()))
            .collect();
        let mut bytes = zip_bytes(&entries);
        patch_declared_sizes(&mut bytes, &[240 * 1024 * 1024; 5]);

        let error = validate_package_reader(Cursor::new(bytes)).expect_err("total size limit");
        assert_eq!(error.code(), "package.total_size_limit");
        assert_eq!(
            error,
            PackageError::TotalSizeLimit {
                total: 5 * 240 * 1024 * 1024,
                limit: MAX_TOTAL_UNCOMPRESSED_SIZE,
            }
        );
    }

    #[test]
    fn rext_package_rejects_duplicate_entries() {
        let spec = ManifestSpec::plugin("Test");
        let error = error_of(
            &spec,
            vec![("payload/plugin/test.dll".to_string(), DLL.to_vec())],
        );
        assert_eq!(error.code(), "package.duplicate_entry");
        assert_eq!(
            error,
            PackageError::DuplicateEntry {
                name: "payload/plugin/Test.dll / payload/plugin/test.dll".to_string()
            }
        );
    }

    #[test]
    fn rext_package_rejects_invalid_manifest_content() {
        let mut spec = ManifestSpec::plugin("Test");
        spec.extra = "patchInfo:\n  patchProtocol: 1\n  replacements: {}\n".to_string();
        let dir = sandbox();
        let path = dir.path().join("test.rextpkg");
        write_zip(&path, &package_entries(&spec));

        let error = validate_package(&path).expect_err("manifest rejected");
        assert!(matches!(
            error,
            PackageError::Manifest {
                source: ManifestError::PatchInfoNotAllowed
            }
        ));
        // The reason code is delegated to the nested manifest error.
        assert_eq!(error.code(), "manifest.patch_info_not_allowed");
        assert_eq!(error.spec_ref(), "§6.4");
    }

    /// Optional golden validation against the real sample packages.
    ///
    /// `REXT_SAMPLE_ZIP` may point at the sample container zip (the
    /// Chinese-named archive at the repository root), at a single `.rextpkg`,
    /// or at the extracted sample directory. Without the variable the test
    /// returns immediately.
    #[test]
    #[ignore = "requires REXT_SAMPLE_ZIP pointing at the sample zip, a .rextpkg, or the sample directory"]
    fn rext_sample_packages_pass_validation() {
        let Some(raw) = std::env::var_os("REXT_SAMPLE_ZIP") else {
            eprintln!("REXT_SAMPLE_ZIP not set; sample validation skipped");
            return;
        };
        let source = PathBuf::from(raw);

        if source.is_dir() {
            let mut packages: Vec<PathBuf> = std::fs::read_dir(&source)
                .expect("read sample dir")
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.extension().and_then(|value| value.to_str()) == Some("rextpkg"))
                .collect();
            packages.sort();
            assert!(!packages.is_empty(), "no .rextpkg under {:?}", source);
            for path in packages {
                let package = validate_package(&path)
                    .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
                let installed = load_installed_manifest_dir(&source, &package.manifest);
                check_golden(&path, &package, installed.as_ref());
            }
            return;
        }

        let bytes = std::fs::read(&source).expect("read sample zip");
        let mut archive = ZipArchive::new(Cursor::new(bytes)).expect("open sample zip");
        let mut package_names = Vec::new();
        for index in 0..archive.len() {
            let file = archive.by_index_raw(index).expect("zip entry");
            let name = file.name().expect("utf-8 zip entry name").into_owned();
            drop(file);
            if name.ends_with(".rextpkg") {
                package_names.push(name);
            }
        }

        if package_names.is_empty() {
            let package = validate_package(&source)
                .unwrap_or_else(|error| panic!("{}: {error}", source.display()));
            check_golden(&source, &package, None);
            return;
        }

        assert!(!package_names.is_empty());
        for name in package_names {
            let mut package_bytes = Vec::new();
            archive
                .by_name(&name)
                .expect("read nested .rextpkg")
                .read_to_end(&mut package_bytes)
                .expect("read nested .rextpkg");
            let package = validate_package_reader(Cursor::new(package_bytes))
                .unwrap_or_else(|error| panic!("{name}: {error}"));
            let installed = load_installed_manifest_zip(&mut archive, &package.manifest);
            check_golden(Path::new(&name), &package, installed.as_ref());
        }
    }

    fn installed_manifest_rel_path(manifest: &Manifest) -> String {
        match manifest.kind {
            ManifestKind::Core => "installed/RExtPlugins/RExtCore/manifest.yaml".to_string(),
            ManifestKind::Plugin => format!(
                "installed/RExtPlugins/SubPlugins/{}/manifest.yaml",
                manifest.name
            ),
        }
    }

    fn load_installed_manifest_dir(sample_root: &Path, manifest: &Manifest) -> Option<Manifest> {
        let path = sample_root.join(installed_manifest_rel_path(manifest));
        if !path.is_file() {
            return None;
        }
        let bytes = std::fs::read(&path).expect("read installed manifest");
        Some(parse_manifest_bytes(&bytes).expect("parse installed manifest"))
    }

    fn load_installed_manifest_zip<R: Read + Seek>(
        archive: &mut ZipArchive<R>,
        manifest: &Manifest,
    ) -> Option<Manifest> {
        let rel = installed_manifest_rel_path(manifest);
        let mut bytes = Vec::new();
        archive
            .by_name(&rel)
            .ok()?
            .read_to_end(&mut bytes)
            .expect("read installed manifest");
        Some(parse_manifest_bytes(&bytes).expect("parse installed manifest"))
    }

    /// True for the 2026-12-14 test package (`...仅rextpkg_261214`).
    ///
    /// That build adds a localized `description` to every manifest and ships
    /// freshly compiled payload DLLs, so its payload sha256 values differ from
    /// the 2026-12-12 build while every other manifest field is identical. The
    /// description is not parsed (TASK decision), so the era cannot be told
    /// from the parsed manifest and the sample path names it instead.
    fn is_261214_sample(source: &Path) -> bool {
        source
            .to_string_lossy()
            .split(['/', '\\'])
            .any(|segment| segment.contains("261214"))
    }

    /// Asserts the payload sha256, accepting the 2026-12-12 or the 2026-12-14
    /// build of `package`.
    fn assert_payload_sha256(
        source: &Path,
        manifest: &Manifest,
        index: usize,
        older: &str,
        newer: &str,
    ) {
        let actual = manifest.files.plugin[index].sha256.to_string();
        let expected = if is_261214_sample(source) {
            newer
        } else {
            older
        };
        assert_eq!(
            actual,
            expected,
            "payload[{index}] of {source:?} is not the {} build",
            if is_261214_sample(source) {
                "261214"
            } else {
                "261212"
            }
        );
    }

    fn check_golden(source: &Path, package: &ValidatedPackage, installed: Option<&Manifest>) {
        let manifest = &package.manifest;
        assert_eq!(
            manifest.original_info.original_exe_sha256.to_string(),
            "303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec",
            "original exe sha for {source:?}"
        );

        let stem = source
            .file_stem()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        match stem {
            // RExt plugin test package 2.0.0 (2026-12-12): version bumps and
            // rebuilt payloads; the core patch table is unchanged.
            "RExtCore-2.0.0" => {
                assert_eq!(manifest.kind, ManifestKind::Core);
                assert_eq!(manifest.name, "RExtCore");
                assert_eq!(manifest.version, StrictVersion::new(2, 0, 0));
                assert_eq!(manifest.entry_dll, "RExtCore.dll");
                assert_eq!(manifest.files.plugin.len(), 1);
                assert_payload_sha256(
                    source,
                    manifest,
                    0,
                    "90798511336b01999e13d05bb73894111b0ec40e4c596fe7f919cfea3a70f361",
                    "cfb3e7351090595f2a1bce63e55983b7e1df2222543f3f65e5d77f6ded04f753",
                );
                assert_eq!(manifest.files.config.len(), 1);
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "f93fc18cfb7df510102568e94cee22da1289d010adaa857bd6a0f0c8d9fad0a7"
                );
                assert!(manifest.dependencies.is_empty());
                let patch = manifest.patch_info.as_ref().expect("core patchInfo");
                let (exe, replacement) = patch
                    .replacements
                    .iter()
                    .find(|(exe, _)| exe == "rwr_game.exe")
                    .expect("game exe replacement");
                assert_eq!(exe, "rwr_game.exe");
                assert_eq!(replacement.writes.len(), 3);
                assert_eq!(replacement.patched_section_fingerprint, None);
                // The installed manifest backfilled the fingerprint (§8.5).
                // Only the full container zip carries the shipped `installed/`
                // tree; the packages-only sample has nothing to compare, and
                // the backfill is already pinned by the installer tests.
                if let Some(installed) = installed {
                    let installed_patch = installed.patch_info.as_ref().expect("installed patch");
                    let installed_replacement = &installed_patch
                        .replacements
                        .iter()
                        .find(|(exe, _)| exe == "rwr_game.exe")
                        .expect("installed replacement")
                        .1;
                    assert_eq!(
                        installed_replacement
                            .patched_section_fingerprint
                            .as_ref()
                            .map(|fingerprint| fingerprint.to_string())
                            .as_deref(),
                        Some("22743f71e8412bfca0d817234bff74abcc53398a0af8f3739280337c82934b27")
                    );
                }
            }
            "UTF8Ext-2.0.0" => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "UTF8Ext");
                assert_eq!(manifest.version, StrictVersion::new(2, 0, 0));
                assert_eq!(manifest.entry_dll, "UTF8Ext.dll");
                assert_eq!(manifest.files.plugin.len(), 1);
                assert_payload_sha256(
                    source,
                    manifest,
                    0,
                    "952c8e63d1ea163459838fb75673d7dab95396937ac5b585481c3128a3861afb",
                    "952093507ac1bfe61e3797adf0b32c1941368583721cc9493659583f3f6e725c",
                );
                assert_eq!(manifest.files.config.len(), 1);
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "e4ccbd36f9ca28f84932ed4269013a6f489f10a2b8209ad95a70e497f7920428"
                );
                assert!(manifest.dependencies.is_empty());
            }
            "IMExt-2.0.0" => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "IMExt");
                assert_eq!(manifest.version, StrictVersion::new(2, 0, 0));
                assert_eq!(manifest.entry_dll, "IMExt.dll");
                assert_eq!(manifest.files.plugin.len(), 1);
                assert_payload_sha256(
                    source,
                    manifest,
                    0,
                    "41e226d66aff85c6cc98dbe7baeadbbcb7e381c1cf59773d9c131e64e8d2544c",
                    "8895a3758e56269c1e251b315282208d4f8574d06c2550e0451b6f084f552621",
                );
                assert_eq!(manifest.files.game_files.len(), 4);
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "053c22d8bfdf6dec35867ba4b36750b420566e75220b23101fa3f3ad9c55b49d"
                );
                assert_eq!(manifest.dependencies.len(), 1);
                assert_eq!(manifest.dependencies[0].0, "UTF8Ext");
                assert_eq!(manifest.dependencies[0].1.to_string(), ">=2.0.0");
            }
            // EnhancedUX kept version 1.0.0 but was rebuilt with a UTF8Ext
            // dependency; the dependency distinguishes the 2.0.0-era rebuild.
            "EnhancedUX-1.0.0" if !manifest.dependencies.is_empty() => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "EnhancedUX");
                assert_eq!(manifest.version, StrictVersion::new(1, 0, 0));
                assert_eq!(manifest.entry_dll, "EnhancedUX.dll");
                assert_eq!(manifest.files.plugin.len(), 2);
                assert_payload_sha256(
                    source,
                    manifest,
                    0,
                    "16d1f8ffcf8754a217d25894294fbd64afca631feb3e9ab0aecf13e3e124342c",
                    "627f42db49f840b12213aeb85084db3c58e2568dbea9f1284c78be8c2b98077d",
                );
                assert_eq!(
                    manifest.files.plugin[1].sha256.to_string(),
                    "4808d83c46f93b97ff0d2c75ec9e0a41f74325396d73ac5e7ecf7c76194a00bf"
                );
                assert!(manifest.files.config.is_empty());
                assert_eq!(manifest.dependencies.len(), 1);
                assert_eq!(manifest.dependencies[0].0, "UTF8Ext");
                assert_eq!(manifest.dependencies[0].1.to_string(), ">=2.0.0");
            }
            "RExtCore-1.2.2" => {
                assert_eq!(manifest.kind, ManifestKind::Core);
                assert_eq!(manifest.name, "RExtCore");
                assert_eq!(manifest.version, StrictVersion::new(1, 2, 2));
                assert_eq!(manifest.entry_dll, "RExtCore.dll");
                assert_eq!(manifest.files.plugin.len(), 1);
                assert_eq!(
                    manifest.files.plugin[0].sha256.to_string(),
                    "082202c13f6aab98ab72a1a15d8deea6e287f713bc7c4cdc530160dbabbb3cc6"
                );
                assert_eq!(manifest.files.config.len(), 1);
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "a68332549c31f274194472dffa57530ebddcecf6b7ba0811a15abc099bf2d7f3"
                );
                assert!(manifest.dependencies.is_empty());
            }
            "UTF8Ext-1.2.2" => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "UTF8Ext");
                assert_eq!(manifest.version, StrictVersion::new(1, 2, 2));
                assert_eq!(manifest.entry_dll, "UTF8Ext.dll");
                assert_eq!(
                    manifest.files.plugin[0].sha256.to_string(),
                    "8eef83c7447da08ae443bd0baa988ab68f575213e684078b9aed649e7dd707a6"
                );
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "e4ccbd36f9ca28f84932ed4269013a6f489f10a2b8209ad95a70e497f7920428"
                );
                assert!(manifest.dependencies.is_empty());
            }
            "IMExt-1.2.2" => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "IMExt");
                assert_eq!(manifest.version, StrictVersion::new(1, 2, 2));
                assert_eq!(manifest.entry_dll, "IMExt.dll");
                assert_eq!(
                    manifest.files.plugin[0].sha256.to_string(),
                    "4eed1cafcd9800f975327e3a05973b17fdb6bcf0feed9c3edfc5453f63b2b824"
                );
                assert_eq!(manifest.files.game_files.len(), 4);
                assert_eq!(
                    manifest.files.config[0].sha256.to_string(),
                    "053c22d8bfdf6dec35867ba4b36750b420566e75220b23101fa3f3ad9c55b49d"
                );
                assert_eq!(manifest.dependencies.len(), 1);
                assert_eq!(manifest.dependencies[0].0, "UTF8Ext");
                assert_eq!(manifest.dependencies[0].1.to_string(), ">=1.2.2");
            }
            "EnhancedUX-1.0.0" => {
                assert_eq!(manifest.kind, ManifestKind::Plugin);
                assert_eq!(manifest.name, "EnhancedUX");
                assert_eq!(manifest.version, StrictVersion::new(1, 0, 0));
                assert_eq!(manifest.entry_dll, "EnhancedUX.dll");
                assert_eq!(manifest.files.plugin.len(), 2);
                assert_eq!(
                    manifest.files.plugin[0].sha256.to_string(),
                    "ef9886ee9929e06e1e0f8393406aea9a26647135fe42ce7c64faaafdc1bc5554"
                );
                assert_eq!(
                    manifest.files.plugin[1].sha256.to_string(),
                    "3ad87967f317a7a817efd54431ada9969e6937c2de232b213deda6e606054d8f"
                );
                assert!(manifest.files.config.is_empty());
                assert!(manifest.dependencies.is_empty());
            }
            _ => panic!("unknown sample package {stem:?}"),
        }

        if let Some(installed) = installed {
            assert_eq!(manifest.name, installed.name, "name for {stem}");
            assert_eq!(manifest.kind, installed.kind, "kind for {stem}");
            assert_eq!(manifest.version, installed.version, "version for {stem}");
            assert_eq!(
                manifest.rextcore_compat_version, installed.rextcore_compat_version,
                "rextcoreCompatVersion for {stem}"
            );
            assert_eq!(
                manifest.entry_dll, installed.entry_dll,
                "entryDll for {stem}"
            );
            assert_eq!(manifest.files, installed.files, "files for {stem}");
            assert_eq!(
                manifest.dependencies, installed.dependencies,
                "dependencies for {stem}"
            );
            assert_eq!(
                manifest.conflicts, installed.conflicts,
                "conflicts for {stem}"
            );
        } else {
            eprintln!("installed manifest not found for {stem}; comparison skipped");
        }
    }
}
