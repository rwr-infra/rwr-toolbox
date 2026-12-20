use std::path::{Path, PathBuf};

use tauri_plugin_opener::OpenerExt;

use crate::steam_library::{self, RWR_APP_ID};

const ERR_STEAM_UNAVAILABLE: &str = "steam_unavailable";
const ERR_GAME_UNAVAILABLE: &str = "game_unavailable";
const ERR_LAUNCH_FAILED: &str = "launch_failed";

fn encode_launch_args(input: &str) -> String {
    let mut out = String::with_capacity(input.len());

    for b in input.bytes() {
        let keep_raw = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'-' | b'.' | b'_' | b'~' | b'=' | b':' | b'+' | b'/' | b','
            );

        if keep_raw {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push_str(&format!("{:02X}", b));
        }
    }

    out
}

fn appmanifest_path_for_root(steam_root: &Path) -> PathBuf {
    steam_root
        .join("steamapps")
        .join(format!("appmanifest_{}.acf", RWR_APP_ID))
}

fn is_rwr_installed() -> Result<bool, String> {
    let steam_roots = steam_library::steam_roots();
    if steam_roots.is_empty() {
        return Err(ERR_STEAM_UNAVAILABLE.to_string());
    }

    for root in steam_roots {
        for lib_root in steam_library::library_roots(&root.path) {
            let manifest = appmanifest_path_for_root(&lib_root);
            let Ok(text) = std::fs::read_to_string(&manifest) else {
                continue;
            };
            let installdir = steam_library::acf_value(&text, "installdir")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "RunningWithRifles".to_string());
            let game_dir = lib_root.join("steamapps").join("common").join(installdir);
            if crate::steam_detect::game_dir_has_packages(&game_dir) {
                return Ok(true);
            }
        }
    }

    Ok(false)
}

#[tauri::command]
pub async fn steam_check_rwr_available() -> Result<(), String> {
    match is_rwr_installed()? {
        true => Ok(()),
        false => Err(ERR_GAME_UNAVAILABLE.to_string()),
    }
}

#[tauri::command]
pub async fn steam_launch_rwr(app: tauri::AppHandle, args_text: String) -> Result<(), String> {
    // Q4: fail fast when game is clearly unavailable (not installed).
    steam_check_rwr_available().await?;

    let launch_args = args_text.trim();
    let url = if launch_args.is_empty() {
        format!("steam://run/{}/", RWR_APP_ID)
    } else {
        format!(
            "steam://run/{appid}//{args}",
            appid = RWR_APP_ID,
            args = encode_launch_args(launch_args)
        )
    };

    app.opener().open_url(url, None::<String>).map_err(|e| {
        let msg = e.to_string();
        if msg.to_lowercase().contains("scheme") {
            ERR_STEAM_UNAVAILABLE.to_string()
        } else {
            ERR_LAUNCH_FAILED.to_string()
        }
    })
}
