//! Read-only config and log browser commands for installed RExt plugins.
//!
//! Files live under `<game>/RExtPlugins/Configs/<plugin>/` and
//! `<game>/RExtPlugins/Logs/<plugin>/` (spec §4). Every path is strictly
//! validated to stay inside that plugin's directory so crafted names or
//! relative paths cannot escape.

use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use tauri::AppHandle;
use tauri_plugin_opener::OpenerExt;
use walkdir::WalkDir;

use super::error::SerializedError;
use super::process::ensure_game_dir_configured;
use crate::rext::installer::{ensure_directory_if_present, CONFIGS_REL, LOGS_REL};
use crate::utils::native_separators;

/// Maximum bytes returned by [`rext_read_plugin_file`] (512 KiB).
const MAX_READ_BYTES: u64 = 512 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFileEntryView {
    /// Relative path using forward slashes inside the plugin's config/log dir.
    pub rel_path: String,
    /// File name only.
    pub name: String,
    /// File size in bytes.
    pub size: u64,
    /// Modification time in ms since Unix epoch (`0` if unavailable).
    pub modified_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PluginFileContentView {
    pub path: String,
    pub content: String,
    pub size: u64,
    pub truncated: bool,
}

fn validate_single_segment(segment: &str, label: &str) -> Result<(), SerializedError> {
    if segment.is_empty() || segment.contains('/') || segment.contains('\\') {
        return Err(SerializedError::new(
            "installer.invalid_path",
            "§4",
            format!("invalid {label}: {segment}"),
        ));
    }
    let mut parts = Path::new(segment).components();
    match (parts.next(), parts.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err(SerializedError::new(
            "installer.invalid_path",
            "§4",
            format!("invalid {label}: {segment}"),
        )),
    }
}

fn validate_rel_path(rel_path: &str) -> Result<PathBuf, SerializedError> {
    if rel_path.is_empty() {
        return Err(SerializedError::new(
            "installer.invalid_path",
            "§4",
            "empty relative file path",
        ));
    }
    let mut clean = PathBuf::new();
    for component in Path::new(rel_path).components() {
        match component {
            Component::Normal(seg) => clean.push(seg),
            _ => {
                return Err(SerializedError::new(
                    "installer.invalid_path",
                    "§4",
                    format!("unsafe relative file path: {rel_path}"),
                ));
            }
        }
    }
    Ok(clean)
}

fn plugin_kind_dir(
    game_dir: &str,
    plugin_name: &str,
    kind: &str,
) -> Result<PathBuf, SerializedError> {
    let normalized_game_dir =
        ensure_game_dir_configured(Path::new(game_dir), "rext.game_dir_not_configured")?;
    validate_single_segment(plugin_name, "plugin name")?;
    let rel_root = match kind {
        "config" => CONFIGS_REL,
        "log" => LOGS_REL,
        other => {
            return Err(SerializedError::new(
                "installer.invalid_file_kind",
                "§4",
                format!("unsupported plugin file kind: {other}"),
            ));
        }
    };
    let relative = format!("{rel_root}/{plugin_name}");
    ensure_directory_if_present(&normalized_game_dir, &relative).map_err(|error| {
        let code = match error {
            crate::rext::installer::InstallerError::Io { .. } => "installer.io_error",
            _ => "installer.invalid_path",
        };
        SerializedError::new(code, "§4", error.to_string())
    })?;
    Ok(normalized_game_dir.join(rel_root).join(plugin_name))
}

fn list_files_in_dir(dir: &Path, kind: &str) -> Result<Vec<PluginFileEntryView>, SerializedError> {
    match fs::metadata(dir) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => {
            return Err(SerializedError::new(
                "installer.io_error",
                "§4",
                format!("expected directory: {}", dir.display()),
            ));
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(err) => {
            return Err(SerializedError::new(
                "installer.io_error",
                "§4",
                format!("cannot read directory: {err}"),
            ));
        }
    }

    let mut entries = Vec::new();
    for item in WalkDir::new(dir)
        .follow_links(false)
        .follow_root_links(false)
    {
        let entry = item.map_err(|err| {
            SerializedError::new(
                "installer.io_error",
                "§4",
                format!("directory traversal failed: {err}"),
            )
        })?;
        if !entry.file_type().is_file() {
            continue;
        }
        let path = entry.path();
        let rel = path.strip_prefix(dir).map_err(|err| {
            SerializedError::new(
                "installer.io_error",
                "§4",
                format!("failed to compute relative path: {err}"),
            )
        })?;
        // Convert the relative path as a whole; never silently drop non-UTF-8 segments.
        let Some(rel_str) = rel.to_str() else {
            return Err(SerializedError::new(
                "installer.invalid_path",
                "§4",
                format!("non-UTF-8 path encountered: {}", rel.display()),
            ));
        };
        #[cfg(windows)]
        let rel_path = rel_str.replace('\\', "/");
        #[cfg(not(windows))]
        let rel_path = rel_str.to_string();
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| {
                SerializedError::new(
                    "installer.invalid_path",
                    "§4",
                    format!("non-UTF-8 filename encountered: {}", path.display()),
                )
            })?
            .to_string();
        let meta = entry.metadata().map_err(|err| {
            SerializedError::new(
                "installer.io_error",
                "§4",
                format!("cannot read file metadata: {err}"),
            )
        })?;
        let size = meta.len();
        let modified_ms = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        entries.push(PluginFileEntryView {
            rel_path,
            name,
            size,
            modified_ms,
        });
    }

    if kind == "log" {
        // Newest logs first.
        entries.sort_by(|a, b| {
            b.modified_ms
                .cmp(&a.modified_ms)
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
    } else {
        entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    }
    Ok(entries)
}

/// Drop leading UTF-8 continuation bytes after seeking to an arbitrary tail offset.
fn trim_leading_utf8_continuation(bytes: &[u8]) -> &[u8] {
    let mut start = 0;
    while start < bytes.len() && start < 3 && (bytes[start] & 0b1100_0000) == 0b1000_0000 {
        start += 1;
    }
    &bytes[start..]
}

/// Drop a trailing incomplete UTF-8 sequence after reading a bounded head slice,
/// preserving malformed byte sequences (e.g. `E0 80`) for lossy decoding.
fn trim_trailing_incomplete_utf8(bytes: &[u8]) -> &[u8] {
    let len = bytes.len();
    if len == 0 {
        return bytes;
    }
    let check_start = len.saturating_sub(3);
    for i in (check_start..len).rev() {
        let b = bytes[i];
        if (0x80..=0xBF).contains(&b) {
            continue;
        }
        if b < 0x80 {
            return bytes;
        }
        return match std::str::from_utf8(&bytes[i..]) {
            Err(err) if err.error_len().is_none() => &bytes[..i],
            _ => bytes,
        };
    }
    bytes
}

fn read_file_bounded(path: &Path, tail: bool) -> Result<PluginFileContentView, SerializedError> {
    let mut file = File::open(path).map_err(|e| {
        SerializedError::new("installer.io_error", "§4", format!("open failed: {e}"))
    })?;
    let mut size = file
        .metadata()
        .map_err(|e| SerializedError::new("installer.io_error", "§4", format!("stat failed: {e}")))?
        .len();

    let mut truncated = size > MAX_READ_BYTES;
    let mut bytes = Vec::with_capacity(size.min(MAX_READ_BYTES) as usize);
    if truncated && tail {
        file.seek(SeekFrom::Start(size - MAX_READ_BYTES))
            .map_err(|e| {
                SerializedError::new("installer.io_error", "§4", format!("seek failed: {e}"))
            })?;
    }
    (&mut file)
        .take(size.min(MAX_READ_BYTES))
        .read_to_end(&mut bytes)
        .map_err(|e| {
            SerializedError::new("installer.io_error", "§4", format!("read failed: {e}"))
        })?;

    // If a running plugin truncated/rotated the log between metadata() and read,
    // our tail seek offset may have landed past EOF. Recheck once and retry.
    if truncated && tail && bytes.is_empty() {
        let current_size = file
            .metadata()
            .map_err(|e| {
                SerializedError::new("installer.io_error", "§4", format!("stat failed: {e}"))
            })?
            .len();
        if current_size < size {
            size = current_size;
            truncated = size > MAX_READ_BYTES;
            let start = if truncated { size - MAX_READ_BYTES } else { 0 };
            file.seek(SeekFrom::Start(start)).map_err(|e| {
                SerializedError::new("installer.io_error", "§4", format!("seek failed: {e}"))
            })?;
            bytes.clear();
            (&mut file)
                .take(size.min(MAX_READ_BYTES))
                .read_to_end(&mut bytes)
                .map_err(|e| {
                    SerializedError::new("installer.io_error", "§4", format!("read failed: {e}"))
                })?;
        }
    }

    let slice = if !truncated {
        bytes.as_slice()
    } else if tail {
        trim_leading_utf8_continuation(&bytes)
    } else {
        trim_trailing_incomplete_utf8(&bytes)
    };

    Ok(PluginFileContentView {
        path: native_separators(path).to_string_lossy().into_owned(),
        content: String::from_utf8_lossy(slice).into_owned(),
        size,
        truncated,
    })
}

pub(super) fn list_plugin_files(
    game_dir: &str,
    name: &str,
    kind: &str,
) -> Result<Vec<PluginFileEntryView>, SerializedError> {
    let dir = plugin_kind_dir(game_dir, name, kind)?;
    list_files_in_dir(&dir, kind)
}

pub(super) fn read_plugin_file(
    game_dir: &str,
    name: &str,
    kind: &str,
    rel_path: &str,
) -> Result<PluginFileContentView, SerializedError> {
    let dir = plugin_kind_dir(game_dir, name, kind)?;
    let clean_rel = validate_rel_path(rel_path)?;
    let canonical_dir = fs::canonicalize(&dir).map_err(|e| {
        SerializedError::new(
            "installer.io_error",
            "§4",
            format!("directory unavailable: {e}"),
        )
    })?;
    let target = fs::canonicalize(dir.join(clean_rel)).map_err(|e| {
        SerializedError::new("installer.io_error", "§4", format!("file not found: {e}"))
    })?;
    if !target.starts_with(&canonical_dir) || !target.is_file() {
        return Err(SerializedError::new(
            "installer.invalid_path",
            "§4",
            "path escapes plugin directory",
        ));
    }
    read_file_bounded(&target, kind == "log")
}

pub(super) fn open_plugin_dir(
    app: AppHandle,
    game_dir: &str,
    name: &str,
    kind: &str,
) -> Result<(), SerializedError> {
    let dir = plugin_kind_dir(game_dir, name, kind)?;
    if !dir.is_dir() {
        return Err(SerializedError::new(
            "installer.dir_missing",
            "§4",
            format!("directory does not exist: {}", dir.display()),
        ));
    }
    let native = native_separators(&dir);
    app.opener()
        .open_path(native.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| SerializedError::new("installer.io_error", "§4", e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn rejects_traversal_segments_and_paths() {
        assert!(validate_single_segment("../foo", "plugin").is_err());
        assert!(validate_single_segment("foo/bar", "plugin").is_err());
        assert!(validate_single_segment("MyPlugin", "plugin").is_ok());

        assert!(validate_rel_path("../secret.log").is_err());
        assert!(validate_rel_path("").is_err());
        assert!(validate_rel_path("nested/config.yaml").is_ok());
    }

    #[test]
    fn lists_and_truncates_large_log_tail() {
        let tmp = TempDir::new().unwrap();
        let log_dir = tmp.path().join(LOGS_REL).join("Demo");
        fs::create_dir_all(&log_dir).unwrap();
        let log_file = log_dir.join("demo.log");
        let mut content = vec![b'A'; (MAX_READ_BYTES as usize) + 64];
        content.extend_from_slice(b"TAIL_MARKER");
        fs::write(&log_file, content).unwrap();

        let entries = list_files_in_dir(&log_dir, "log").unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].rel_path, "demo.log");

        let read = read_file_bounded(&log_file, true).unwrap();
        assert!(read.truncated);
        assert!(read.content.ends_with("TAIL_MARKER"));
        assert_eq!(read.content.len(), MAX_READ_BYTES as usize);
    }

    #[test]
    fn preserves_utf8_boundaries_and_handles_missing_empty_and_exact_files() {
        let tmp = TempDir::new().unwrap();
        let missing = tmp.path().join("nope");
        assert!(list_files_in_dir(&missing, "log").unwrap().is_empty());

        let file_instead_of_dir = tmp.path().join("not_a_dir");
        fs::write(&file_instead_of_dir, "x").unwrap();
        assert!(list_files_in_dir(&file_instead_of_dir, "config").is_err());

        // Empty file
        let empty = tmp.path().join("empty.cfg");
        fs::write(&empty, b"").unwrap();
        let empty_view = read_file_bounded(&empty, false).unwrap();
        assert!(!empty_view.truncated);
        assert_eq!(empty_view.content, "");

        // Exact limit file
        let exact = tmp.path().join("exact.cfg");
        fs::write(&exact, vec![b'B'; MAX_READ_BYTES as usize]).unwrap();
        let exact_view = read_file_bounded(&exact, false).unwrap();
        assert!(!exact_view.truncated);
        assert_eq!(exact_view.content.len(), MAX_READ_BYTES as usize);

        // Multi-byte UTF-8 boundary on tail and head truncation (no U+FFFD replacement char)
        let utf8_file = tmp.path().join("utf8.log");
        let chunk = "汉".repeat((MAX_READ_BYTES as usize / 3) + 10);
        // Shift by 1 byte so both head and tail slices land inside a 3-byte char.
        let mut payload = b"a".to_vec();
        payload.extend_from_slice(chunk.as_bytes());
        fs::write(&utf8_file, payload).unwrap();

        let tail = read_file_bounded(&utf8_file, true).unwrap();
        assert!(tail.truncated);
        assert!(!tail.content.contains('\u{FFFD}'));

        let head = read_file_bounded(&utf8_file, false).unwrap();
        assert!(head.truncated);
        assert!(!head.content.contains('\u{FFFD}'));

        // Malformed trailing byte sequence (0xE2 0xFF) must not be silently dropped.
        assert_eq!(
            trim_trailing_incomplete_utf8(&[b'a', 0xE2, 0xFF]),
            &[b'a', 0xE2, 0xFF]
        );
        assert_eq!(trim_trailing_incomplete_utf8(&[b'a', 0xE6, 0xB1]), &[b'a']);
    }
}
