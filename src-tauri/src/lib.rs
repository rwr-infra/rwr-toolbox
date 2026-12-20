mod directories;
mod events;
mod game_log;
mod hotkeys;
mod items;
mod localization;
mod ping;
pub mod rext;
mod rwrmi;
mod steam_launch;
pub mod steam_library;
mod utils;
mod version_check;
mod weapons;

pub use events::ScanEvent;

use serde::{Deserialize, Serialize};
use std::time::Duration;
use tauri::Manager;
use tauri_plugin_http::reqwest::{Client, Url};

/// System theme detection result
#[derive(Debug, Serialize, Deserialize)]
pub struct SystemTheme {
    /// Detected theme: "light" or "dark" or null if detection failed
    #[serde(rename = "themeType")]
    pub theme_type: Option<String>,
    /// Unix timestamp when detection was performed
    #[serde(rename = "detectedAt")]
    pub detected_at: u64,
    /// Platform where theme was detected
    pub platform: String,
}

/// User's theme preference
#[derive(Debug, Serialize, Deserialize)]
pub struct ThemePreference {
    /// User's selected theme: "light", "dark", or "auto" for OS detection
    #[serde(rename = "themeType")]
    pub theme_type: String,
    /// Whether theme was auto-detected from OS
    #[serde(rename = "isAutoDetect")]
    pub is_auto_detect: bool,
    /// Unix timestamp of last update
    #[serde(rename = "lastUpdated")]
    pub last_updated: u64,
    /// Actual detected OS theme (only set when themeType="auto")
    #[serde(rename = "autoDetectedTheme", skip_serializing_if = "Option::is_none")]
    pub auto_detected_theme: Option<String>,
}

/// Detect the operating system's current theme preference
#[tauri::command]
async fn get_system_theme(app: tauri::AppHandle) -> Result<SystemTheme, String> {
    let platform = std::env::consts::OS;
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    let window_theme = detect_window_theme(&app);
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let window_theme = {
        let _ = &app;
        None
    };
    let theme_type = match window_theme {
        Some(theme) => theme,
        None => detect_theme_for_platform(platform)?,
    };
    let detected_at = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| format!("Time error: {}", e))?
        .as_secs();

    Ok(SystemTheme {
        theme_type: Some(theme_type),
        detected_at,
        platform: platform.to_string(),
    })
}

/// Detect theme from the main window's current theme; returns None if unavailable.
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn detect_window_theme(app: &tauri::AppHandle) -> Option<String> {
    let window = app.get_webview_window("main")?;
    match window.theme() {
        Ok(tauri::Theme::Dark) => Some("dark".to_string()),
        Ok(_) => Some("light".to_string()),
        Err(_) => None,
    }
}

/// Get the user's saved theme preference from the store
#[tauri::command]
async fn get_theme_preference(app: tauri::AppHandle) -> Result<Option<ThemePreference>, String> {
    use std::fs;
    use std::io::Read;

    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Failed to get config dir: {}", e))?;

    let theme_file = config_dir.join("theme-preference.json");

    if !theme_file.exists() {
        return Ok(None);
    }

    let mut file =
        fs::File::open(&theme_file).map_err(|e| format!("Failed to open theme file: {}", e))?;

    let mut contents = String::new();
    file.read_to_string(&mut contents)
        .map_err(|e| format!("Failed to read theme file: {}", e))?;

    let preference: ThemePreference = serde_json::from_str(&contents)
        .map_err(|e| format!("Failed to parse theme file: {}", e))?;

    Ok(Some(preference))
}

/// Save the user's theme preference to the store
#[tauri::command]
async fn set_theme_preference(
    app: tauri::AppHandle,
    preference: ThemePreference,
) -> Result<(), String> {
    use std::fs;

    let config_dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Failed to get config dir: {}", e))?;

    // Create config directory if it doesn't exist
    fs::create_dir_all(&config_dir).map_err(|e| format!("Failed to create config dir: {}", e))?;

    let theme_file = config_dir.join("theme-preference.json");

    let json = serde_json::to_string_pretty(&preference)
        .map_err(|e| format!("Failed to serialize preference: {}", e))?;

    fs::write(&theme_file, json).map_err(|e| format!("Failed to write theme file: {}", e))?;

    Ok(())
}

/// Platform-specific theme detection
fn detect_theme_for_platform(platform: &str) -> Result<String, String> {
    match platform {
        #[cfg(target_os = "macos")]
        "macos" => detect_theme_macos(),
        #[cfg(not(target_os = "macos"))]
        "macos" => Err("macOS theme detection is not available on this platform".to_string()),
        "linux" => detect_theme_linux(),
        #[cfg(target_os = "windows")]
        "windows" => detect_theme_windows(),
        #[cfg(not(target_os = "windows"))]
        "windows" => Err("Windows theme detection is not available on this platform".to_string()),
        _ => Err(format!(
            "Theme detection is not supported on platform: {platform}"
        )),
    }
}

/// Detect theme on macOS using defaults command
#[cfg(target_os = "macos")]
fn detect_theme_macos() -> Result<String, String> {
    use std::process::Command;

    let output = Command::new("defaults")
        .args(["read", "-g", "AppleInterfaceStyle"])
        .output();

    match output {
        Ok(out) if String::from_utf8_lossy(&out.stdout).contains("Dark") => Ok("dark".to_string()),
        Ok(_) => Ok("light".to_string()),
        Err(e) => Err(format!("Failed to run defaults command: {e}")), // Fallback if command fails
    }
}

/// Detect theme on Linux using gsettings (GNOME)
fn detect_theme_linux() -> Result<String, String> {
    use std::process::Command;

    let output = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "gtk-theme"])
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let theme = String::from_utf8_lossy(&out.stdout);
            // Check if theme name contains "dark" (case-insensitive)
            if theme.to_lowercase().contains("dark") {
                Ok("dark".to_string())
            } else {
                Ok("light".to_string())
            }
        }
        Ok(out) => Err(format!(
            "gsettings command failed with status: {}",
            out.status
        )),
        Err(e) => Err(format!("Failed to run gsettings command: {e}")),
    }
}

/// Detect theme on Windows using registry
/// Reads HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme
/// where 0 = dark and 1 = light.
#[cfg(target_os = "windows")]
fn detect_theme_windows() -> Result<String, String> {
    use std::os::windows::process::CommandExt;
    use std::process::Command;

    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let output = Command::new("reg")
        .args([
            "query",
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize",
            "/v",
            "AppsUseLightTheme",
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output();

    match output {
        Ok(out) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            windows_theme_from_use_light(parse_windows_apps_use_light_theme(&stdout))
                .map(str::to_string)
        }
        Ok(out) => Err(format!("reg query failed with status: {}", out.status)),
        Err(e) => Err(format!("Failed to run reg query: {e}")),
    }
}

/// Map a parsed `AppsUseLightTheme` value to a theme string.
/// `Some(true)` is light, `Some(false)` is dark, `None` is an error.
#[cfg(any(target_os = "windows", test))]
fn windows_theme_from_use_light(use_light_theme: Option<bool>) -> Result<&'static str, String> {
    match use_light_theme {
        Some(true) => Ok("light"),
        Some(false) => Ok("dark"),
        None => Err("Could not read AppsUseLightTheme from registry".to_string()),
    }
}

/// Parse the `AppsUseLightTheme` value from `reg query` output.
/// Returns `Some(true)` for light (`0x1`), `Some(false)` for dark (`0x0`),
/// or `None` if the value is missing or unrecognized.
#[cfg(any(target_os = "windows", test))]
fn parse_windows_apps_use_light_theme(output: &str) -> Option<bool> {
    for line in output.lines() {
        let mut tokens = line.split_whitespace();
        if tokens.next() != Some("AppsUseLightTheme") {
            continue;
        }
        // Format: `AppsUseLightTheme    REG_DWORD    0x0`
        let _value_type = tokens.next();
        let value = tokens.next()?;
        let hex = value
            .strip_prefix("0x")
            .or_else(|| value.strip_prefix("0X"))?;
        return match u32::from_str_radix(hex, 16).ok()? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        };
    }
    None
}

/// Default timeout for `proxy_fetch` when the caller passes none.
const DEFAULT_PROXY_TIMEOUT_MS: u64 = 30_000;
/// Smallest timeout accepted by `proxy_fetch`, in milliseconds.
const MIN_PROXY_TIMEOUT_MS: u64 = 1;
/// Largest timeout accepted by `proxy_fetch`, in milliseconds.
const MAX_PROXY_TIMEOUT_MS: u64 = 120_000;

/// Resolve the effective `proxy_fetch` timeout, defaulting to 30 s and
/// clamping explicit values to `[1ms, 120s]`.
fn proxy_timeout_ms(timeout_ms: Option<u64>) -> u64 {
    timeout_ms
        .unwrap_or(DEFAULT_PROXY_TIMEOUT_MS)
        .clamp(MIN_PROXY_TIMEOUT_MS, MAX_PROXY_TIMEOUT_MS)
}

/// Parse a `proxy_fetch` URL and reject schemes other than `http`/`https`.
fn validate_proxy_url(url: &str) -> Result<Url, String> {
    let parsed = Url::parse(url).map_err(|e| format!("Invalid URL: {}", e))?;
    match parsed.scheme() {
        "http" | "https" => Ok(parsed),
        scheme => Err(format!("Unsupported URL scheme: {}", scheme)),
    }
}

/// Simple text fetch proxy to bypass WebView CORS.
#[tauri::command]
async fn proxy_fetch(url: &str, timeout_ms: Option<u64>) -> Result<String, String> {
    let parsed = validate_proxy_url(url)?;
    let client = Client::builder()
        .timeout(Duration::from_millis(proxy_timeout_ms(timeout_ms)))
        .build()
        .map_err(|e| format!("Client build error: {}", e))?;

    let res = client
        .get(parsed)
        .send()
        .await
        .map_err(|e| format!("Request error: {}", e.without_url()))?;

    let status = res.status();
    let text = res
        .text()
        .await
        .map_err(|e| format!("Read body error: {}", e.without_url()))?;

    if status.is_success() {
        Ok(text)
    } else {
        Err(format!(
            "HTTP {} {}",
            status.as_u16(),
            status.canonical_reason().unwrap_or("")
        ))
    }
}

/// Get project changelog from bundled CHANGELOG.md
#[tauri::command]
async fn get_changelog(app: tauri::AppHandle) -> Result<String, String> {
    use std::fs;
    use tauri::Manager;

    // Try resolving via Tauri's Resource base directory (works for both dev & production)
    let resolved = app
        .path()
        .resolve("CHANGELOG.md", tauri::path::BaseDirectory::Resource);

    let path = match resolved {
        Ok(p) if p.exists() => p,
        _ => {
            // Fallback: current working dir (dev mode when cwd is project root)
            std::env::current_dir()
                .map_err(|e| format!("Failed to get current dir: {}", e))?
                .join("CHANGELOG.md")
        }
    };

    if !path.exists() {
        return Err("CHANGELOG.md not found".to_string());
    }

    fs::read_to_string(path).map_err(|e| format!("Failed to read CHANGELOG.md: {}", e))
}

/// Check if a directory path exists on disk
#[tauri::command]
async fn check_path_exists(path: String) -> bool {
    let p = std::path::Path::new(&path);
    p.exists() && p.is_dir()
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_clipboard_manager::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_http::init())
        .plugin(tauri_plugin_store::Builder::default().build())
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            proxy_fetch,
            get_system_theme,
            get_theme_preference,
            set_theme_preference,
            get_changelog,
            check_path_exists,
            ping::ping_server,
            rwrmi::bundle_mod,
            rwrmi::generate_mod_config,
            rwrmi::read_info,
            rwrmi::install_mod,
            rwrmi::rwrmi_scan_workshop,
            rwrmi::rwrmi_install_workshop_item,
            rwrmi::rwrmi_open_workshop_item,
            rwrmi::make_backup,
            rwrmi::recover_backup,
            rwrmi::archive_mod,
            rwrmi::list_mod_archives,
            rwrmi::delete_mod_archive,
            hotkeys::read_hotkeys,
            hotkeys::parse_hotkeys,
            hotkeys::generate_hotkeys,
            hotkeys::write_hotkeys,
            hotkeys::read_profiles,
            hotkeys::save_profiles,
            hotkeys::export_profile,
            hotkeys::import_profile,
            hotkeys::open_hotkeys_in_editor,
            game_log::reveal_rwr_game_log,
            weapons::validate_game_path,
            weapons::scan_weapons,
            weapons::scan_weapons_collect,
            weapons::open_file_in_editor,
            weapons::get_texture_path,
            weapons::get_weapon_icon_base64,
            items::scan_items,
            items::scan_items_collect,
            items::get_item_texture_path,
            items::get_item_icon_base64,
            localization::get_game_translations,
            directories::validate_directory,
            directories::validate_game_install_directory,
            rext::commands::rext_scan,
            rext::commands::rext_install,
            rext::commands::rext_enable,
            rext::commands::rext_disable,
            rext::commands::rext_uninstall,
            rext::commands::rext_install_core,
            rext::commands::rext_pack,
            rext::commands::rext_set_order,
            rext::commands::rext_package_kind,
            rext::commands::rext_package_preview,
            rext::commands::rext_open_backups,
            rext::commands::rext_prune_backups,
            rext::commands::rext_enable_core,
            rext::commands::rext_disable_core,
            rext::commands::rext_uninstall_core,
            rext::commands::rext_update_core,
            steam_launch::steam_check_rwr_available,
            steam_launch::steam_launch_rwr,
            version_check::get_update_status,
            version_check::trigger_version_check,
            version_check::dismiss_update,
            version_check::open_releases_url
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

#[cfg(test)]
mod tests {
    use super::{
        parse_windows_apps_use_light_theme, proxy_timeout_ms, validate_proxy_url,
        windows_theme_from_use_light,
    };

    #[test]
    fn windows_theme_from_use_light_maps_values_and_rejects_none() {
        assert_eq!(windows_theme_from_use_light(Some(true)), Ok("light"));
        assert_eq!(windows_theme_from_use_light(Some(false)), Ok("dark"));
        assert!(windows_theme_from_use_light(None).is_err());
    }

    #[test]
    fn parse_windows_apps_use_light_theme_detects_dark_and_light() {
        let dark_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x0\r\n";
        assert_eq!(parse_windows_apps_use_light_theme(dark_output), Some(false));

        let light_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0x1\r\n";
        assert_eq!(parse_windows_apps_use_light_theme(light_output), Some(true));

        let uppercase_light_output = "\r\nHKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize\r\n    AppsUseLightTheme    REG_DWORD    0X1\r\n";
        assert_eq!(
            parse_windows_apps_use_light_theme(uppercase_light_output),
            Some(true)
        );
    }

    #[test]
    fn parse_windows_apps_use_light_theme_rejects_empty_and_garbage() {
        assert_eq!(parse_windows_apps_use_light_theme(""), None);
        assert_eq!(
            parse_windows_apps_use_light_theme(
                "ERROR: The system was unable to find the specified registry key or value."
            ),
            None
        );
        assert_eq!(
            parse_windows_apps_use_light_theme("    AppsUseLightTheme    REG_DWORD    0x2"),
            None
        );
    }

    #[test]
    fn proxy_timeout_ms_defaults_and_clamps() {
        assert_eq!(proxy_timeout_ms(None), 30_000);
        assert_eq!(proxy_timeout_ms(Some(0)), 1);
        assert_eq!(proxy_timeout_ms(Some(1)), 1);
        assert_eq!(proxy_timeout_ms(Some(15_000)), 15_000);
        assert_eq!(proxy_timeout_ms(Some(120_000)), 120_000);
        assert_eq!(proxy_timeout_ms(Some(999_999)), 120_000);
    }

    #[test]
    fn validate_proxy_url_rejects_unsupported_schemes() {
        for (url, scheme) in [
            ("file:///C:/secret.txt", "file"),
            ("javascript:alert(1)", "javascript"),
            ("ftp://example.com/file.txt", "ftp"),
        ] {
            let error = validate_proxy_url(url).expect_err("scheme must be rejected");
            assert_eq!(error, format!("Unsupported URL scheme: {}", scheme));
        }
    }

    #[test]
    fn validate_proxy_url_accepts_http_and_https() {
        assert!(validate_proxy_url("http://127.0.0.1:8080/data").is_ok());
        assert!(validate_proxy_url("https://example.com/data").is_ok());
    }
}
