//! Read-only viewer for local Running With Rifles single-player saves.
//!
//! Reads `%APPDATA%/Running with rifles/` (via `dirs::data_dir()`), matching
//! [`crate::game_log`]. Large `game.xml` files (often 2MB+) are parsed with a
//! streaming [`quick_xml::Reader`] that stops right after `</header>`.

use quick_xml::events::{BytesStart, Event};
use quick_xml::Reader;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{BufReader, Read, Take};
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;
use tauri_plugin_opener::OpenerExt;

const RWR_DATA_DIR_NAME: &str = "Running with rifles";
const SAVEGAMES_DIR_NAME: &str = "savegames";
const SUMMARY_PROFILE_FILE: &str = "summary_profile.xml";
const MAX_HEADER_XML_BYTES: u64 = 256 * 1024;
const MAX_AUX_XML_BYTES: u64 = 4 * 1024 * 1024;

fn open_bounded_reader(path: &Path, max_bytes: u64) -> Option<Reader<BufReader<Take<fs::File>>>> {
    let file = fs::File::open(path).ok()?;
    let reader = BufReader::new(file.take(max_bytes));
    Some(Reader::from_reader(reader))
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileStatsView {
    pub kills: u64,
    pub deaths: u64,
    pub time_played_secs: f64,
    pub player_kills: u64,
    pub teamkills: u64,
    pub longest_kill_streak: u64,
    pub targets_destroyed: u64,
    pub vehicles_destroyed: u64,
    pub soldiers_healed: u64,
    pub times_got_healed: u64,
    pub distance_moved: f64,
    pub shots_fired: u64,
    pub throwables_thrown: u64,
    pub rank_progression: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct KillComboView {
    pub combo: u32,
    pub count: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct MonitorView {
    pub name: String,
    pub level: Option<u32>,
    pub value: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SummaryProfileView {
    pub game_version: Option<String>,
    pub stats: ProfileStatsView,
    pub kill_combos: Vec<KillComboView>,
    pub monitors: Vec<MonitorView>,
    pub completed_journal_count: usize,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SaveHeaderView {
    pub version: Option<String>,
    pub local_username: Option<String>,
    pub datetime: Option<String>,
    pub faction_id: Option<i32>,
    pub faction_name: Option<String>,
    pub rank: Option<f64>,
    pub occupied_bases: Option<u32>,
    pub total_playing_time_secs: Option<f64>,
    pub max_soldiers: Option<u32>,
    pub local_soldier_name: Option<String>,
    pub map_path: Option<String>,
    pub map_name: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct EquippedItemView {
    pub slot: i32,
    pub key: String,
    pub amount: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavePersonView {
    pub name: Option<String>,
    pub alive: Option<bool>,
    pub faction: Option<i32>,
    pub authority: Option<f64>,
    pub max_authority_reached: Option<f64>,
    pub job_points: Option<f64>,
    pub soldier_group_name: Option<String>,
    pub items: Vec<EquippedItemView>,
    pub stash_hard_capacity: Option<u32>,
    pub backpack_hard_capacity: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SaveMetagameView {
    pub enemy_ai_accuracy: Option<f64>,
    pub fellow_ai_accuracy: Option<f64>,
    pub enemy_capacity: Option<f64>,
    pub fellow_capacity: Option<f64>,
    pub initial_rp: Option<f64>,
    pub initial_xp: Option<f64>,
    pub max_rp: Option<f64>,
    pub rp_factor: Option<f64>,
    pub xp_factor: Option<f64>,
    pub player_damage_modifier: Option<f64>,
    pub faction_choice: Option<i32>,
    pub continue_as_new_campaign: Option<bool>,
    pub preset_id: Option<String>,
    pub stage_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SaveSlotView {
    pub folder_name: String,
    pub save_type: String,
    pub modified_ms: u64,
    pub total_size_bytes: u64,
    pub has_splat_map: bool,
    pub header: Option<SaveHeaderView>,
    pub person: Option<SavePersonView>,
    pub profile_stats: Option<ProfileStatsView>,
    pub profile_username: Option<String>,
    pub metagame: Option<SaveMetagameView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LocalSavesView {
    pub root_path: String,
    pub exists: bool,
    pub summary: Option<SummaryProfileView>,
    pub saves: Vec<SaveSlotView>,
}

fn rwr_data_dir() -> Option<PathBuf> {
    #[cfg(target_os = "linux")]
    {
        return dirs::home_dir().map(|home| home.join(".running_with_rifles"));
    }
    #[cfg(target_os = "macos")]
    {
        return dirs::data_dir().map(|base| base.join("RunningWithRifles"));
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        dirs::data_dir().map(|base| base.join(RWR_DATA_DIR_NAME))
    }
}

fn attrs_map(e: &BytesStart<'_>) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for attr in e.attributes().flatten() {
        let key = attr.key.as_ref().to_string();
        let val = attr
            .normalized_value(quick_xml::XmlVersion::Implicit1_0)
            .map(|s| s.into_owned())
            .unwrap_or_else(|_| attr.value.to_string());
        map.insert(key, val);
    }
    map
}

fn parse_u64(map: &HashMap<String, String>, key: &str) -> u64 {
    map.get(key)
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0)
}

fn parse_opt_u32(map: &HashMap<String, String>, key: &str) -> Option<u32> {
    map.get(key).and_then(|v| v.parse::<u32>().ok())
}

fn parse_opt_i32(map: &HashMap<String, String>, key: &str) -> Option<i32> {
    map.get(key).and_then(|v| v.parse::<i32>().ok())
}

fn parse_f64(map: &HashMap<String, String>, key: &str) -> f64 {
    parse_opt_f64(map, key).unwrap_or(0.0)
}

fn parse_opt_f64(map: &HashMap<String, String>, key: &str) -> Option<f64> {
    map.get(key)
        .and_then(|v| v.parse::<f64>().ok())
        .filter(|v| v.is_finite())
}

fn parse_opt_bool_int(map: &HashMap<String, String>, key: &str) -> Option<bool> {
    map.get(key).and_then(|v| match v.trim() {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    })
}

fn parse_stats(map: &HashMap<String, String>) -> ProfileStatsView {
    ProfileStatsView {
        kills: parse_u64(map, "kills"),
        deaths: parse_u64(map, "deaths"),
        time_played_secs: parse_f64(map, "time_played"),
        player_kills: parse_u64(map, "player_kills"),
        teamkills: parse_u64(map, "teamkills"),
        longest_kill_streak: parse_u64(map, "longest_kill_streak"),
        targets_destroyed: parse_u64(map, "targets_destroyed"),
        vehicles_destroyed: parse_u64(map, "vehicles_destroyed"),
        soldiers_healed: parse_u64(map, "soldiers_healed"),
        times_got_healed: parse_u64(map, "times_got_healed"),
        distance_moved: parse_f64(map, "distance_moved"),
        shots_fired: parse_u64(map, "shots_fired"),
        throwables_thrown: parse_u64(map, "throwables_thrown"),
        rank_progression: parse_f64(map, "rank_progression"),
    }
}

fn parse_summary_profile(path: &Path) -> Option<SummaryProfileView> {
    let mut reader = open_bounded_reader(path, MAX_AUX_XML_BYTES)?;
    let mut buf = Vec::new();
    let mut view = SummaryProfileView::default();
    let mut in_kill_combo = false;
    let mut saw_stats = false;

    loop {
        let ev = reader.read_event_into(&mut buf);
        match ev {
            Ok(Event::Start(e)) => {
                let tag = e.name().as_ref().to_string();
                let attrs = attrs_map(&e);
                match tag.as_str() {
                    "profile" => view.game_version = attrs.get("game_version").cloned(),
                    "stats" => {
                        view.stats = parse_stats(&attrs);
                        saw_stats = true;
                    }
                    "monitor" => {
                        let name = attrs.get("name").cloned().unwrap_or_default();
                        if name == "kill combo" {
                            in_kill_combo = true;
                        } else if !name.is_empty() {
                            let level = parse_opt_u32(&attrs, "level");
                            let value = attrs.get("longest_death_streak").cloned();
                            if level.is_some() || value.is_some() {
                                view.monitors.push(MonitorView { name, level, value });
                            }
                        }
                    }
                    "entry" if in_kill_combo => {
                        if let (Some(combo), Some(count)) = (
                            parse_opt_u32(&attrs, "combo"),
                            attrs.get("count").and_then(|v| v.parse::<u64>().ok()),
                        ) {
                            view.kill_combos.push(KillComboView { combo, count });
                        }
                    }
                    "completed_entry" => view.completed_journal_count += 1,
                    _ => {}
                }
            }
            Ok(Event::Empty(e)) => {
                let tag = e.name().as_ref().to_string();
                let attrs = attrs_map(&e);
                match tag.as_str() {
                    "profile" => view.game_version = attrs.get("game_version").cloned(),
                    "stats" => {
                        view.stats = parse_stats(&attrs);
                        saw_stats = true;
                    }
                    // Self-closing `<monitor name="kill combo"/>` has no End event,
                    // so do NOT enter `in_kill_combo` scope.
                    "monitor" => {
                        let name = attrs.get("name").cloned().unwrap_or_default();
                        if !name.is_empty() && name != "kill combo" {
                            let level = parse_opt_u32(&attrs, "level");
                            let value = attrs.get("longest_death_streak").cloned();
                            if level.is_some() || value.is_some() {
                                view.monitors.push(MonitorView { name, level, value });
                            }
                        }
                    }
                    "entry" if in_kill_combo => {
                        if let (Some(combo), Some(count)) = (
                            parse_opt_u32(&attrs, "combo"),
                            attrs.get("count").and_then(|v| v.parse::<u64>().ok()),
                        ) {
                            view.kill_combos.push(KillComboView { combo, count });
                        }
                    }
                    "completed_entry" => view.completed_journal_count += 1,
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                if e.name().as_ref() == "monitor" {
                    in_kill_combo = false;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    if !saw_stats {
        return None;
    }
    view.kill_combos.sort_by_key(|a| std::cmp::Reverse(a.combo));
    Some(view)
}

fn parse_save_header(path: &Path) -> Option<SaveHeaderView> {
    let mut reader = open_bounded_reader(path, MAX_HEADER_XML_BYTES)?;
    let mut buf = Vec::new();
    let mut header = SaveHeaderView::default();
    let mut found_any = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                match e.name().as_ref() {
                    "savegame" => {
                        let attrs = attrs_map(&e);
                        header.version = attrs.get("version").cloned();
                        header.local_username = attrs.get("local_username").cloned();
                        found_any = true;
                    }
                    "header" => {
                        let attrs = attrs_map(&e);
                        header.datetime = attrs.get("datetime").cloned();
                        header.faction_id = parse_opt_i32(&attrs, "faction_id");
                        header.faction_name = attrs.get("faction_name").cloned();
                        header.rank = parse_opt_f64(&attrs, "rank");
                        header.occupied_bases = parse_opt_u32(&attrs, "occupied_bases");
                        header.total_playing_time_secs =
                            parse_opt_f64(&attrs, "total_playing_time");
                        header.max_soldiers = parse_opt_u32(&attrs, "max_soldiers");
                        header.local_soldier_name = attrs.get("local_soldier_name").cloned();
                        header.map_path = attrs.get("map_path").cloned();
                        header.map_name = attrs.get("map_name").cloned();
                        found_any = true;
                        break; // Stop before potentially multi-MB <soldiers> section.
                    }
                    "soldiers" => break,
                    _ => {}
                }
            }
            Ok(Event::End(e)) => {
                if e.name().as_ref() == "header" {
                    break;
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    found_any.then_some(header)
}

fn parse_person(path: &Path) -> Option<SavePersonView> {
    let mut reader = open_bounded_reader(path, MAX_AUX_XML_BYTES)?;
    let mut buf = Vec::new();
    let mut person = SavePersonView::default();
    let mut found = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let attrs = attrs_map(&e);
                match e.name().as_ref() {
                    "person" => {
                        person.name = attrs.get("name").cloned();
                        person.alive = parse_opt_bool_int(&attrs, "alive");
                        person.faction = parse_opt_i32(&attrs, "faction");
                        person.authority = parse_opt_f64(&attrs, "authority");
                        person.max_authority_reached =
                            parse_opt_f64(&attrs, "max_authority_reached");
                        person.job_points = parse_opt_f64(&attrs, "job_points");
                        person.soldier_group_name = attrs.get("soldier_group_name").cloned();
                        found = true;
                    }
                    "item" => {
                        let key = attrs.get("key").cloned().unwrap_or_default();
                        if !key.is_empty() {
                            person.items.push(EquippedItemView {
                                slot: parse_opt_i32(&attrs, "slot").unwrap_or(-1),
                                key,
                                amount: parse_opt_i32(&attrs, "amount").unwrap_or(0),
                            });
                        }
                    }
                    "stash" => {
                        person.stash_hard_capacity = parse_opt_u32(&attrs, "hard_capacity");
                    }
                    "backpack" => {
                        person.backpack_hard_capacity = parse_opt_u32(&attrs, "hard_capacity");
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    found.then_some(person)
}

fn parse_slot_profile(path: &Path) -> (Option<String>, Option<ProfileStatsView>) {
    let mut reader = match open_bounded_reader(path, MAX_AUX_XML_BYTES) {
        Some(r) => r,
        None => return (None, None),
    };
    let mut buf = Vec::new();
    let mut username = None;
    let mut stats = None;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => {
                let attrs = attrs_map(&e);
                match e.name().as_ref() {
                    "profile" => {
                        username = attrs.get("username").cloned();
                    }
                    "stats" => {
                        stats = Some(parse_stats(&attrs));
                        break;
                    }
                    _ => {}
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    (username, stats)
}

fn parse_metagame(path: &Path) -> Option<SaveMetagameView> {
    let mut reader = open_bounded_reader(path, MAX_AUX_XML_BYTES)?;
    let mut buf = Vec::new();
    let mut meta = SaveMetagameView::default();
    let mut found = false;

    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Start(e)) | Ok(Event::Empty(e)) => match e.name().as_ref() {
                "settings" => {
                    let attrs = attrs_map(&e);
                    meta.enemy_ai_accuracy = parse_opt_f64(&attrs, "enemy_ai_accuracy");
                    meta.fellow_ai_accuracy = parse_opt_f64(&attrs, "fellow_ai_accuracy");
                    meta.enemy_capacity = parse_opt_f64(&attrs, "enemy_capacity");
                    meta.fellow_capacity = parse_opt_f64(&attrs, "fellow_capacity");
                    meta.initial_rp = parse_opt_f64(&attrs, "initial_rp");
                    meta.initial_xp = parse_opt_f64(&attrs, "initial_xp");
                    meta.max_rp = parse_opt_f64(&attrs, "max_rp");
                    meta.rp_factor = parse_opt_f64(&attrs, "rp_factor");
                    meta.xp_factor = parse_opt_f64(&attrs, "xp_factor");
                    meta.player_damage_modifier = parse_opt_f64(&attrs, "player_damage_modifier");
                    meta.faction_choice = parse_opt_i32(&attrs, "faction_choice");
                    meta.continue_as_new_campaign =
                        parse_opt_bool_int(&attrs, "continue_as_new_campaign");
                    meta.preset_id = attrs.get("preset_id").cloned().filter(|s| !s.is_empty());
                    found = true;
                }
                "stage" => {
                    meta.stage_count += 1;
                    found = true;
                }
                _ => {}
            },
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        buf.clear();
    }

    found.then_some(meta)
}

fn classify_save(folder_name: &str) -> String {
    let lower = folder_name.to_ascii_lowercase();
    if lower == "_default.save" {
        "default".to_string()
    } else if lower.starts_with("campaign") {
        "campaign".to_string()
    } else if lower.starts_with("battle") {
        "battle".to_string()
    } else {
        "custom".to_string()
    }
}

fn file_modified_ms(path: &Path) -> u64 {
    fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn read_save_slot(slot_dir: &Path) -> Option<SaveSlotView> {
    let folder_name = slot_dir.file_name()?.to_string_lossy().into_owned();
    let mut entries: Vec<_> = fs::read_dir(slot_dir).ok()?.flatten().collect();
    // Prefer primary `.person`/`.profile` files over `*.backup.*` or `backup_*` snapshots,
    // breaking ties by filename for deterministic selection.
    entries.sort_by_key(|e| {
        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
        let is_backup = name.contains(".backup.") || name.starts_with("backup_");
        (is_backup, e.file_name())
    });

    let mut total_size_bytes = 0u64;
    let mut modified_ms = file_modified_ms(slot_dir);
    let mut has_splat_map = false;
    let mut header = None;
    let mut person = None;
    let mut profile_username = None;
    let mut profile_stats = None;
    let mut metagame = None;

    for entry in entries {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            total_size_bytes = total_size_bytes.saturating_add(meta.len());
            if let Ok(mod_time) = meta.modified() {
                if let Ok(dur) = mod_time.duration_since(UNIX_EPOCH) {
                    modified_ms = modified_ms.max(dur.as_millis() as u64);
                }
            }
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("game.xml") {
            header = parse_save_header(&path);
        } else if name.eq_ignore_ascii_case("metagame_invasion.xml") {
            metagame = parse_metagame(&path);
        } else if name.eq_ignore_ascii_case("effect_splat_map.png") {
            has_splat_map = true;
        } else if path.extension().is_some_and(|e| e == "person") {
            if person.is_none() {
                person = parse_person(&path);
            }
        } else if path.extension().is_some_and(|e| e == "profile") && profile_stats.is_none() {
            let (u, s) = parse_slot_profile(&path);
            profile_username = u;
            profile_stats = s;
        }
    }

    Some(SaveSlotView {
        save_type: classify_save(&folder_name),
        folder_name,
        modified_ms,
        total_size_bytes,
        has_splat_map,
        header,
        person,
        profile_stats,
        profile_username,
        metagame,
    })
}

fn read_local_saves_from_root_checked(root: &Path) -> Result<LocalSavesView, String> {
    let root_path = root.to_string_lossy().into_owned();
    if !root.exists() {
        return Ok(LocalSavesView {
            root_path,
            exists: false,
            summary: None,
            saves: Vec::new(),
        });
    }

    let summary_path = root.join(SUMMARY_PROFILE_FILE);
    let summary = if summary_path.is_file() {
        parse_summary_profile(&summary_path)
    } else {
        None
    };

    let mut saves = Vec::new();
    let savegames_dir = root.join(SAVEGAMES_DIR_NAME);
    match fs::read_dir(&savegames_dir) {
        Ok(entries) => {
            let canonical_savegames = fs::canonicalize(&savegames_dir).ok();
            for entry in entries.flatten() {
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if !ft.is_dir() || ft.is_symlink() {
                    continue;
                }
                let path = entry.path();
                if path.extension().is_none_or(|e| e != "save") {
                    continue;
                }
                if let (Some(base), Ok(canon)) = (&canonical_savegames, fs::canonicalize(&path)) {
                    if !canon.starts_with(base) {
                        continue;
                    }
                }
                if let Some(slot) = read_save_slot(&path) {
                    saves.push(slot);
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => return Err(format!("Failed to read savegames directory: {err}")),
    }

    // Most recently modified saves first.
    saves.sort_by(|a, b| {
        b.modified_ms
            .cmp(&a.modified_ms)
            .then_with(|| a.folder_name.cmp(&b.folder_name))
    });

    Ok(LocalSavesView {
        root_path,
        exists: true,
        summary,
        saves,
    })
}

#[cfg(test)]
pub fn read_local_saves_from_root(root: &Path) -> LocalSavesView {
    read_local_saves_from_root_checked(root).expect("read local saves")
}

fn validate_single_folder_name(name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') {
        return Err("Invalid save folder name".to_string());
    }
    let mut components = Path::new(name).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => Ok(()),
        _ => Err("Invalid save folder name".to_string()),
    }
}

#[tauri::command]
pub async fn read_local_saves() -> Result<LocalSavesView, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let Some(root) = rwr_data_dir() else {
            return Ok(LocalSavesView {
                root_path: String::new(),
                exists: false,
                summary: None,
                saves: Vec::new(),
            });
        };
        read_local_saves_from_root_checked(&root)
    })
    .await
    .map_err(|e| format!("Failed to read local saves: {e}"))?
}

#[tauri::command]
pub fn reveal_save_folder(
    app: tauri::AppHandle,
    folder_name: Option<String>,
) -> Result<(), String> {
    let root = rwr_data_dir().ok_or_else(|| "Unable to resolve RWR data directory".to_string())?;
    let target = match folder_name.as_deref().filter(|s| !s.is_empty()) {
        Some(name) => {
            validate_single_folder_name(name)?;
            let savegames = root.join(SAVEGAMES_DIR_NAME);
            let canonical_savegames = fs::canonicalize(&savegames)
                .map_err(|_| "RWR save directory does not exist".to_string())?;
            let dir = savegames.join(name);
            let meta =
                fs::symlink_metadata(&dir).map_err(|_| format!("Save folder not found: {name}"))?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(format!("Save folder not found: {name}"));
            }
            let canonical_dir =
                fs::canonicalize(&dir).map_err(|_| format!("Save folder not found: {name}"))?;
            if !canonical_dir.starts_with(&canonical_savegames) {
                return Err("Invalid save folder name".to_string());
            }
            canonical_dir
        }
        None => {
            let savegames = root.join(SAVEGAMES_DIR_NAME);
            if savegames.is_dir() {
                savegames
            } else if root.is_dir() {
                root
            } else {
                return Err("RWR save directory does not exist".to_string());
            }
        }
    };

    let native = crate::utils::native_separators(&target);
    app.opener()
        .open_path(native.to_string_lossy().to_string(), None::<String>)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn parses_summary_and_save_slot() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("summary_profile.xml"),
            r#"<profile game_version="162">
                <stats kills="100" deaths="10" time_played="3600.0" longest_kill_streak="25" rank_progression="120.5" />
                <monitor name="kill combo">
                    <entry combo="5" count="12" />
                    <entry combo="3" count="30" />
                </monitor>
                <monitor name="destroyer" level="2"><criteria count="5"/></monitor>
                <journal>
                    <completed_entry key="a" />
                    <completed_entry key="b" />
                </journal>
            </profile>"#,
        )
        .unwrap();

        let slot = root.join("savegames/campaign0.save");
        fs::create_dir_all(&slot).unwrap();
        fs::write(
            slot.join("game.xml"),
            r#"<savegame version="162" local_username="TEST">
                <header datetime="Mon Feb 16 14:06:05 2026" faction_id="0" rank="1.5" occupied_bases="3" total_playing_time="900.0" max_soldiers="96" local_soldier_name="John Doe" map_name="Keepsake Bay" faction_name="Greenbelts" />
                <soldiers><soldier name="ignored" /></soldiers>
            </savegame>"#,
        )
        .unwrap();
        fs::write(
            slot.join("123.person"),
            r#"<person name="John Doe" alive="1" faction="0" authority="50.0" job_points="250.0">
                <item slot="0" index="1" amount="1" key="m16a4.weapon" />
                <item slot="4" index="-1" amount="0" key="" />
                <stash hard_capacity="300" />
            </person>"#,
        )
        .unwrap();
        fs::write(
            slot.join("123.profile"),
            r#"<profile game_version="162" username="TEST"><stats kills="12" deaths="1" time_played="900.0" /></profile>"#,
        )
        .unwrap();
        fs::write(
            slot.join("metagame_invasion.xml"),
            r#"<saved_metagame><map_rotator><stage/><stage/></map_rotator><settings enemy_ai_accuracy="0.94" xp_factor="0.27" rp_factor="1.0" faction_choice="0" continue_as_new_campaign="1"/></saved_metagame>"#,
        )
        .unwrap();

        let view = read_local_saves_from_root(root);
        assert!(view.exists);
        let summary = view.summary.unwrap();
        assert_eq!(summary.stats.kills, 100);
        assert_eq!(summary.kill_combos[0].combo, 5);
        assert_eq!(summary.monitors.len(), 1);
        assert_eq!(summary.completed_journal_count, 2);

        assert_eq!(view.saves.len(), 1);
        let s = &view.saves[0];
        assert_eq!(s.save_type, "campaign");
        assert_eq!(
            s.header.as_ref().unwrap().map_name.as_deref(),
            Some("Keepsake Bay")
        );
        assert_eq!(s.person.as_ref().unwrap().items.len(), 1);
        assert_eq!(s.profile_stats.as_ref().unwrap().kills, 12);
        assert_eq!(s.metagame.as_ref().unwrap().stage_count, 2);
    }

    #[test]
    fn rejects_path_traversal_in_folder_name() {
        assert!(validate_single_folder_name("../secret").is_err());
        assert!(validate_single_folder_name("a/b").is_err());
        assert!(validate_single_folder_name("a\\b").is_err());
        assert!(validate_single_folder_name("..").is_err());
        assert!(validate_single_folder_name("").is_err());
        assert!(validate_single_folder_name("campaign0.save").is_ok());
    }

    #[test]
    fn handles_start_end_tags_non_finite_malformed_xml_missing_files_and_determinism() {
        let tmp = TempDir::new().unwrap();
        let root = tmp.path();
        fs::write(
            root.join("summary_profile.xml"),
            r#"<profile game_version="162">
                <stats kills="5" deaths="0" rank_progression="NaN" time_played="inf" />
                <monitor name="kill combo">
                    <entry combo="4" count="2"></entry>
                </monitor>
                <journal>
                    <completed_entry key="x"></completed_entry>
                </journal>
            </profile>"#,
        )
        .unwrap();

        // Missing savegames/ directory still returns exists: true with empty saves
        let view_no_dir = read_local_saves_from_root(root);
        assert!(view_no_dir.exists);
        assert!(view_no_dir.saves.is_empty());
        let summary = view_no_dir.summary.unwrap();
        assert_eq!(summary.stats.rank_progression, 0.0);
        assert_eq!(summary.stats.time_played_secs, 0.0);
        assert_eq!(summary.kill_combos.len(), 1);
        assert_eq!(summary.completed_journal_count, 1);

        // Slot with malformed game.xml and no .person/.profile still lists safely
        let bad_slot = root.join("savegames/bad.save");
        fs::create_dir_all(&bad_slot).unwrap();
        fs::write(bad_slot.join("game.xml"), "<<<not xml").unwrap();

        // Slot with multiple .person files picks lexicographically first deterministically
        // and stops reading before malformed trailing <soldiers>.
        let multi_slot = root.join("savegames/multi.save");
        fs::create_dir_all(&multi_slot).unwrap();
        fs::write(
            multi_slot.join("game.xml"),
            r#"<savegame version="162" local_username="U"><header map_name="M" /><soldiers><<<broken"#,
        )
        .unwrap();
        fs::write(multi_slot.join("b.person"), r#"<person name="Second" />"#).unwrap();
        fs::write(multi_slot.join("a.person"), r#"<person name="First" />"#).unwrap();

        let view = read_local_saves_from_root(root);
        assert_eq!(view.saves.len(), 2);
        let bad = view
            .saves
            .iter()
            .find(|s| s.folder_name == "bad.save")
            .unwrap();
        assert!(bad.header.is_none());
        assert!(bad.person.is_none());
        assert!(bad.profile_stats.is_none());

        let multi = view
            .saves
            .iter()
            .find(|s| s.folder_name == "multi.save")
            .unwrap();
        assert_eq!(
            multi.header.as_ref().unwrap().map_name.as_deref(),
            Some("M")
        );
        assert_eq!(
            multi.person.as_ref().unwrap().name.as_deref(),
            Some("First")
        );

        // Backup `.profile`/`.person` files must lose to primary files.
        let backup_slot = root.join("savegames/backup_pref.save");
        fs::create_dir_all(&backup_slot).unwrap();
        fs::write(
            backup_slot.join("1.backup.person"),
            r#"<person name="Backup" />"#,
        )
        .unwrap();
        fs::write(backup_slot.join("1.person"), r#"<person name="Primary" />"#).unwrap();
        fs::write(
            backup_slot.join("1.backup.profile"),
            r#"<profile><stats time_played="10.0" /></profile>"#,
        )
        .unwrap();
        fs::write(
            backup_slot.join("1.profile"),
            r#"<profile><stats time_played="120.0" /></profile>"#,
        )
        .unwrap();

        let view2 = read_local_saves_from_root(root);
        let bp = view2
            .saves
            .iter()
            .find(|s| s.folder_name == "backup_pref.save")
            .unwrap();
        assert_eq!(bp.person.as_ref().unwrap().name.as_deref(), Some("Primary"));
        assert_eq!(bp.profile_stats.as_ref().unwrap().time_played_secs, 120.0);

        // Prefixed `backup_*` snapshots must also lose to primary files.
        let prefixed = root.join("savegames/prefixed.save");
        fs::create_dir_all(&prefixed).unwrap();
        fs::write(prefixed.join("backup_z.person"), r#"<person name="Old" />"#).unwrap();
        fs::write(prefixed.join("z.person"), r#"<person name="Live" />"#).unwrap();
        fs::write(
            prefixed.join("backup_z.profile"),
            r#"<profile><stats time_played="5.0" /></profile>"#,
        )
        .unwrap();
        fs::write(
            prefixed.join("z.profile"),
            r#"<profile><stats time_played="95.0" /></profile>"#,
        )
        .unwrap();
        let view3 = read_local_saves_from_root(root);
        let pr = view3
            .saves
            .iter()
            .find(|s| s.folder_name == "prefixed.save")
            .unwrap();
        assert_eq!(pr.person.as_ref().unwrap().name.as_deref(), Some("Live"));
        assert_eq!(pr.profile_stats.as_ref().unwrap().time_played_secs, 95.0);

        // Unreadable / empty summary returns None instead of zeroed stats,
        // and self-closing `<monitor name="kill combo"/>` does not leak scope.
        fs::write(root.join("summary_profile.xml"), "<<<broken").unwrap();
        assert!(read_local_saves_from_root(root).summary.is_none());

        fs::write(
            root.join("summary_profile.xml"),
            r#"<profile><stats kills="1" /><monitor name="kill combo"/><monitor name="other"><entry combo="9" count="3"/></monitor></profile>"#,
        )
        .unwrap();
        let combo_check = read_local_saves_from_root(root).summary.unwrap();
        assert!(combo_check.kill_combos.is_empty());
    }
}
