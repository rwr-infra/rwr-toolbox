//! Texture / icon resource helpers for item icon rendering.

use std::path::PathBuf;

fn resolve_icon_path(item_file_path: &str, icon_filename: &str) -> Result<PathBuf, String> {
    let item_path = PathBuf::from(item_file_path);
    let item_dir = item_path
        .parent()
        .ok_or("Invalid item path: cannot get parent directory")?;

    // textures/ is a sibling to items/ folder
    let textures_dir = item_dir
        .parent()
        .ok_or("Invalid item path: cannot get grandparent directory")?
        .join("textures");

    let icon_path = textures_dir.join(icon_filename);

    if !icon_path.exists() {
        return Err(format!(
            "Icon file not found: {} (expected at: {})",
            icon_filename,
            icon_path.display()
        ));
    }

    Ok(icon_path)
}

/// Resolve the absolute path to a texture file for item icon rendering.
pub(super) fn item_texture_path(
    item_file_path: &str,
    icon_filename: &str,
) -> Result<String, String> {
    let icon_path = resolve_icon_path(item_file_path, icon_filename)?;

    let canonical = icon_path
        .canonicalize()
        .map_err(|e| format!("Failed to resolve icon path: {}", e))?;

    Ok(canonical.to_string_lossy().to_string())
}

/// Read an item icon file and encode it as a base64 data URL.
pub(super) fn item_icon_base64(
    item_file_path: &str,
    icon_filename: &str,
) -> Result<String, String> {
    use base64::Engine;
    use std::fs;

    let icon_path = resolve_icon_path(item_file_path, icon_filename)?;

    // Read image file
    let image_data =
        fs::read(&icon_path).map_err(|e| format!("Failed to read icon file: {}", e))?;

    // Detect MIME type from extension
    let mime_type = match icon_path.extension().and_then(|e| e.to_str()) {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        _ => "image/png", // Default to PNG
    };

    // Encode to base64
    let base64_string = base64::engine::general_purpose::STANDARD.encode(&image_data);

    Ok(format!("data:{};base64,{}", mime_type, base64_string))
}
