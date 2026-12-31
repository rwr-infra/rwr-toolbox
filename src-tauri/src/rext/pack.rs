//! `.rextpkg` packager (spec §9.14).
//!
//! Turns a plugin project directory (`manifest.yaml`, optional preview,
//! `payload/`) into a deterministic, spec-valid `.rextpkg` archive. Only
//! sub-plugin projects are accepted; RExtCore packages are built by the core
//! project itself (§9.14.2).
//!
//! Determinism: entries are always written in a fixed order, the DOS
//! timestamp is pinned to 1980-01-01 00:00 (matching the reference sample
//! pipeline) and the manifest bytes only change where `sha256` values are
//! backfilled, so the same input directory always produces the same bytes.
//!
//! Every produced archive is self-validated with [`validate_package`] before
//! being handed back (§9.14 self-check).

use std::fs;
use std::io::Write as _;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::manifest::{FileSection, ManifestKind};
use super::package::validate_package;

/// Structured failure of the packager (spec §9.14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PackError {
    /// The project directory does not exist.
    SourceMissing {
        /// Project directory path.
        path: String,
    },
    /// No `manifest.yaml` at the project root.
    ManifestMissing {
        /// Project directory path.
        path: String,
    },
    /// `kind` is not `plugin` (§9.14.2: the packager never builds core
    /// packages).
    NotPlugin {
        /// The `kind` value found in the manifest.
        found: String,
    },
    /// A payload source file listed in `files` is missing from the project.
    SourceFileMissing {
        /// Package relative path of the missing file.
        path: String,
    },
    /// A `sha256` value could not be backfilled because the manifest has no
    /// matching `path:` line before it, or a `sha256:` line appeared without
    /// a preceding `path:` in the same entry.
    Sha256Backfill {
        /// Package relative path that could not be backfilled.
        path: String,
    },
    /// The preview file declared in the manifest is missing.
    PreviewMissing {
        /// Preview file name.
        name: String,
    },
    /// The produced archive failed self-validation.
    Validation {
        /// Reason code from the underlying validator.
        code: String,
        /// Diagnostic message.
        message: String,
    },
    /// Filesystem error while writing the archive.
    Io {
        /// What was being attempted.
        context: String,
        /// OS error text.
        message: String,
    },
}

impl PackError {
    /// Machine readable reason code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SourceMissing { .. } => "pack.source_missing",
            Self::ManifestMissing { .. } => "pack.manifest_missing",
            Self::NotPlugin { .. } => "pack.not_plugin",
            Self::SourceFileMissing { .. } => "pack.source_file_missing",
            Self::Sha256Backfill { .. } => "pack.sha256_backfill",
            Self::PreviewMissing { .. } => "pack.preview_missing",
            Self::Validation { .. } => "pack.validation",
            Self::Io { .. } => "pack.io",
        }
    }

    /// Spec chapter this rule comes from.
    pub fn spec_ref(&self) -> &'static str {
        match self {
            Self::NotPlugin { .. } => "§9.14.2",
            _ => "§9.14",
        }
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::SourceMissing { path } => write!(f, "project directory not found: {path}"),
            Self::ManifestMissing { path } => {
                write!(f, "no manifest.yaml at project root: {path}")
            }
            Self::NotPlugin { found } => write!(
                f,
                "the packager only builds sub-plugin packages, found kind: {found}"
            ),
            Self::SourceFileMissing { path } => {
                write!(f, "payload source file missing from project: {path}")
            }
            Self::Sha256Backfill { path } => {
                write!(f, "could not backfill sha256 for: {path}")
            }
            Self::PreviewMissing { name } => write!(f, "preview file missing: {name}"),
            Self::Validation { code, message } => {
                write!(f, "produced archive failed validation [{code}]: {message}")
            }
            Self::Io { context, message } => write!(f, "{context}: {message}"),
        }
    }
}

/// Summary of a successful pack run (spec §9.14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackReport {
    /// Number of entries written into the archive (directories included).
    pub entries: usize,
    /// Uncompressed total of all file entries.
    pub total_uncompressed_bytes: u64,
    /// SHA-256 of the produced archive file.
    pub archive_sha256: String,
    /// Path the archive was written to.
    pub output_path: String,
}

/// Fixed DOS timestamp used for deterministic archives (§9.14.8; matches the
/// reference sample pipeline).
const DETERMINISTIC_DATE: (u16, u8, u8, u8, u8, u8) = (1980, 1, 1, 0, 0, 0);

/// Directory entries every package carries, in the reference sample order.
const DIRECTORY_ENTRIES: [&str; 4] = [
    "payload/",
    "payload/plugin/",
    "payload/game_files/",
    "payload/config/",
];

/// Pack the plugin project at `source_dir` into `.rextpkg` archive
/// `output_path` (spec §9.14).
///
/// The manifest must already parse (well-formed `sha256` values required);
/// the packer recomputes every file hash from the source bytes and backfills
/// them with comment/format/line-ending preserving edits before writing.
pub fn pack_plugin(source_dir: &Path, output_path: &Path) -> Result<PackReport, PackError> {
    if !source_dir.is_dir() {
        return Err(PackError::SourceMissing {
            path: source_dir.display().to_string(),
        });
    }

    let manifest_path = source_dir.join("manifest.yaml");
    if !manifest_path.is_file() {
        return Err(PackError::ManifestMissing {
            path: source_dir.display().to_string(),
        });
    }

    let manifest_bytes = fs::read(&manifest_path).map_err(|error| PackError::Io {
        context: "read manifest.yaml".to_string(),
        message: error.to_string(),
    })?;
    let manifest = super::manifest::parse_manifest_bytes(&manifest_bytes).map_err(|error| {
        PackError::Validation {
            code: error.code().to_string(),
            message: error.to_string(),
        }
    })?;
    if manifest.kind != ManifestKind::Plugin {
        return Err(PackError::NotPlugin {
            found: manifest.kind.as_str().to_string(),
        });
    }

    // Collect every payload source file listed in `files`, recomputing its
    // hash. The order here becomes the archive order below.
    let mut payload_files: Vec<(FileSection, String, Vec<u8>, String)> = Vec::new();
    for (section, entry) in manifest.files.all() {
        let source = source_dir.join(&entry.path);
        let bytes = match fs::read(&source) {
            Ok(bytes) => bytes,
            Err(_) => {
                return Err(PackError::SourceFileMissing {
                    path: entry.path.clone(),
                })
            }
        };
        let digest = Sha256::digest(&bytes);
        let hash = super::manifest::Sha256Hex::from_bytes(digest.into());
        payload_files.push((section, entry.path.clone(), bytes, hash.to_string()));
    }

    let preview_name = manifest.preview.clone();
    let preview_bytes = match &preview_name {
        Some(name) => match fs::read(source_dir.join(name)) {
            Ok(bytes) => Some((name.clone(), bytes)),
            Err(_) => return Err(PackError::PreviewMissing { name: name.clone() }),
        },
        None => None,
    };

    // Backfill the recomputed hashes into the manifest text with
    // comment/format/line-ending preserving edits (§9.14.7).
    let mut manifest_text = String::from_utf8(manifest_bytes).map_err(|error| PackError::Io {
        context: "manifest.yaml is not valid UTF-8".to_string(),
        message: error.to_string(),
    })?;
    let computed: Vec<(FileSection, String, String)> = payload_files
        .iter()
        .map(|(section, path, _, hash)| (*section, path.clone(), hash.clone()))
        .collect();
    manifest_text = replace_sha256_values(&manifest_text, &computed)?;

    // Fail closed: the repacked manifest must parse and every hash must
    // equal the recomputed digest.
    let repacked_manifest = super::manifest::parse_manifest_bytes(manifest_text.as_bytes())
        .map_err(|error| PackError::Validation {
            code: error.code().to_string(),
            message: error.to_string(),
        })?;
    for (section, entry) in repacked_manifest.files.all() {
        let expected = computed
            .iter()
            .find(|(computed_section, path, _)| *computed_section == section && *path == entry.path)
            .map(|(_, _, hash)| hash.as_str());
        if expected != Some(entry.sha256.to_string().as_str()) {
            return Err(PackError::Sha256Backfill {
                path: entry.path.clone(),
            });
        }
    }

    // Write to a temporary file first: the archive is fully written and
    // self-validated before it atomically replaces `output_path`, so a
    // failure can never leave a truncated package behind.
    let temp_path = output_path.with_extension(format!("tmp-{}", std::process::id()));
    let (year, month, day, hour, minute, second) = DETERMINISTIC_DATE;
    let date_time = zip::DateTime::from_date_and_time(year, month, day, hour, minute, second)
        .map_err(|error| PackError::Io {
            context: "deterministic timestamp".to_string(),
            message: error.to_string(),
        })?;
    let (entries, total_uncompressed_bytes) = write_archive_to(
        &temp_path,
        manifest_text.as_bytes(),
        preview_bytes.as_ref(),
        &payload_files,
        date_time,
    )
    .inspect_err(|_| {
        let _ = fs::remove_file(&temp_path);
    })?;

    // Self-validation: the produced archive must satisfy the same protocol
    // checks an installer would apply (§9.14 self-check). This runs before
    // the rename, so `output_path` is only ever replaced by a valid archive.
    if let Err(error) = validate_package(&temp_path) {
        let _ = fs::remove_file(&temp_path);
        return Err(PackError::Validation {
            code: error.code().to_string(),
            message: error.to_string(),
        });
    }
    fs::rename(&temp_path, output_path).map_err(|error| {
        let _ = fs::remove_file(&temp_path);
        PackError::Io {
            context: format!("move {} to {}", temp_path.display(), output_path.display()),
            message: error.to_string(),
        }
    })?;

    let archive_bytes = fs::read(output_path).map_err(|error| PackError::Io {
        context: "re-read produced archive".to_string(),
        message: error.to_string(),
    })?;
    let digest = Sha256::digest(&archive_bytes);

    Ok(PackReport {
        entries,
        total_uncompressed_bytes,
        archive_sha256: hex(&digest),
        output_path: output_path.display().to_string(),
    })
}

/// Write the deterministic archive into `temp_path`, returning the entry
/// count and the uncompressed payload total.
fn write_archive_to(
    temp_path: &Path,
    manifest_bytes: &[u8],
    preview: Option<&(String, Vec<u8>)>,
    payload_files: &[(FileSection, String, Vec<u8>, String)],
    date_time: zip::DateTime,
) -> Result<(usize, u64), PackError> {
    let file = fs::File::create(temp_path).map_err(|error| PackError::Io {
        context: format!("create {}", temp_path.display()),
        message: error.to_string(),
    })?;
    let mut writer = zip::ZipWriter::new(file);
    let dir_options = zip::write::SimpleFileOptions::default()
        .last_modified_time(date_time)
        .compression_method(zip::CompressionMethod::Stored);
    let file_options = zip::write::SimpleFileOptions::default()
        .last_modified_time(date_time)
        .compression_method(zip::CompressionMethod::Deflated);

    let mut entries = 0usize;
    let mut total_uncompressed_bytes = 0u64;
    for directory in DIRECTORY_ENTRIES {
        writer
            .add_directory(directory, dir_options)
            .map_err(|error| PackError::Io {
                context: format!("write directory entry {directory}"),
                message: error.to_string(),
            })?;
        entries += 1;
    }

    let mut write_entry = |name: &str, bytes: &[u8]| -> Result<(), PackError> {
        writer
            .start_file(name, file_options)
            .map_err(|error| PackError::Io {
                context: format!("start entry {name}"),
                message: error.to_string(),
            })?;
        writer.write_all(bytes).map_err(|error| PackError::Io {
            context: format!("write entry {name}"),
            message: error.to_string(),
        })?;
        entries += 1;
        total_uncompressed_bytes += bytes.len() as u64;
        Ok(())
    };

    write_entry("manifest.yaml", manifest_bytes)?;
    if let Some((name, bytes)) = preview {
        write_entry(name, bytes)?;
    }
    for (_, path, bytes, _) in payload_files {
        write_entry(path, bytes)?;
    }

    writer.finish().map_err(|error| PackError::Io {
        context: "finish archive".to_string(),
        message: error.to_string(),
    })?;
    Ok((entries, total_uncompressed_bytes))
}

/// Replace every `sha256` value in the `files` sections with the recomputed
/// hash, preserving indentation, quoting, line endings, comments and all
/// other lines byte-for-byte (§9.14.7).
///
/// The scanner tracks the `files` block, the current section key and the most
/// recent `- path:` value; a `sha256:` line following a `path:` line in the
/// same entry is rewritten with the hash computed for that path. Field order
/// `path` before `sha256` within an entry is required (matches the spec
/// examples and every reference sample).
fn replace_sha256_values(
    manifest_text: &str,
    computed: &[(FileSection, String, String)],
) -> Result<String, PackError> {
    let mut remaining: Vec<(FileSection, String, String)> = computed.to_vec();
    let mut output = String::with_capacity(manifest_text.len() + 64);

    let mut files_active = false;
    let mut files_indent = 0usize;
    let mut section = Option::<FileSection>::None;
    let mut section_indent = 0usize;
    let mut pending_path = Option::<String>::None;

    for line in manifest_text.split_inclusive('\n') {
        let trimmed = line.trim();
        let indent = line.len() - line.trim_start().len();

        if !files_active {
            if trimmed == "files:" {
                files_active = true;
                files_indent = indent;
                section = None;
            }
            output.push_str(line);
            continue;
        }

        // Inside the `files` block: a non-empty, non-comment line at or above
        // the block indent leaves the block. Inline comments after a key
        // (`files: # …`) are tolerated by comparing only the key part.
        if !trimmed.is_empty() && !trimmed.starts_with('#') && indent <= files_indent {
            let keyword = trimmed.split('#').next().unwrap_or(trimmed).trim_end();
            files_active = keyword == "files:";
            section = None;
            pending_path = None;
            if files_active {
                files_indent = indent;
            }
            output.push_str(line);
            continue;
        }

        let keyword = trimmed.split('#').next().unwrap_or(trimmed).trim_end();
        if keyword == "plugin:" || keyword == "gameFiles:" || keyword == "config:" {
            section = Some(match keyword {
                "plugin:" => FileSection::Plugin,
                "gameFiles:" => FileSection::GameFiles,
                _ => FileSection::Config,
            });
            section_indent = indent;
            pending_path = None;
            output.push_str(line);
            continue;
        }

        if let Some(active_section) = section {
            let keyword = trimmed.split('#').next().unwrap_or(trimmed).trim_end();
            if !trimmed.is_empty()
                && !trimmed.starts_with('#')
                && !trimmed.starts_with("- ")
                && keyword.ends_with(':')
                && indent <= section_indent
            {
                // A key that is not a list item at or above the entry indent
                // ends the section (e.g. the next top-level `files` sibling).
                section = None;
                pending_path = None;
                output.push_str(line);
                continue;
            }
            if let Some(path) = entry_path_value(trimmed) {
                pending_path = Some(path);
                output.push_str(line);
                continue;
            }
            if let Some((start, end)) = sha256_value_span(line) {
                let Some(path) = pending_path.clone() else {
                    return Err(PackError::Sha256Backfill {
                        path: "<sha256 line without preceding path>".to_string(),
                    });
                };
                let Some(position) = remaining.iter().position(|(entry_section, entry_path, _)| {
                    *entry_section == active_section && *entry_path == path
                }) else {
                    return Err(PackError::Sha256Backfill { path });
                };
                let (_, _, hash) = &remaining[position];
                let hash = hash.clone();
                remaining.remove(position);
                output.push_str(&line[..start]);
                output.push_str(&hash);
                output.push_str(&line[end..]);
                continue;
            }
        }

        output.push_str(line);
    }

    if let Some((_, path, _)) = remaining.first() {
        return Err(PackError::Sha256Backfill { path: path.clone() });
    }

    Ok(output)
}

/// Extract the `path` value from a `- path: <value>` entry line, ignoring an
/// inline `#` comment.
fn entry_path_value(trimmed: &str) -> Option<String> {
    let rest = trimmed.strip_prefix("- ")?.trim_start();
    let value = rest.strip_prefix("path:")?.trim();
    if value.starts_with('"') || value.starts_with('\'') {
        return unquote(value);
    }
    unquote(strip_inline_comment(value))
}

/// Locate the `sha256` scalar value span (start, end) in a raw line.
///
/// Handles double-quoted, single-quoted and plain scalars; plain scalars end
/// at an inline `#` comment or end of line.
fn sha256_value_span(line: &str) -> Option<(usize, usize)> {
    const KEY: &str = "sha256";
    let trimmed_start = line.len() - line.trim_start().len();
    let trimmed = line.trim_start();
    let after_prefix = trimmed.strip_prefix(KEY)?;
    let after_colon = after_prefix.strip_prefix(':')?;
    let spaces = after_colon.len() - after_colon.trim_start().len();
    let value_start = trimmed_start + KEY.len() + 1 + spaces;
    let value = line[value_start..].trim_end();
    if value.is_empty() {
        return None;
    }
    if let Some(stripped) = value.strip_prefix('"') {
        let close = stripped.find('"')?;
        if close == 0 {
            return None;
        }
        return Some((value_start + 1, value_start + 1 + close));
    }
    if let Some(stripped) = value.strip_prefix('\'') {
        let close = stripped.find('\'')?;
        if close == 0 {
            return None;
        }
        return Some((value_start + 1, value_start + 1 + close));
    }
    let content = value.split('#').next()?.trim_end();
    if content.is_empty() {
        return None;
    }
    Some((value_start, value_start + content.len()))
}

/// Strip surrounding quotes from a scalar value.
fn unquote(value: &str) -> Option<String> {
    if let Some(stripped) = value.strip_prefix('"') {
        return Some(stripped.strip_suffix('"')?.to_string());
    }
    if let Some(stripped) = value.strip_prefix('\'') {
        return Some(stripped.strip_suffix('\'')?.to_string());
    }
    Some(value.to_string())
}

/// Strip a trailing inline `#` comment from an unquoted scalar value.
fn strip_inline_comment(value: &str) -> &str {
    let before = value.split('#').next().unwrap_or(value);
    before.trim_end()
}

/// Lowercase hex for a SHA-256 digest.
fn hex(digest: &[u8]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn unique_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "rext-pack-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).expect("create sandbox");
        assert!(dir.starts_with(std::env::temp_dir()));
        dir
    }

    const PLACEHOLDER_A: &str = "0000000000000000000000000000000000000000000000000000000000000000";
    const PLACEHOLDER_B: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    /// Plugin project with comments, a private non-DLL file, config and
    /// gameFiles sections. The two `files` sha256 values are placeholders the
    /// packer replaces with recomputed digests; `originalInfo` keeps its
    /// placeholder untouched (only `files` sections are backfilled).
    fn write_project(dir: &Path, files_dll_hash: &str, files_readme_hash: &str) -> String {
        fs::create_dir_all(dir.join("payload/plugin")).expect("mkdir plugin");
        fs::create_dir_all(dir.join("payload/config")).expect("mkdir config");
        fs::create_dir_all(dir.join("payload/game_files")).expect("mkdir game_files");
        fs::write(dir.join("payload/plugin/example.dll"), b"plugin dll bytes").expect("write dll");
        fs::write(dir.join("payload/plugin/readme.txt"), b"private file").expect("write txt");
        fs::write(dir.join("payload/config/example.yaml"), b"config: true\n").expect("write cfg");
        fs::write(dir.join("payload/game_files/font.bin"), b"font bytes").expect("write font");
        let manifest = format!(
            "# example plugin manifest\nschemaVersion: 1\nkind: plugin\nname: Example\nversion: 1.0.0\n\
             rextcoreCompatVersion: 1.0.0\nentryDll: example.dll\n\n\
             originalInfo:\n  rwr_game.exe:\n    originalExeSha256: {PLACEHOLDER_A}\n\nfiles:\n\
             \x20 plugin:\n\
             \x20   - path: payload/plugin/example.dll\n\
             \x20     target: RExtPlugins/SubPlugins/Example/example.dll\n\
             \x20     sha256: {files_dll_hash} # recomputed on pack\n\
             \x20   - path: payload/plugin/readme.txt\n\
             \x20     target: RExtPlugins/SubPlugins/Example/readme.txt\n\
             \x20     sha256: {files_readme_hash}\n\
             \x20 gameFiles:\n\
             \x20   - path: payload/game_files/font.bin\n\
             \x20     target: media/font.bin\n\
             \x20     sha256: {PLACEHOLDER_B}\n\
             \x20 config:\n\
             \x20   - path: payload/config/example.yaml\n\
             \x20     target: RExtPlugins/Configs/Example/example.yaml\n\
             \x20     sha256: {PLACEHOLDER_B}\n"
        );
        fs::write(dir.join("manifest.yaml"), &manifest).expect("write manifest");
        manifest
    }

    fn digest_hex(bytes: &[u8]) -> String {
        hex(&Sha256::digest(bytes))
    }

    /// The manifest as it must look after packing: identical to the project
    /// manifest except the three `files` sha256 scalars.
    fn expected_packed_manifest(
        dir: &Path,
        files_dll_hash: &str,
        files_readme_hash: &str,
        files_font_hash: &str,
        files_config_hash: &str,
    ) -> String {
        let _ = dir;
        format!(
            "# example plugin manifest\nschemaVersion: 1\nkind: plugin\nname: Example\nversion: 1.0.0\n\
             rextcoreCompatVersion: 1.0.0\nentryDll: example.dll\n\n\
             originalInfo:\n  rwr_game.exe:\n    originalExeSha256: {PLACEHOLDER_A}\n\nfiles:\n\
             \x20 plugin:\n\
             \x20   - path: payload/plugin/example.dll\n\
             \x20     target: RExtPlugins/SubPlugins/Example/example.dll\n\
             \x20     sha256: {files_dll_hash} # recomputed on pack\n\
             \x20   - path: payload/plugin/readme.txt\n\
             \x20     target: RExtPlugins/SubPlugins/Example/readme.txt\n\
             \x20     sha256: {files_readme_hash}\n\
             \x20 gameFiles:\n\
             \x20   - path: payload/game_files/font.bin\n\
             \x20     target: media/font.bin\n\
             \x20     sha256: {files_font_hash}\n\
             \x20 config:\n\
             \x20   - path: payload/config/example.yaml\n\
             \x20     target: RExtPlugins/Configs/Example/example.yaml\n\
             \x20     sha256: {files_config_hash}\n"
        )
    }

    #[test]
    fn packs_valid_deterministic_project_preserving_comments() {
        let dir = unique_dir("valid");
        let dll_hex = digest_hex(b"plugin dll bytes");
        let readme_hex = digest_hex(b"private file");
        let font_hex = digest_hex(b"font bytes");
        let config_hex = digest_hex(b"config: true\n");
        let _original = write_project(&dir, PLACEHOLDER_A, PLACEHOLDER_B);

        let output = dir.join("Example-1.0.0.rextpkg");
        let report = pack_plugin(&dir, &output).expect("pack succeeds");
        // 4 directory entries + manifest + 4 payload files.
        assert_eq!(report.entries, 9);

        // Determinism: packing twice produces identical bytes.
        let second = dir.join("Example-1.0.0-repack.rextpkg");
        pack_plugin(&dir, &second).expect("repack succeeds");
        let first_bytes = fs::read(&output).expect("read first");
        let second_bytes = fs::read(&second).expect("read second");
        assert_eq!(first_bytes, second_bytes);

        // The produced archive passes the protocol validator.
        let validated = validate_package(&output).expect("valid package");
        assert_eq!(validated.manifest.name, "Example");
        assert_eq!(validated.entries.len(), 4);

        // Comment preservation + recomputed hashes in the packed manifest.
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(first_bytes.clone())).expect("open zip");
        let packed_manifest =
            std::io::read_to_string(archive.by_name("manifest.yaml").expect("manifest entry"))
                .expect("manifest text");
        let expected =
            expected_packed_manifest(&dir, &dll_hex, &readme_hex, &font_hex, &config_hex);
        assert_eq!(packed_manifest, expected);
        assert!(packed_manifest.contains("# example plugin manifest"));
        assert!(packed_manifest.contains("# recomputed on pack"));

        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn rejects_non_plugin_and_missing_sources() {
        let dir = unique_dir("reject");
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(
            dir.join("manifest.yaml"),
            "schemaVersion: 1\nkind: core\nname: SomeCore\nversion: 1.0.0\nrextcoreCompatVersion: 1.0.0\n\
             entryDll: core.dll\noriginalInfo:\n  rwr_game.exe:\n    \
             originalExeSha256: 303fdba4cf6e61075eb8d6a7a1f835eea995d25b37a265bfb6a17465b53d8fec\n\
             patchInfo:\n  patchProtocol: 1\n  replacements:\n    rwr_game.exe:\n      \
             patchedSectionFingerprint: null\n      writes:\n        - foa: 4096\n          \
             bytes: QSBQQUNLQUdFUiBQTEFDRUhPTERFUiBIWUJZVEU=\nfiles:\n  plugin:\n    \
             - path: payload/plugin/core.dll\n      target: RExtPlugins/RExtCore/core.dll\n      \
             sha256: 1111111111111111111111111111111111111111111111111111111111111111\n  \
             gameFiles: []\n  config: []\n",
        )
        .expect("write core manifest");
        let output = dir.join("out.rextpkg");
        let error = pack_plugin(&dir, &output).expect_err("core package rejected");
        assert_eq!(error.code(), "pack.not_plugin", "actual: {error}");
        assert_eq!(error.spec_ref(), "§9.14.2", "actual: {error}");
        assert!(!output.exists());

        let missing = unique_dir("missing");
        fs::remove_dir(&missing).expect("remove dir");
        let error = pack_plugin(&missing, &missing.join("out.rextpkg"))
            .expect_err("missing project rejected");
        assert_eq!(error.code(), "pack.source_missing");

        let no_manifest = unique_dir("nomanifest");
        fs::create_dir_all(&no_manifest).expect("mkdir");
        let error = pack_plugin(&no_manifest, &no_manifest.join("out.rextpkg"))
            .expect_err("manifest missing rejected");
        assert_eq!(error.code(), "pack.manifest_missing");

        fs::remove_dir_all(&dir).ok();
        fs::remove_dir_all(&missing).ok();
        fs::remove_dir_all(&no_manifest).ok();
    }

    #[test]
    fn missing_payload_source_is_reported() {
        let dir = unique_dir("missingsource");
        write_project(&dir, PLACEHOLDER_A, PLACEHOLDER_B);
        fs::remove_file(dir.join("payload/plugin/example.dll")).expect("remove dll");
        let error = pack_plugin(&dir, &dir.join("out.rextpkg"))
            .expect_err("missing payload source rejected");
        assert_eq!(error.code(), "pack.source_file_missing", "actual: {error}");
        assert_eq!(error.spec_ref(), "§9.14");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn backfill_preserves_quotes_comments_and_line_endings() {
        let dir = unique_dir("backfill-edges");
        fs::create_dir_all(dir.join("payload/plugin")).expect("mkdir");
        fs::write(dir.join("payload/plugin/example.dll"), b"plugin dll bytes").expect("write dll");
        let dll_hex = digest_hex(b"plugin dll bytes");
        // Single-quoted sha256, inline comment on the path line, CRLF line
        // endings, no trailing newline.
        let manifest = "files:\n  plugin:\n    - path: payload/plugin/example.dll # the dll\n\
             \x20     sha256: '0000000000000000000000000000000000000000000000000000000000000000'\r\n\
             \x20 gameFiles: []\n\x20 config: []\n";
        fs::write(dir.join("manifest.yaml"), manifest).expect("write manifest");
        let packed = replace_sha256_values(
            manifest,
            &[(
                FileSection::Plugin,
                "payload/plugin/example.dll".into(),
                dll_hex.clone(),
            )],
        )
        .expect("backfill succeeds");
        let expected = "files:\n  plugin:\n    - path: payload/plugin/example.dll # the dll\n\
             \x20     sha256: '"
            .to_string()
            + &dll_hex
            + "'\r\n  gameFiles: []\n  config: []\n";
        assert_eq!(packed, expected);
        // sha256 appearing before any path line is a structured error.
        let wrong_order = "files:\n  plugin:\n    - sha256: 0000000000000000000000000000000000000000000000000000000000000000\n      path: payload/plugin/example.dll\n";
        let error = replace_sha256_values(
            wrong_order,
            &[(
                FileSection::Plugin,
                "payload/plugin/example.dll".into(),
                dll_hex,
            )],
        )
        .expect_err("sha256 before path rejected");
        assert_eq!(error.code(), "pack.sha256_backfill");
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn pack_failure_leaves_no_temp_or_output() {
        let dir = unique_dir("atomic");
        let project = dir.join("project");
        write_project(&project, PLACEHOLDER_A, PLACEHOLDER_B);
        // `out` lives inside a directory that does not exist, so archive
        // creation fails after the manifest backfill succeeded.
        let output = dir.join("missing-dir").join("out.rextpkg");
        assert!(pack_plugin(&project, &output).is_err());
        assert!(!output.exists());
        let leftovers: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("list sandbox")
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().contains(".tmp-"))
            })
            .collect();
        assert!(
            leftovers.is_empty(),
            "temp files left behind: {leftovers:?}"
        );
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn packing_replaces_existing_output_atomically() {
        let dir = unique_dir("replace");
        let project = dir.join("project");
        write_project(&project, PLACEHOLDER_A, PLACEHOLDER_B);
        let output = dir.join("out.rextpkg");
        fs::write(&output, b"previous package that must be replaced").expect("seed output");
        pack_plugin(&project, &output).expect("pack succeeds");
        assert!(validate_package(&output).is_ok());
        assert!(!output
            .with_extension(format!("tmp-{}", std::process::id()))
            .exists());
        fs::remove_dir_all(&dir).ok();
    }

    #[test]
    #[ignore = "requires REXT_SAMPLE_ZIP pointing at the sample container zip"]
    fn sample_enhanced_ux_round_trip_is_entry_identical() {
        let Some(sample) = std::env::var_os("REXT_SAMPLE_ZIP") else {
            return;
        };
        let mut container =
            zip::ZipArchive::new(std::fs::File::open(sample).expect("open sample zip"))
                .expect("open sample zip");
        let mut inner = container
            .by_name("EnhancedUX-1.0.0.rextpkg")
            .expect("sample package inside container");
        let mut original_bytes = Vec::new();
        std::io::Read::read_to_end(&mut inner, &mut original_bytes).expect("read package");

        let dir = unique_dir("roundtrip");
        // Restore the project directory from the original package entries.
        let mut original =
            zip::ZipArchive::new(std::io::Cursor::new(original_bytes.clone())).expect("open");
        let original_names: Vec<String> = original
            .file_names()
            .map(|name| name.expect("utf-8 zip entry name").into_owned())
            .collect();
        for entry in &original_names {
            let mut file = original.by_name(entry).expect("entry");
            if file.is_dir() {
                fs::create_dir_all(dir.join(entry)).expect("mkdir from zip");
            } else {
                if let Some(parent) = dir.join(entry).parent() {
                    fs::create_dir_all(parent).expect("mkdir parent");
                }
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut file, &mut bytes).expect("read entry bytes");
                fs::write(dir.join(entry), &bytes).expect("write entry");
            }
        }

        let output = dir.join("EnhancedUX-1.0.0.rextpkg");
        pack_plugin(&dir, &output).expect("repack sample project");

        // Entry-level comparison: names in order, uncompressed sizes, CRC-32,
        // DOS date and compression method. Compressed sizes may differ
        // because the deflate encoder implementations differ (documented
        // deviation).
        let mut packed =
            zip::ZipArchive::new(std::fs::File::open(&output).expect("open packed")).expect("ok");
        let packed_names: Vec<String> = packed
            .file_names()
            .map(|name| name.expect("utf-8 zip entry name").into_owned())
            .collect();
        assert_eq!(packed_names, original_names);
        for name in &original_names {
            let expected = original.by_name(name).expect("original entry");
            let produced = packed.by_name(name).expect("packed entry");
            assert_eq!(produced.size(), expected.size(), "size for {name}");
            assert_eq!(produced.crc32(), expected.crc32(), "crc for {name}");
            assert_eq!(
                produced.last_modified(),
                expected.last_modified(),
                "date for {name}"
            );
            assert_eq!(
                produced.compression(),
                expected.compression(),
                "compression for {name}"
            );
        }

        fs::remove_dir_all(&dir).ok();
    }
}
