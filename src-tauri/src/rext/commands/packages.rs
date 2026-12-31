use std::fs::File;
use std::io::Read;
use std::path::Path;

use zip::ZipArchive;

use crate::rext::manifest::parse_manifest_bytes;
use crate::rext::package::{validate_package, PackageError, ValidatedPackage};

use super::error::SerializedError;

/// Blocking body of [`rext_package_kind`], shared with the tests.
pub(super) fn package_kind_blocking(package_path: String) -> Result<String, SerializedError> {
    validate_package(Path::new(&package_path))
        .map(|package| package.manifest.kind.as_str().to_string())
        .map_err(SerializedError::from)
}

/// Largest preview image the UI accepts as a thumbnail. A larger manifest
/// `preview` is skipped instead of being base64-inflated into the webview.
const PREVIEW_MAX_BYTES: u64 = 5 * 1024 * 1024;
/// Largest `manifest.yaml` the preview pre-scan reads. A larger manifest
/// falls through to full validation, which owns its own limits.
const PREVIEW_MANIFEST_MAX_BYTES: u64 = 1024 * 1024;

/// Declared uncompressed size of the manifest preview entry (spec §3.2).
///
/// Returns `None` when the archive cannot be inspected cheaply; full package
/// validation then decides. Avoids extracting a preview before the size cap
/// is known.
fn declared_preview_size(package_path: &Path) -> Option<u64> {
    let file = File::open(package_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;

    let mut manifest_bytes = Vec::new();
    {
        let mut manifest_entry = archive.by_name("manifest.yaml").ok()?;
        if manifest_entry.size() > PREVIEW_MANIFEST_MAX_BYTES {
            return None;
        }
        manifest_entry.read_to_end(&mut manifest_bytes).ok()?;
    }
    let preview = parse_manifest_bytes(&manifest_bytes).ok()?.preview?;

    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index).ok()?;
        if !entry.is_dir()
            && entry
                .name()
                .is_ok_and(|name| name.eq_ignore_ascii_case(&preview))
        {
            return Some(entry.size());
        }
    }
    None
}

/// MIME type of the declared preview file, derived from its extension
/// (spec §3.2). Unknown extensions fall back to PNG.
pub(super) fn preview_mime(file_name: &str) -> &'static str {
    let extension = Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default();
    if extension.eq_ignore_ascii_case("jpg") || extension.eq_ignore_ascii_case("jpeg") {
        "image/jpeg"
    } else if extension.eq_ignore_ascii_case("webp") {
        "image/webp"
    } else if extension.eq_ignore_ascii_case("gif") {
        "image/gif"
    } else if extension.eq_ignore_ascii_case("svg") {
        "image/svg+xml"
    } else if extension.eq_ignore_ascii_case("bmp") {
        "image/bmp"
    } else {
        "image/png"
    }
}

/// Encode the optional preview image of a validated package as a data URL
/// (spec §3.2). `None` when the manifest declares no preview.
pub(super) fn preview_data_url(package: &ValidatedPackage) -> Option<String> {
    use base64::Engine;

    let bytes = package.preview.as_deref()?;
    let file_name = package.manifest.preview.as_deref()?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Some(format!("data:{};base64,{encoded}", preview_mime(file_name)))
}

/// Blocking body of [`rext_package_preview`], shared with the tests.
pub(super) fn package_preview_blocking(
    package_path: String,
) -> Result<Option<String>, PackageError> {
    let path = Path::new(&package_path);
    if declared_preview_size(path).is_some_and(|size| size > PREVIEW_MAX_BYTES) {
        return Ok(None);
    }

    match validate_package(path) {
        Ok(package) => {
            // A zip entry can lie about its uncompressed size; the bytes
            // read are the last word.
            if package
                .preview
                .as_ref()
                .is_some_and(|bytes| bytes.len() as u64 > PREVIEW_MAX_BYTES)
            {
                return Ok(None);
            }
            Ok(preview_data_url(&package))
        }
        Err(PackageError::PreviewMissing { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}
