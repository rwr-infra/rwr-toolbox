use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Raw XML hotkey item
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct HotkeyRawItem {
    #[serde(rename = "@index")]
    pub index: String,
    #[serde(rename = "@text")]
    pub key_combination: String,
    #[serde(rename = "@label", default, skip_serializing_if = "Option::is_none")]
    pub label_attr: Option<String>,
    #[serde(rename = "$text", default, skip_serializing_if = "Option::is_none")]
    pub label_text: Option<String>,
}

/// Raw XML configuration root node
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename = "hotkeys")]
pub struct HotkeyRawConfig {
    #[serde(rename = "hotkey", default)]
    pub hotkeys: Vec<HotkeyRawItem>,
}

/// Hotkey configuration item (internal format)
#[derive(Debug, Serialize, Deserialize, Clone)]
pub struct HotkeyConfigItem {
    pub label: String,
    pub value: String,
}

fn deserialize_timestamp<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer)?;
    Ok(value.as_u64().unwrap_or(0))
}

/// Profile configuration
#[derive(Debug, Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyProfile {
    pub id: String,
    pub title: String,
    pub config: Vec<HotkeyConfigItem>,
    #[serde(
        default,
        alias = "created_at",
        deserialize_with = "deserialize_timestamp"
    )]
    pub created_at: u64,
    #[serde(
        default,
        alias = "updated_at",
        deserialize_with = "deserialize_timestamp"
    )]
    pub updated_at: u64,
}

/// All profiles configuration
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyProfilesConfig {
    pub profiles: Vec<HotkeyProfile>,
    #[serde(default, alias = "active_profile_id")]
    pub active_profile_id: Option<String>,
}

/// Read game hotkeys.xml
#[tauri::command]
pub fn read_hotkeys(game_path: String) -> Result<String, String> {
    let hotkeys_path = resolve_existing_hotkeys_path(&game_path)
        .ok_or_else(|| build_hotkeys_not_found_error(&game_path))?;

    let content = fs::read_to_string(&hotkeys_path)
        .map_err(|e| format!("Failed to read hotkeys.xml: {}", e))?;

    Ok(content)
}

/// Parse hotkeys.xml content
#[tauri::command]
pub fn parse_hotkeys(xml_content: String) -> Result<String, String> {
    use quick_xml::de::from_str;

    let raw_config: HotkeyRawConfig =
        from_str(&xml_content).map_err(|e| format!("Failed to parse XML: {}", e))?;

    let config: Vec<HotkeyConfigItem> = raw_config
        .hotkeys
        .into_iter()
        .map(|item| HotkeyConfigItem {
            label: item.label_attr.or(item.label_text).unwrap_or_default(),
            value: item.key_combination,
        })
        .collect();

    serde_json::to_string(&config).map_err(|e| format!("Failed to serialize: {}", e))
}

/// Generate hotkeys.xml content
#[tauri::command]
pub fn generate_hotkeys(config: Vec<HotkeyConfigItem>) -> Result<String, String> {
    let mut xml = String::from("<hotkeys>\n");

    for (idx, item) in config.into_iter().enumerate() {
        let escaped = quick_xml::escape::escape(&item.value);
        let label = item.label.trim().to_string();
        if label.is_empty() {
            xml.push_str(&format!(
                "       <hotkey index=\"{}\" text=\"{}\" />\n",
                idx, escaped
            ));
        } else {
            let escaped_label = quick_xml::escape::escape(&label);
            xml.push_str(&format!(
                "       <hotkey index=\"{}\" text=\"{}\" label=\"{}\" />\n",
                idx, escaped, escaped_label
            ));
        }
    }

    xml.push_str("</hotkeys>");
    Ok(xml)
}

/// Write hotkeys to game directory
#[tauri::command]
pub fn write_hotkeys(game_path: String, xml_content: String) -> Result<(), String> {
    let hotkeys_path = resolve_writable_hotkeys_path(&game_path);

    if let Some(parent) = hotkeys_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to prepare hotkeys directory: {}", e))?;
    }

    fs::write(&hotkeys_path, xml_content)
        .map_err(|e| format!("Failed to write hotkeys.xml: {}", e))?;

    Ok(())
}

/// Read all profiles (from local storage)
#[tauri::command]
pub fn read_profiles() -> Result<String, String> {
    let profiles_path = get_profiles_path()?;

    if !profiles_path.exists() {
        // Return empty config
        let empty_config = HotkeyProfilesConfig {
            profiles: vec![],
            active_profile_id: None,
        };
        return serde_json::to_string(&empty_config)
            .map_err(|e| format!("Failed to serialize: {}", e));
    }

    let content = fs::read_to_string(&profiles_path)
        .map_err(|e| format!("Failed to read profiles: {}", e))?;

    normalize_profiles_json(&content)
}

/// Deserialize profiles (accepting legacy snake_case) and reserialize in camelCase
fn normalize_profiles_json(content: &str) -> Result<String, String> {
    let config: HotkeyProfilesConfig =
        serde_json::from_str(content).map_err(|e| format!("Failed to parse profiles: {}", e))?;
    serde_json::to_string(&config).map_err(|e| format!("Failed to serialize: {}", e))
}

/// Save profiles (to local storage)
#[tauri::command]
pub fn save_profiles(profiles_json: String) -> Result<(), String> {
    let profiles_path = get_profiles_path()?;

    // Ensure parent directory exists
    if let Some(parent) = profiles_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create profiles directory: {}", e))?;
    }

    fs::write(&profiles_path, profiles_json)
        .map_err(|e| format!("Failed to save profiles: {}", e))?;

    Ok(())
}

/// Export profile as JSON file
#[tauri::command]
pub fn export_profile(profile_json: String, file_path: String) -> Result<(), String> {
    fs::write(&file_path, profile_json).map_err(|e| format!("Failed to export profile: {}", e))?;

    Ok(())
}

/// Import profile from file
#[tauri::command]
pub fn import_profile(file_path: String) -> Result<String, String> {
    let content =
        fs::read_to_string(&file_path).map_err(|e| format!("Failed to import profile: {}", e))?;

    // Validate and normalize to canonical camelCase JSON (drops unknown/legacy keys)
    let profile: HotkeyProfile =
        serde_json::from_str(&content).map_err(|e| format!("Invalid profile format: {}", e))?;

    serde_json::to_string(&profile).map_err(|e| format!("Failed to serialize profile: {}", e))
}

/// Get the profiles storage path
fn get_profiles_path() -> Result<std::path::PathBuf, String> {
    let data_dir = dirs::data_dir().ok_or_else(|| "Cannot find data directory".to_string())?;

    Ok(data_dir.join("rwr-toolbox").join("hotkeys-profiles.json"))
}

/// Open hotkeys.xml in external editor
#[tauri::command]
pub fn open_hotkeys_in_editor(game_path: String) -> Result<(), String> {
    let hotkeys_path = resolve_existing_hotkeys_path(&game_path)
        .ok_or_else(|| build_hotkeys_not_found_error(&game_path))?;

    // Open with default editor based on platform
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg("-a")
            .arg("TextEdit")
            .arg(&hotkeys_path)
            .spawn()
            .map_err(|e| format!("Failed to open editor: {}", e))?;
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("notepad.exe")
            .arg(&hotkeys_path)
            .spawn()
            .map_err(|e| format!("Failed to open editor: {}", e))?;
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(&hotkeys_path)
            .spawn()
            .map_err(|e| format!("Failed to open editor: {}", e))?;
    }

    Ok(())
}

fn resolve_existing_hotkeys_path(game_path: &str) -> Option<PathBuf> {
    let official_path = get_official_hotkeys_path();
    if let Some(path) = &official_path {
        if path.exists() {
            return Some(path.clone());
        }
    }

    let game_dir_path = game_dir(game_path).join("hotkeys.xml");
    if game_dir_path.exists() {
        return Some(game_dir_path);
    }

    None
}

fn resolve_writable_hotkeys_path(game_path: &str) -> PathBuf {
    if let Some(path) = get_official_hotkeys_path() {
        return path;
    }

    game_dir(game_path).join("hotkeys.xml")
}

/// Fallback hotkeys directory derived from the configured game path.
///
/// A historical saved macOS selection may point at the `RunningWithRifles.app`
/// bundle itself; `hotkeys.xml` lives in the game root, one level above it, so
/// normalize before joining (other platforms: path returned unchanged).
fn game_dir(game_path: &str) -> PathBuf {
    crate::directories::normalize_macos_app(Path::new(game_path))
}

fn build_hotkeys_not_found_error(game_path: &str) -> String {
    if let Some(official_path) = get_official_hotkeys_path() {
        return format!(
            "hotkeys.xml not found (checked: {}, {})",
            official_path.display(),
            Path::new(game_path).join("hotkeys.xml").display()
        );
    }

    "hotkeys.xml not found".to_string()
}

#[cfg(target_os = "windows")]
fn get_official_hotkeys_path() -> Option<PathBuf> {
    dirs::data_dir().map(|dir| dir.join("Running with rifles").join("hotkeys.xml"))
}

#[cfg(target_os = "macos")]
fn get_official_hotkeys_path() -> Option<PathBuf> {
    dirs::home_dir().map(|dir| {
        dir.join("Library")
            .join("Application Support")
            .join("RunningWithRifles")
            .join("hotkeys.xml")
    })
}

#[cfg(target_os = "linux")]
fn get_official_hotkeys_path() -> Option<PathBuf> {
    dirs::home_dir().map(|dir| dir.join(".running_with_rifle").join("hotkeys.xml"))
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn get_official_hotkeys_path() -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    fn write_temp_file(content: &str) -> (tempfile::TempDir, String) {
        let dir = tempdir().unwrap();
        let path = dir.path().join("profile.json");
        fs::write(&path, content).unwrap();
        (dir, path.to_string_lossy().to_string())
    }

    #[test]
    fn export_then_import_roundtrips_camel_case_profile() {
        let profile = HotkeyProfile {
            id: "profile_original".to_string(),
            title: "My Hotkeys".to_string(),
            config: vec![
                HotkeyConfigItem {
                    label: "Fire".to_string(),
                    value: "mouse1".to_string(),
                },
                HotkeyConfigItem {
                    label: "Reload".to_string(),
                    value: "r".to_string(),
                },
            ],
            created_at: 1_700_000_000_000,
            updated_at: 1_700_000_005_000,
        };

        let dir = tempdir().unwrap();
        let path = dir.path().join("exported.json");
        let exported = serde_json::to_string_pretty(&profile).unwrap();
        assert!(exported.contains("\"createdAt\""));
        assert!(exported.contains("\"updatedAt\""));
        assert!(!exported.contains("\"created_at\""));
        assert!(!exported.contains("\"updated_at\""));

        export_profile(exported.clone(), path.to_string_lossy().to_string()).unwrap();
        let imported = import_profile(path.to_string_lossy().to_string()).unwrap();
        assert_eq!(imported, serde_json::to_string(&profile).unwrap());

        let parsed: HotkeyProfile = serde_json::from_str(&imported).unwrap();
        assert_eq!(parsed.id, profile.id);
        assert_eq!(parsed.title, profile.title);
        assert_eq!(parsed.config.len(), profile.config.len());
        for (actual, expected) in parsed.config.iter().zip(profile.config.iter()) {
            assert_eq!(actual.label, expected.label);
            assert_eq!(actual.value, expected.value);
        }
        assert_eq!(parsed.created_at, profile.created_at);
        assert_eq!(parsed.updated_at, profile.updated_at);
    }

    #[test]
    fn import_profile_accepts_camel_case_export_shape() {
        let content = r#"{
            "id": "profile_1",
            "title": "Exported Profile",
            "config": [
                { "label": "Fire", "value": "mouse1" },
                { "label": "Reload", "value": "r" }
            ],
            "createdAt": 1700000000000,
            "updatedAt": 1700000005000
        }"#;
        let (_dir, file_path) = write_temp_file(content);

        let result = import_profile(file_path).unwrap();
        let result_value: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            result_value,
            serde_json::json!({
                "id": "profile_1",
                "title": "Exported Profile",
                "config": [
                    { "label": "Fire", "value": "mouse1" },
                    { "label": "Reload", "value": "r" }
                ],
                "createdAt": 1_700_000_000_000u64,
                "updatedAt": 1_700_000_005_000u64
            })
        );

        let profile: HotkeyProfile = serde_json::from_str(&result).unwrap();
        assert_eq!(profile.id, "profile_1");
        assert_eq!(profile.title, "Exported Profile");
        assert_eq!(profile.config[0].label, "Fire");
        assert_eq!(profile.config[0].value, "mouse1");
        assert_eq!(profile.config[1].label, "Reload");
        assert_eq!(profile.config[1].value, "r");
        assert_eq!(profile.created_at, 1_700_000_000_000);
        assert_eq!(profile.updated_at, 1_700_000_005_000);
    }

    #[test]
    fn profile_serializes_timestamps_in_camel_case() {
        let profile = HotkeyProfile {
            id: "p".to_string(),
            title: "T".to_string(),
            config: vec![],
            created_at: 11,
            updated_at: 22,
        };
        let value = serde_json::to_value(&profile).unwrap();
        assert_eq!(value["createdAt"], 11);
        assert_eq!(value["updatedAt"], 22);
        assert!(value.get("created_at").is_none());
        assert!(value.get("updated_at").is_none());
    }

    #[test]
    fn profiles_config_serializes_active_profile_id_in_camel_case() {
        let empty = HotkeyProfilesConfig {
            profiles: vec![],
            active_profile_id: None,
        };
        let value = serde_json::to_value(&empty).unwrap();
        assert_eq!(
            value,
            serde_json::json!({ "profiles": [], "activeProfileId": null })
        );

        let with_active = HotkeyProfilesConfig {
            profiles: vec![HotkeyProfile {
                id: "profile_1".to_string(),
                title: "Profile".to_string(),
                config: vec![],
                created_at: 1,
                updated_at: 2,
            }],
            active_profile_id: Some("profile_1".to_string()),
        };
        let value = serde_json::to_value(&with_active).unwrap();
        assert_eq!(value["activeProfileId"], "profile_1");
        assert!(value.get("active_profile_id").is_none());
    }

    #[test]
    fn legacy_snake_case_fields_remain_readable() {
        let legacy_profile = r#"{
            "id": "legacy",
            "title": "Legacy Profile",
            "config": [{ "label": "Fire", "value": "mouse1" }],
            "created_at": 123,
            "updated_at": 456
        }"#;
        let profile: HotkeyProfile = serde_json::from_str(legacy_profile).unwrap();
        assert_eq!(profile.created_at, 123);
        assert_eq!(profile.updated_at, 456);

        let legacy_config = r#"{"profiles": [], "active_profile_id": "legacy"}"#;
        let config: HotkeyProfilesConfig = serde_json::from_str(legacy_config).unwrap();
        assert_eq!(config.active_profile_id.as_deref(), Some("legacy"));
    }

    #[test]
    fn read_profiles_normalizes_legacy_snake_case_storage() {
        let legacy_config = r#"{
            "profiles": [{
                "id": "legacy_profile",
                "title": "Legacy Profile",
                "config": [{ "label": "Fire", "value": "mouse1" }],
                "created_at": 123,
                "updated_at": 456
            }],
            "active_profile_id": "legacy_profile"
        }"#;
        let normalized = normalize_profiles_json(legacy_config).unwrap();
        let value: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(value["activeProfileId"], "legacy_profile");
        assert!(value.get("active_profile_id").is_none());
        assert_eq!(value["profiles"][0]["createdAt"], 123);
        assert_eq!(value["profiles"][0]["updatedAt"], 456);
        assert!(value["profiles"][0].get("created_at").is_none());
    }

    #[test]
    fn import_profile_accepts_missing_or_invalid_timestamps() {
        let content = r#"{
            "id": "no_timestamps",
            "title": "No Timestamps",
            "config": [{ "label": "Fire", "value": "mouse1" }]
        }"#;
        let (_dir, file_path) = write_temp_file(content);

        let result = import_profile(file_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(value["createdAt"], 0);
        assert_eq!(value["updatedAt"], 0);

        let profile: HotkeyProfile = serde_json::from_str(&result).unwrap();
        assert_eq!(profile.title, "No Timestamps");
        assert_eq!(profile.config.len(), 1);
        assert_eq!(profile.created_at, 0);
        assert_eq!(profile.updated_at, 0);

        let invalid_timestamps = r#"{
            "id": "bad_timestamps",
            "title": "Bad Timestamps",
            "config": [{ "label": "Fire", "value": "mouse1" }],
            "createdAt": "not-a-number",
            "updatedAt": null
        }"#;
        let (_dir, invalid_path) = write_temp_file(invalid_timestamps);
        let result = import_profile(invalid_path).unwrap();
        let value: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(value["createdAt"], 0);
        assert_eq!(value["updatedAt"], 0);

        let profile: HotkeyProfile = serde_json::from_str(&result).unwrap();
        assert_eq!(profile.created_at, 0);
        assert_eq!(profile.updated_at, 0);
    }

    #[test]
    fn import_profile_rejects_invalid_json_and_wrong_structure() {
        let (_dir, invalid_json_path) = write_temp_file("{ not json");
        let err = import_profile(invalid_json_path).unwrap_err();
        assert!(err.starts_with("Invalid profile format:"));

        let (_dir, wrong_structure_path) = write_temp_file(r#"{"foo":"bar"}"#);
        let err = import_profile(wrong_structure_path).unwrap_err();
        assert!(err.starts_with("Invalid profile format:"));
    }

    #[test]
    fn export_then_import_preserves_empty_config_and_special_hotkeys() {
        let dir = tempdir().unwrap();

        let empty_profile = HotkeyProfile {
            id: "profile_empty".to_string(),
            title: "Empty Profile".to_string(),
            config: vec![],
            created_at: 1_700_000_000_001,
            updated_at: 1_700_000_000_002,
        };
        let empty_path = dir.path().join("empty.json");
        let empty_exported = serde_json::to_string_pretty(&empty_profile).unwrap();
        export_profile(
            empty_exported.clone(),
            empty_path.to_string_lossy().to_string(),
        )
        .unwrap();
        let empty_imported = import_profile(empty_path.to_string_lossy().to_string()).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&empty_imported).unwrap(),
            serde_json::to_value(&empty_profile).unwrap()
        );
        let parsed_empty: HotkeyProfile = serde_json::from_str(&empty_imported).unwrap();
        assert!(parsed_empty.config.is_empty());
        assert_eq!(parsed_empty.title, empty_profile.title);
        assert_eq!(parsed_empty.created_at, empty_profile.created_at);
        assert_eq!(parsed_empty.updated_at, empty_profile.updated_at);

        let special_profile = HotkeyProfile {
            id: "profile_special".to_string(),
            title: "  Special \"Profile\" \\ Line1\nLine2\t ".to_string(),
            config: vec![
                HotkeyConfigItem {
                    label: "".to_string(),
                    value: "  space  ".to_string(),
                },
                HotkeyConfigItem {
                    label: "   ".to_string(),
                    value: "key\twith\ttabs".to_string(),
                },
                HotkeyConfigItem {
                    label: "Quote \" and \\ backslash".to_string(),
                    value: "Shift+Ctrl+Alt+Z".to_string(),
                },
                HotkeyConfigItem {
                    label: "Unicode 中文 / 🎯".to_string(),
                    value: "mouse2".to_string(),
                },
            ],
            created_at: 1_700_000_123_456,
            updated_at: 1_700_000_654_321,
        };
        let special_path = dir.path().join("special.json");
        let special_exported = serde_json::to_string_pretty(&special_profile).unwrap();
        export_profile(
            special_exported.clone(),
            special_path.to_string_lossy().to_string(),
        )
        .unwrap();
        let special_imported = import_profile(special_path.to_string_lossy().to_string()).unwrap();
        assert_eq!(
            special_imported,
            serde_json::to_string(&special_profile).unwrap()
        );

        let parsed_special: HotkeyProfile = serde_json::from_str(&special_imported).unwrap();
        assert_eq!(parsed_special.title, special_profile.title);
        assert_eq!(parsed_special.config.len(), special_profile.config.len());
        for (index, (actual, expected)) in parsed_special
            .config
            .iter()
            .zip(special_profile.config.iter())
            .enumerate()
        {
            assert_eq!(actual.label, expected.label, "label mismatch at {}", index);
            assert_eq!(actual.value, expected.value, "value mismatch at {}", index);
        }
        assert_eq!(parsed_special.created_at, special_profile.created_at);
        assert_eq!(parsed_special.updated_at, special_profile.updated_at);
    }

    #[test]
    fn import_profile_rejects_malformed_config_and_wrong_field_types() {
        let cases = [
            r#"{"id":"p","title":"T","config":{},"createdAt":1,"updatedAt":2}"#,
            r#"{"id":"p","title":"T","config":[{"label":"Fire"}],"createdAt":1,"updatedAt":2}"#,
            r#"{"id":"p","title":123,"config":[],"createdAt":1,"updatedAt":2}"#,
        ];

        for content in cases {
            let (_dir, file_path) = write_temp_file(content);
            let err = import_profile(file_path).unwrap_err();
            assert!(
                err.starts_with("Invalid profile format:"),
                "unexpected error for {}: {}",
                content,
                err
            );
        }
    }

    #[test]
    fn import_profile_normalizes_legacy_snake_case_file() {
        let legacy = r#"{
            "id": "legacy_profile",
            "title": "Legacy Profile",
            "config": [
                { "label": "Fire", "value": "mouse1" },
                { "label": "Reload", "value": "r" }
            ],
            "created_at": 123,
            "updated_at": 456,
            "unknownField": "dropped"
        }"#;
        let (_dir, file_path) = write_temp_file(legacy);

        let imported = import_profile(file_path).unwrap();
        assert!(imported.contains("\"createdAt\":123"));
        assert!(imported.contains("\"updatedAt\":456"));
        assert!(!imported.contains("\"created_at\""));
        assert!(!imported.contains("\"updated_at\""));
        assert!(!imported.contains("unknownField"));

        let parsed: HotkeyProfile = serde_json::from_str(&imported).unwrap();
        assert_eq!(parsed.created_at, 123);
        assert_eq!(parsed.updated_at, 456);
        assert_eq!(parsed.config.len(), 2);
        assert_eq!(parsed.config[0].label, "Fire");
        assert_eq!(parsed.config[0].value, "mouse1");

        let profiles_storage = format!(
            r#"{{"profiles":[{}],"activeProfileId":"legacy_profile"}}"#,
            imported
        );
        let normalized = normalize_profiles_json(&profiles_storage).unwrap();
        let value: serde_json::Value = serde_json::from_str(&normalized).unwrap();
        assert_eq!(value["profiles"][0]["createdAt"], 123);
        assert_eq!(value["profiles"][0]["updatedAt"], 456);
        assert_eq!(value["profiles"][0]["title"], "Legacy Profile");
        assert_eq!(value["profiles"][0]["config"][1]["label"], "Reload");
        assert_eq!(value["profiles"][0]["config"][1]["value"], "r");
        assert_eq!(value["activeProfileId"], "legacy_profile");
        assert!(value["profiles"][0].get("created_at").is_none());
        assert!(value["profiles"][0].get("updated_at").is_none());
    }

    #[test]
    fn game_dir_normalizes_saved_macos_app_path() {
        let root = PathBuf::from("games").join("RunningWithRifles");
        let selections = [
            root.join("RunningWithRifles.app"),
            root.join("runningwithrifles.app"),
            PathBuf::from(format!("{}/", root.join("runningwithrifles.app").display())),
        ];
        for selected in selections {
            assert_eq!(
                game_dir(selected.to_string_lossy().as_ref()),
                root,
                "{}",
                selected.display()
            );
        }

        // A plain game-root path passes through unchanged.
        assert_eq!(game_dir(root.to_string_lossy().as_ref()), root);
    }
}
