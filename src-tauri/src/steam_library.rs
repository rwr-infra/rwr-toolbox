//! Shared Steam library discovery for RWRMI and REXT.
//!
//! One source of truth for the RWR app id, candidate Steam roots per platform,
//! the `steamapps/libraryfolders.vdf` `"path"` parser, and Workshop content
//! directory layout.

use crate::steam_registry::{Hive, RegView, RegistryReader};
use serde::Serialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Steam app id of Running With Rifles.
pub const RWR_APP_ID: &str = "270150";

/// A scanned Workshop item directory for one Steam library.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkshopItem {
    pub item_id: String,
    #[serde(serialize_with = "serialize_path")]
    pub path: PathBuf,
    pub size_bytes: u64,
    pub modified_ms: u64,
    pub kind_hint: WorkshopItemKind,
    /// Root-level `*.zip` that is an RWRMI package (`config.json` inside).
    pub archive: Option<PathBuf>,
}

/// Best-effort classification of a Workshop item's directory layout.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum WorkshopItemKind {
    Rext,
    Rwrmi,
    Other,
}

pub(crate) fn serialize_path<S: serde::Serializer>(
    path: &Path,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&path.to_string_lossy())
}

/// Where a candidate Steam root came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SteamRootSource {
    Registry,
    Env,
    WellKnown,
}

/// A candidate Steam installation root and where it was discovered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SteamRoot {
    pub path: PathBuf,
    pub source: SteamRootSource,
}

/// Environment inputs for Steam root discovery. Injected so tests never read
/// the real machine environment.
#[derive(Debug, Clone, Default)]
pub struct SteamEnv {
    pub program_files: Option<PathBuf>,
    pub program_files_x86: Option<PathBuf>,
    pub home: Option<PathBuf>,
    pub xdg_data_home: Option<PathBuf>,
    pub snap_user_data: Option<PathBuf>,
}

impl SteamEnv {
    pub fn current() -> Self {
        Self {
            program_files: non_empty_env("PROGRAMFILES"),
            program_files_x86: non_empty_env("PROGRAMFILES(X86)"),
            home: dirs::home_dir(),
            xdg_data_home: non_empty_env("XDG_DATA_HOME"),
            snap_user_data: non_empty_env("SNAP_USER_DATA"),
        }
    }

    pub fn empty() -> Self {
        Self::default()
    }
}

fn non_empty_env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn push_root(roots: &mut Vec<SteamRoot>, path: PathBuf, source: SteamRootSource) {
    if !path.as_os_str().is_empty() {
        roots.push(SteamRoot { path, source });
    }
}

const STEAM_HKCU_KEY: &str = r"Software\Valve\Steam";
const STEAM_HKLM_KEY: &str = r"SOFTWARE\Valve\Steam";
const STEAM_HKLM_WOW6432_KEY: &str = r"SOFTWARE\WOW6432Node\Valve\Steam";

/// Read one registry string, trying the native view plus both WOW64 views.
fn read_registry_string(
    registry: &dyn RegistryReader,
    hive: Hive,
    key: &str,
    value: &str,
) -> Option<String> {
    [RegView::Default, RegView::View64, RegView::View32]
        .into_iter()
        .find_map(|view| {
            registry
                .read_string(hive, view, key, value)
                .map(|raw| raw.trim().to_string())
                .filter(|raw| !raw.is_empty())
        })
}

/// Windows Steam root candidates from the registry and environment.
pub fn windows_steam_roots(registry: &dyn RegistryReader, env: &SteamEnv) -> Vec<SteamRoot> {
    let mut roots = Vec::new();

    if let Some(raw) = read_registry_string(registry, Hive::Hkcu, STEAM_HKCU_KEY, "SteamPath") {
        push_root(&mut roots, PathBuf::from(raw), SteamRootSource::Registry);
    }
    if let Some(raw) = read_registry_string(registry, Hive::Hklm, STEAM_HKLM_KEY, "InstallPath")
        .or_else(|| {
            read_registry_string(registry, Hive::Hklm, STEAM_HKLM_WOW6432_KEY, "InstallPath")
        })
    {
        push_root(&mut roots, PathBuf::from(raw), SteamRootSource::Registry);
    }

    if let Some(pfx86) = &env.program_files_x86 {
        push_root(&mut roots, pfx86.join("Steam"), SteamRootSource::Env);
    }
    if let Some(pf) = &env.program_files {
        push_root(&mut roots, pf.join("Steam"), SteamRootSource::Env);
    }

    roots
}

/// Linux Steam root candidates: native, Flatpak and Snap layouts.
pub fn linux_steam_roots(env: &SteamEnv) -> Vec<SteamRoot> {
    let mut roots = Vec::new();

    let data_dir = match &env.xdg_data_home {
        Some(xdg) if !xdg.as_os_str().is_empty() => Some(xdg.clone()),
        _ => env.home.as_ref().map(|home| home.join(".local/share")),
    };
    if let Some(data_dir) = data_dir {
        push_root(
            &mut roots,
            data_dir.join("Steam"),
            SteamRootSource::WellKnown,
        );
    }

    if let Some(home) = &env.home {
        for relative in [".steam/steam", ".steam/root", ".steam/debian-installation"] {
            push_root(&mut roots, home.join(relative), SteamRootSource::WellKnown);
        }

        let flatpak = home.join(".var/app/com.valvesoftware.Steam");
        for relative in [".local/share/Steam", ".steam/steam", ".steam/root"] {
            push_root(
                &mut roots,
                flatpak.join(relative),
                SteamRootSource::WellKnown,
            );
        }
    }

    let snap_base = env
        .snap_user_data
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .map(|path| path.join("steam").join("common"))
        .or_else(|| {
            env.home
                .as_ref()
                .map(|home| home.join("snap").join("steam").join("common"))
        });
    if let Some(base) = snap_base {
        for relative in [".local/share/Steam", ".steam/steam", ".steam/root"] {
            push_root(&mut roots, base.join(relative), SteamRootSource::WellKnown);
        }
    }

    roots
}

/// macOS Steam root candidates: native, CrossOver and Whisky bottles.
pub fn macos_steam_roots(env: &SteamEnv) -> Vec<SteamRoot> {
    let mut roots = Vec::new();
    let Some(home) = &env.home else {
        return roots;
    };

    let app_support = home.join("Library/Application Support");
    push_root(
        &mut roots,
        app_support.join("Steam"),
        SteamRootSource::WellKnown,
    );

    for bottles_dir in [
        app_support.join("CrossOver").join("Bottles"),
        app_support.join("Whisky").join("Bottles"),
    ] {
        let mut bottles: Vec<PathBuf> = fs::read_dir(&bottles_dir)
            .map(|entries| {
                entries
                    .flatten()
                    .map(|entry| entry.path())
                    .filter(|path| path.is_dir())
                    .collect()
            })
            .unwrap_or_default();
        bottles.sort();
        for bottle in bottles {
            let drive_c = bottle.join("drive_c");
            push_root(
                &mut roots,
                drive_c.join("Program Files (x86)").join("Steam"),
                SteamRootSource::WellKnown,
            );
            push_root(
                &mut roots,
                drive_c.join("Program Files").join("Steam"),
                SteamRootSource::WellKnown,
            );
        }
    }

    roots
}

/// Canonicalize `path` when it exists and strip the Windows `\\?\` verbatim
/// prefix; non-existing paths are returned unchanged.
pub(crate) fn normalize_existing_path(path: &Path) -> PathBuf {
    match fs::canonicalize(path) {
        Ok(canonical) => strip_verbatim_prefix(canonical),
        Err(_) => path.to_path_buf(),
    }
}

fn strip_verbatim_prefix(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn normalized_path_key(path: &Path) -> String {
    if cfg!(windows) {
        path.to_string_lossy().to_lowercase()
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// Comparison key for path dedupe. Windows paths are case-insensitive.
pub(crate) fn path_key(path: &Path) -> String {
    normalized_path_key(&normalize_existing_path(path))
}

/// Normalize candidates (resolve symlinks, strip verbatim prefixes), keep only
/// those whose `steamapps` is a directory, dedupe and preserve priority order.
pub(crate) fn filter_existing_steam_roots(candidates: Vec<SteamRoot>) -> Vec<SteamRoot> {
    let mut roots = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for candidate in candidates {
        let normalized = normalize_existing_path(&candidate.path);
        if !normalized.join("steamapps").is_dir() {
            continue;
        }
        let key = normalized_path_key(&normalized);
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        roots.push(SteamRoot {
            path: normalized,
            source: candidate.source,
        });
    }
    roots
}

/// Candidate Steam installation roots for the current platform, in priority
/// order, normalized and deduplicated. Roots without a `steamapps` directory
/// are filtered out.
pub fn steam_roots() -> Vec<SteamRoot> {
    let env = SteamEnv::current();
    let candidates = if cfg!(target_os = "windows") {
        windows_steam_roots(crate::steam_registry::platform_registry(), &env)
    } else if cfg!(target_os = "macos") {
        macos_steam_roots(&env)
    } else if cfg!(target_os = "linux") {
        linux_steam_roots(&env)
    } else {
        Vec::new()
    };
    filter_existing_steam_roots(candidates)
}

fn parse_vdf_string_pair(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix('"')?;
    let key_end = rest.find('"')?;
    let key = &rest[..key_end];
    let after = rest[key_end + 1..].trim_start();
    let value_rest = after.strip_prefix('"')?;
    let value_end = value_rest.find('"')?;
    let raw = &value_rest[..value_end];
    Some((key.to_string(), raw.replace("\\\\", "\\")))
}

/// Parse every `"path" "..."` entry from `libraryfolders.vdf`, sorted and
/// deduplicated. When the file uses the legacy flat format
/// (`"1" "E:\\Gry\\Steam"`), numeric keys are read instead.
pub fn parse_libraryfolders_paths(vdf_text: &str) -> Vec<PathBuf> {
    let mut paths: Vec<PathBuf> = Vec::new();

    for line in vdf_text.lines() {
        let line = line.trim();
        if !line.starts_with('"') {
            continue;
        }
        if let Some((key, value)) = parse_vdf_string_pair(line) {
            if key.eq_ignore_ascii_case("path") {
                paths.push(PathBuf::from(value));
            }
        }
    }

    if paths.is_empty() {
        for line in vdf_text.lines() {
            let line = line.trim();
            if !line.starts_with('"') {
                continue;
            }
            if let Some((key, value)) = parse_vdf_string_pair(line) {
                if !key.is_empty() && key.chars().all(|c| c.is_ascii_digit()) {
                    paths.push(PathBuf::from(value));
                }
            }
        }
    }

    paths.sort();
    paths.dedup();
    paths
}

/// Map a Windows drive path from a VDF (`D:\\SteamLibrary`) into a
/// CrossOver/Whisky bottle: `C:` maps to `<bottle>/drive_c/...`, other drives
/// to `<bottle>/dosdevices/<lower>:/...`.
pub(crate) fn map_windows_drive_path(bottle_root: &Path, raw: &Path) -> Option<PathBuf> {
    let text = raw.to_string_lossy();
    let bytes = text.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    let rest = text[2..].trim_start_matches(['\\', '/']);
    let mut mapped = bottle_root.to_path_buf();
    if drive == 'c' {
        mapped.push("drive_c");
    } else {
        mapped.push("dosdevices");
        mapped.push(format!("{drive}:"));
    }
    for part in rest.split(['\\', '/']).filter(|part| !part.is_empty()) {
        mapped.push(part);
    }
    Some(mapped)
}

/// Derive the bottle root from a Steam root path that has a `drive_c`
/// ancestor.
pub(crate) fn bottle_root_from_steam_root(steam_root: &Path) -> Option<PathBuf> {
    for ancestor in steam_root.ancestors() {
        if ancestor
            .file_name()
            .is_some_and(|name| name.to_string_lossy().eq_ignore_ascii_case("drive_c"))
        {
            return ancestor.parent().map(Path::to_path_buf);
        }
    }
    None
}

/// Like [`library_roots`] with an explicit bottle root for mapping Windows
/// drive paths listed in `libraryfolders.vdf` into the bottle.
pub(crate) fn library_roots_with_bottle(
    steam_root: &Path,
    bottle_root: Option<&Path>,
) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![steam_root.to_path_buf()];
    let mut seen: Vec<String> = vec![path_key(steam_root)];

    let libraryfolders = steam_root.join("steamapps").join("libraryfolders.vdf");
    if let Ok(text) = fs::read_to_string(&libraryfolders) {
        for raw_path in parse_libraryfolders_paths(&text) {
            let candidate =
                match bottle_root.and_then(|bottle| map_windows_drive_path(bottle, &raw_path)) {
                    Some(mapped) => mapped,
                    None => raw_path,
                };
            let candidate = normalize_existing_path(&candidate);
            let key = normalized_path_key(&candidate);
            if seen.contains(&key) {
                continue;
            }
            seen.push(key);
            roots.push(candidate);
        }
    }
    roots
}

/// All Steam library roots for one Steam installation: the root itself first,
/// then the paths listed in `steamapps/libraryfolders.vdf`, normalized and
/// deduplicated. A missing VDF yields just the root.
pub fn library_roots(steam_root: &Path) -> Vec<PathBuf> {
    let bottle_root = if cfg!(target_os = "macos") {
        bottle_root_from_steam_root(steam_root)
    } else {
        None
    };
    library_roots_with_bottle(steam_root, bottle_root.as_deref())
}

/// Workshop content directory for one app inside a Steam library:
/// `<library_root>/steamapps/workshop/content/<app_id>`.
pub fn workshop_content_dir(library_root: &Path, app_id: &str) -> PathBuf {
    library_root
        .join("steamapps")
        .join("workshop")
        .join("content")
        .join(app_id)
}

/// Derive the Steam library containing `game_dir` from the canonical
/// `<lib>/steamapps/common/<Game>` layout.
pub(crate) fn library_root_from_game_dir(game_dir: &Path) -> Option<PathBuf> {
    // A macOS `.app` bundle path (any case, trailing slash included) sits one
    // level below the game root.
    let game_dir = crate::directories::normalize_macos_app(game_dir);
    let common = game_dir.parent()?;
    if !common
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("common"))
    {
        return None;
    }
    let steamapps = common.parent()?;
    if !steamapps
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("steamapps"))
    {
        return None;
    }
    let library_root = steamapps.parent()?;
    if library_root.as_os_str().is_empty() {
        return None;
    }
    Some(library_root.to_path_buf())
}

/// Every library that may hold `game_dir`'s Workshop content, sorted and
/// deduplicated; empty when the path is not a `<lib>/steamapps/common/<Game>`
/// installation.
///
/// The game's own library lists its siblings in
/// `steamapps/libraryfolders.vdf`, and the platform Steam roots add the
/// client's default library — together they cover a game installed in any
/// library of any client on the machine. A path that is not inside a Steam
/// layout yields nothing, so sandbox and manually copied installs never pick
/// up Workshop content that does not belong to them.
pub fn game_library_roots(game_dir: &Path) -> Vec<PathBuf> {
    // Only a real `<lib>/steamapps/common/<Game>` installation is considered:
    // a directory that does not sit in a Steam layout (a manual copy, a
    // sandbox) must never pick up an unrelated Steam installation's Workshop
    // content.
    let Some(game_library) = library_root_from_game_dir(game_dir) else {
        return Vec::new();
    };

    let mut roots = library_roots(&game_library);
    for steam_root in steam_roots() {
        roots.extend(library_roots(&steam_root.path));
    }
    roots.sort();
    roots.dedup();
    roots
}

/// Ranking for the same item id present in several libraries: a copy that
/// ships the installable archive wins, then one with recognized content, then
/// the larger copy. Ties keep the first copy seen, so a stale `Other` copy —
/// measured: an item whose unpacked tree survived a library move — never
/// shadows the copy a library scan can actually install.
fn copy_rank(item: &WorkshopItem) -> (u8, u8, u64) {
    (
        item.archive.is_some() as u8,
        (item.kind_hint != WorkshopItemKind::Other) as u8,
        item.size_bytes,
    )
}

/// Scan every `<lib>/steamapps/workshop/content/<app_id>/<entry>` directory
/// across `libraries`. Missing or unreadable libraries and content roots are
/// skipped silently. Items are sorted by `item_id` ascending.
pub fn scan_workshop_items(libraries: &[PathBuf], app_id: &str) -> Vec<WorkshopItem> {
    // One entry per item id: the same subscription can be present in several
    // libraries after a library move, and the stale copy is often the empty
    // one (measured: an item whose `media/packages` holds an empty directory
    // shadowed the complete copy in the other library). The copy with real
    // content wins; identical copies keep the first seen.
    let mut by_id: HashMap<String, WorkshopItem> = HashMap::new();

    for library in libraries {
        let content_dir = workshop_content_dir(library, app_id);
        let Ok(entries) = fs::read_dir(&content_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(file_type) = entry.file_type() else {
                continue;
            };
            if file_type.is_symlink() || !file_type.is_dir() {
                continue;
            }
            let path = entry.path();
            let item_id = entry.file_name().to_string_lossy().into_owned();
            let kind_hint = classify_workshop_item(&path);
            let archive = root_rwr_archive(&path);
            let mut size_bytes = 0u64;
            let mut modified_ms = 0u64;
            collect_size_and_modified(&path, &mut size_bytes, &mut modified_ms);
            let candidate = WorkshopItem {
                item_id: item_id.clone(),
                path,
                size_bytes,
                modified_ms,
                kind_hint,
                archive,
            };
            // A stale `Other` copy must never shadow one that can be
            // installed: rank the copies and keep the first on a tie.
            let replace = match by_id.get(&item_id) {
                Some(existing) => copy_rank(&candidate) > copy_rank(existing),
                None => true,
            };
            if replace {
                by_id.insert(item_id, candidate);
            }
        }
    }

    let mut items: Vec<WorkshopItem> = by_id.into_values().collect();
    items.sort_by(|a, b| a.item_id.cmp(&b.item_id));
    items
}

/// The item's root-level RWRMI archive, when it ships one.
pub fn root_rwr_archive_pub(item_dir: &Path) -> Option<PathBuf> {
    root_rwr_archive(item_dir)
}

fn root_rwr_archive(item_dir: &Path) -> Option<PathBuf> {
    let entries = fs::read_dir(item_dir).ok()?;
    let mut archives: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry
                .file_type()
                .map(|kind| kind.is_file())
                .unwrap_or(false)
        })
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                && zip_is_rwr_package(path)
        })
        .collect();
    archives.sort();
    archives.into_iter().next()
}

/// Classify one Workshop item by what can actually be installed from it.
///
/// A `*.rextpkg` at the item root wins (`Rext`, spec §9.2 first-level rule).
/// A `media/` directory alone is not enough: Workshop items routinely carry
/// screenshots, spreadsheets or a stray folder next to it, and RWR only loads
/// a package once `media/packages/<name>/package_config.xml` exists. The item
/// is `Rwrmi` only when a root-level zip carries `config.json`.
fn classify_workshop_item(item_dir: &Path) -> WorkshopItemKind {
    let Ok(entries) = fs::read_dir(item_dir) else {
        return WorkshopItemKind::Other;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        if file_type.is_file() {
            if entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("rextpkg"))
            {
                return WorkshopItemKind::Rext;
            }
            if entry
                .path()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
                && zip_is_rwr_package(&entry.path())
            {
                return WorkshopItemKind::Rwrmi;
            }
        }
    }
    // An RWRMI item is installable only when it ships a package archive in the
    // format this toolbox produces (`config.json` + `media/`). A bare
    // `media/packages` tree is not enough: those items are the authors' unpacked
    // working copies, and listing them made the page show dozens of rows that
    // could not be installed as a unit.
    WorkshopItemKind::Other
}

/// True when a root-level `*.zip` is an RWRMI mod package.
///
/// `bundle_mod` writes `config.json` at the archive root plus a `media/` tree,
/// and `read_zip` in `rwrmi.rs` refuses an archive without that config, so the
/// same marker decides here. A zip shipped as extra content (fonts, item
/// bundles under `media/packages/<name>/`) never reaches this check: only
/// item-root files are considered.
fn zip_is_rwr_package(path: &Path) -> bool {
    let Ok(file) = fs::File::open(path) else {
        return false;
    };
    let Ok(mut archive) = zip::ZipArchive::new(std::io::BufReader::new(file)) else {
        return false;
    };
    (0..archive.len()).any(|index| {
        archive
            .by_index(index)
            .map(|entry| {
                entry
                    .name()
                    .map(|name| {
                        name.trim_start_matches("./")
                            .eq_ignore_ascii_case("config.json")
                    })
                    .unwrap_or(false)
            })
            .unwrap_or(false)
    })
}

/// Names of the installable RWR packages inside `media/packages`, sorted.
///
/// A directory only counts when it carries `package_config.xml`, so notes and
/// loose files sitting next to real packages are not offered as packages.
pub fn rwr_package_names(media_dir: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(media_dir.join("packages")) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|entry| {
            entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false)
                && entry.path().join("package_config.xml").is_file()
        })
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// Recursively accumulate regular-file sizes and the maximum file mtime (in ms
/// since the UNIX epoch) under `dir`. Symlinks are skipped and unreadable
/// entries are ignored.
fn collect_size_and_modified(dir: &Path, size_bytes: &mut u64, modified_ms: &mut u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if file_type.is_symlink() {
            continue;
        }
        let path = entry.path();
        if file_type.is_dir() {
            collect_size_and_modified(&path, size_bytes, modified_ms);
        } else if file_type.is_file() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            *size_bytes = size_bytes.saturating_add(metadata.len());
            if let Some(ms) = metadata
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
            {
                if ms > *modified_ms {
                    *modified_ms = ms;
                }
            }
        }
    }
}

/// Read per-item `timeupdated` values from
/// `<library_root>/steamapps/workshop/appworkshop_<app_id>.acf`. Missing or
/// malformed files yield an empty map.
pub fn workshop_item_updated_times(library_root: &Path, app_id: &str) -> HashMap<String, u64> {
    let acf_path = library_root
        .join("steamapps")
        .join("workshop")
        .join(format!("appworkshop_{app_id}.acf"));
    let Ok(text) = fs::read_to_string(acf_path) else {
        return HashMap::new();
    };
    parse_updated_times(&text)
}

enum AcfToken {
    Str(String),
    Open,
    Close,
}

fn tokenize_acf(text: &str) -> Vec<AcfToken> {
    let mut tokens = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            c if c.is_whitespace() => {}
            '{' => tokens.push(AcfToken::Open),
            '}' => tokens.push(AcfToken::Close),
            '"' => {
                let mut value = String::new();
                while let Some(next) = chars.next() {
                    match next {
                        '\\' => {
                            if let Some(escaped) = chars.next() {
                                value.push(escaped);
                            }
                        }
                        '"' => break,
                        other => value.push(other),
                    }
                }
                tokens.push(AcfToken::Str(value));
            }
            other => {
                let mut value = String::new();
                value.push(other);
                while let Some(&next) = chars.peek() {
                    if next.is_whitespace() || next == '{' || next == '}' || next == '"' {
                        break;
                    }
                    value.push(next);
                    chars.next();
                }
                tokens.push(AcfToken::Str(value));
            }
        }
    }
    tokens
}

/// Read a top-level value from an ACF/VDF block (for example `installdir` or
/// `StateFlags` from `appmanifest_<id>.acf`). Keys are matched
/// case-insensitively.
pub(crate) fn acf_value(text: &str, wanted: &str) -> Option<String> {
    let tokens = tokenize_acf(text);
    let mut block_path: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            AcfToken::Str(key) => match tokens.get(i + 1) {
                Some(AcfToken::Open) => {
                    block_path.push(key.clone());
                    i += 2;
                }
                Some(AcfToken::Str(value)) => {
                    if block_path.len() == 1 && key.eq_ignore_ascii_case(wanted) {
                        return Some(value.clone());
                    }
                    i += 2;
                }
                _ => i += 1,
            },
            AcfToken::Close => {
                block_path.pop();
                i += 1;
            }
            AcfToken::Open => i += 1,
        }
    }
    None
}

fn parse_updated_times(text: &str) -> HashMap<String, u64> {
    let mut updated = HashMap::new();
    let tokens = tokenize_acf(text);
    let mut block_path: Vec<String> = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i] {
            AcfToken::Str(key) => match tokens.get(i + 1) {
                Some(AcfToken::Open) => {
                    block_path.push(key.clone());
                    i += 2;
                }
                Some(AcfToken::Str(value)) => {
                    if key == "timeupdated" {
                        if let Some(item_id) = item_id_for(&block_path) {
                            if let Ok(ts) = value.parse::<u64>() {
                                updated.insert(item_id.to_string(), ts);
                            }
                        }
                    }
                    i += 2;
                }
                _ => i += 1,
            },
            AcfToken::Close => {
                block_path.pop();
                i += 1;
            }
            AcfToken::Open => i += 1,
        }
    }
    updated
}

/// Return the item id when `block_path` is an item block directly inside
/// `WorkshopItemsInstalled`: `[..., "WorkshopItemsInstalled", "<item_id>"]`.
fn item_id_for(block_path: &[String]) -> Option<&str> {
    let len = block_path.len();
    if len < 2 || block_path[len - 2] != "WorkshopItemsInstalled" {
        return None;
    }
    Some(block_path[len - 1].as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_root(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "rwr-steam-library-{tag}-{}-{nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn library_roots_reads_vdf_and_dedupes() {
        let root = temp_root("vdf");
        let steamapps = root.join("steamapps");
        fs::create_dir_all(&steamapps).unwrap();
        let lib_a = root.join("library-a");
        let lib_b = root.join("library-b");
        let vdf = format!(
            "\"libraryfolders\"\n{{\n\t\"0\"\n\t{{\n\t\t\"path\" \"{root}\"\n\t}}\n\t\"1\"\n\t{{\n\t\t\"path\" \"{lib_a}\"\n\t}}\n\t\"2\"\n\t{{\n\t\t\"path\" \"{lib_b}\"\n\t}}\n}}\n",
            root = root.display(),
            lib_a = lib_a.display(),
            lib_b = lib_b.display(),
        );
        fs::write(steamapps.join("libraryfolders.vdf"), vdf).unwrap();

        let roots = library_roots(&root);
        let mut expected = vec![root.clone(), lib_a, lib_b];
        expected.sort();
        assert_eq!(roots, expected);
        assert_eq!(roots.len(), 3);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn library_roots_missing_vdf_is_root_only() {
        let root = temp_root("missing-vdf");

        assert_eq!(library_roots(&root), vec![root.clone()]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_escaped_windows_paths() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\" \"D:\\\\Games\\\\SteamLibrary\"\n\t}\n}\n";

        assert_eq!(
            parse_libraryfolders_paths(vdf),
            vec![PathBuf::from(r"D:\Games\SteamLibrary")]
        );
    }

    #[test]
    fn library_root_from_game_dir_strips_macos_app_bundle() {
        let lib = PathBuf::from("lib").join("SteamLibrary");
        let game = lib
            .join("steamapps")
            .join("common")
            .join("RunningWithRifles");
        let expected = Some(lib);

        assert_eq!(library_root_from_game_dir(&game), expected);
        assert_eq!(
            library_root_from_game_dir(&game.join("RunningWithRifles.app")),
            expected
        );
        assert_eq!(
            library_root_from_game_dir(&game.join("runningwithrifles.app")),
            expected
        );
        let trailing = PathBuf::from(format!("{}/", game.join("runningwithrifles.app").display()));
        assert_eq!(library_root_from_game_dir(&trailing), expected);

        assert_eq!(
            library_root_from_game_dir(&game.join("RunningWithRifles.app").join("Contents")),
            None
        );
        assert_eq!(library_root_from_game_dir(&game), expected);
    }

    #[test]
    fn game_library_roots_empty_outside_steam_layout() {
        let tmp = temp_root("no-layout");
        let game = tmp.join("StandaloneGame");
        fs::create_dir_all(&game).unwrap();

        // A path outside `<lib>/steamapps/common/<Game>` must not inherit the
        // Workshop content of whatever Steam client this machine happens to
        // have installed.
        assert!(game_library_roots(&game).is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn game_library_roots_includes_vdf_siblings() {
        let tmp = temp_root("vdf-siblings");
        let lib = tmp.join("lib");
        let sibling = tmp.join("sibling-lib");
        let steamapps = lib.join("steamapps");
        let game = steamapps.join("common").join("Game");
        fs::create_dir_all(&game).unwrap();
        fs::create_dir_all(sibling.join("steamapps")).unwrap();
        fs::write(
            steamapps.join("libraryfolders.vdf"),
            format!(
                "\"libraryfolders\"\n{{\n\t\"1\"\n\t{{\n\t\t\"path\" \"{}\"\n\t}}\n}}\n",
                sibling.display()
            ),
        )
        .unwrap();

        let roots = game_library_roots(&game);
        assert!(roots.contains(&lib));
        assert!(roots.contains(&sibling));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn game_library_roots_derives_from_install_dir() {
        let tmp = temp_root("game-dir");
        let lib = tmp.join("lib");
        let game = lib.join("steamapps").join("common").join("Game");
        fs::create_dir_all(&game).unwrap();

        let roots = game_library_roots(&game);
        assert!(roots.contains(&lib));

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn scan_classifies_rext_rwrmi_and_other() {
        let root = temp_root("scan-kinds");
        let content = workshop_content_dir(&root, RWR_APP_ID);
        let rext = content.join("1003");
        let rwrmi = content.join("1001");
        let unpacked = content.join("1002");
        let other = content.join("1004");
        fs::create_dir_all(&rext).unwrap();
        fs::create_dir_all(&rwrmi).unwrap();
        // An unpacked `media/packages` tree is somebody's working copy, not an
        // installable item: it stays `Other` (TASK decision).
        fs::create_dir_all(unpacked.join("media").join("packages").join("Mod")).unwrap();
        fs::write(
            unpacked
                .join("media")
                .join("packages")
                .join("Mod")
                .join("package_config.xml"),
            b"x",
        )
        .unwrap();
        fs::create_dir_all(&other).unwrap();
        fs::write(rext.join("Mod.REXTPKG"), b"x").unwrap();
        fs::write(other.join("screenshot.jpg"), b"x").unwrap();
        // A zip without `config.json` is content, not a package.
        write_plain_zip(&other.join("fonts.zip"), "media/fonts/x.ttf");
        write_rwr_zip(&rwrmi.join("Mod-1.0.0.zip"));

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        let ids: Vec<&str> = items.iter().map(|i| i.item_id.as_str()).collect();
        assert_eq!(ids, vec!["1001", "1002", "1003", "1004"]);
        let by_id = |id: &str| items.iter().find(|i| i.item_id == id).unwrap().kind_hint;
        assert_eq!(
            by_id("1001"),
            WorkshopItemKind::Rwrmi,
            "archive in the item root"
        );
        assert_eq!(
            by_id("1002"),
            WorkshopItemKind::Other,
            "unpacked tree is not installable"
        );
        assert_eq!(by_id("1003"), WorkshopItemKind::Rext);
        assert_eq!(by_id("1004"), WorkshopItemKind::Other);

        let _ = fs::remove_dir_all(&root);
    }

    /// Writes a zip holding `<entry>` so classification can inspect it.
    fn write_plain_zip(path: &Path, entry: &str) {
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        writer
            .start_file(entry, zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        writer.finish().unwrap();
    }

    /// Writes an RWRMI package archive (`config.json` + `media/`).
    fn write_rwr_zip(path: &Path) {
        let file = fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("config.json", options).unwrap();
        std::io::Write::write_all(&mut writer, b"{}").unwrap();
        writer
            .start_file("media/packages/Mod/package_config.xml", options)
            .unwrap();
        std::io::Write::write_all(&mut writer, b"x").unwrap();
        writer.finish().unwrap();
    }

    #[test]
    fn scan_skips_missing_library_and_missing_content_root() {
        let root = temp_root("scan-missing");
        let real = workshop_content_dir(&root, RWR_APP_ID).join("42");
        fs::create_dir_all(&real).unwrap();
        let missing = root.join("does-not-exist");
        let empty_lib = temp_root("scan-empty-lib");

        let items = scan_workshop_items(&[missing, empty_lib.clone(), root.clone()], RWR_APP_ID);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].item_id, "42");
        assert_eq!(items[0].path, real);

        let _ = fs::remove_dir_all(&root);
        let _ = fs::remove_dir_all(&empty_lib);
    }

    /// A `media/` directory without `media/packages/<name>/package_config.xml`
    /// is not installable: Workshop items routinely carry screenshots, loose
    /// notes or a stray folder, and none of those are RWR packages.
    #[test]
    fn scan_treats_media_without_package_marker_as_other() {
        let root = temp_root("scan-no-package");
        let content = workshop_content_dir(&root, RWR_APP_ID);
        let stray_media = content.join("901");
        fs::create_dir_all(stray_media.join("media").join("notes")).unwrap();
        fs::write(
            stray_media.join("media").join("notes").join("readme.txt"),
            b"x",
        )
        .unwrap();
        // A package directory without the marker is not a package either.
        let unmarked = content.join("902");
        fs::create_dir_all(unmarked.join("media").join("packages").join("Half")).unwrap();
        fs::write(
            unmarked
                .join("media")
                .join("packages")
                .join("Half")
                .join("a.xml"),
            b"x",
        )
        .unwrap();

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        let by_id = |id: &str| items.iter().find(|i| i.item_id == id).unwrap().kind_hint;
        assert_eq!(by_id("901"), WorkshopItemKind::Other);
        assert_eq!(by_id("902"), WorkshopItemKind::Other);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn rwr_package_names_lists_only_marked_directories() {
        let root = temp_root("package-names");
        let media = root.join("media");
        let marked = media.join("packages").join("Alpha");
        fs::create_dir_all(&marked).unwrap();
        fs::write(marked.join("package_config.xml"), b"x").unwrap();
        let unmarked = media.join("packages").join("Beta");
        fs::create_dir_all(&unmarked).unwrap();
        fs::write(unmarked.join("readme.txt"), b"x").unwrap();
        // A loose file next to the package directories is not a package.
        fs::write(media.join("packages").join("changelog.txt"), b"x").unwrap();

        assert_eq!(rwr_package_names(&media), vec!["Alpha".to_string()]);

        let _ = fs::remove_dir_all(&root);
    }

    /// Minimal zip writer so tests can build an RWRMI archive without a
    /// dependency on `bundle_mod`.
    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut file = fs::File::create(path).unwrap();
        {
            let mut writer = zip::ZipWriter::new(&mut file);
            for (name, bytes) in entries {
                writer
                    .start_file::<_, ()>(*name, zip::write::SimpleFileOptions::default())
                    .unwrap();
                writer.write_all(bytes).unwrap();
            }
            writer.finish().unwrap();
        }
    }

    #[test]
    fn root_zip_with_config_is_an_rwrmi_item() {
        let root = temp_root("zip-item");
        let item = workshop_content_dir(&root, RWR_APP_ID).join("42");
        fs::create_dir_all(&item).unwrap();
        write_zip(
            &item.join("MyMod.zip"),
            &[("config.json", b"{}"), ("media/packages/A/a.rwmod", b"x")],
        );

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind_hint, WorkshopItemKind::Rwrmi);
        assert_eq!(
            items[0].archive.as_deref(),
            Some(item.join("MyMod.zip").as_path())
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn root_zip_without_config_is_not_a_package() {
        let root = temp_root("plain-zip");
        let item = workshop_content_dir(&root, RWR_APP_ID).join("43");
        fs::create_dir_all(&item).unwrap();
        // Fonts / item bundles ship zips too; without `config.json` it is not
        // an installable mod.
        write_zip(&item.join("fonts.zip"), &[("font.ttf", b"x")]);

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind_hint, WorkshopItemKind::Other);
        assert!(items[0].archive.is_none());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn duplicate_items_across_libraries_keep_the_copy_with_content() {
        let first = temp_root("lib-a");
        let second = temp_root("lib-b");
        // A stale copy left behind by a library move: an unpacked tree only...
        let stale = workshop_content_dir(&first, RWR_APP_ID).join("99");
        fs::create_dir_all(stale.join("media").join("packages").join("Empty")).unwrap();
        // ...and the installable copy, which ships the package archive.
        let complete = workshop_content_dir(&second, RWR_APP_ID).join("99");
        fs::create_dir_all(&complete).unwrap();
        write_rwr_zip(&complete.join("Real-1.0.0.zip"));

        let items = scan_workshop_items(&[first.clone(), second.clone()], RWR_APP_ID);
        assert_eq!(items.len(), 1, "one row per item id");
        assert_eq!(items[0].path, complete);
        assert_eq!(items[0].kind_hint, WorkshopItemKind::Rwrmi);
        assert_eq!(
            items[0].archive.as_deref(),
            Some(complete.join("Real-1.0.0.zip").as_path())
        );

        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
    }

    #[test]
    fn bigger_other_copy_does_not_shadow_the_installable_copy() {
        let first = temp_root("lib-content");
        let second = temp_root("lib-other");
        // The installable copy appears first...
        let complete = workshop_content_dir(&first, RWR_APP_ID).join("98");
        fs::create_dir_all(&complete).unwrap();
        write_rwr_zip(&complete.join("Real-1.0.0.zip"));
        // ...and a larger stale copy with neither archive nor recognized
        // content sits in a second library.
        let other = workshop_content_dir(&second, RWR_APP_ID).join("98");
        fs::create_dir_all(&other).unwrap();
        fs::write(other.join("screenshots.bin"), vec![0u8; 1024 * 1024]).unwrap();

        let items = scan_workshop_items(&[first.clone(), second.clone()], RWR_APP_ID);
        assert_eq!(items.len(), 1, "one row per item id");
        assert_eq!(
            items[0].path, complete,
            "content outranks a larger stale copy"
        );
        assert_eq!(items[0].kind_hint, WorkshopItemKind::Rwrmi);
        assert!(items[0].archive.is_some());

        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
    }

    #[test]
    fn scan_does_not_descend_into_subdirectory_rextpkg() {
        let root = temp_root("scan-subdir");
        let item = workshop_content_dir(&root, RWR_APP_ID).join("77");
        fs::create_dir_all(item.join("sub")).unwrap();
        fs::write(item.join("sub").join("hidden.rextpkg"), b"x").unwrap();

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].kind_hint, WorkshopItemKind::Other);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn item_size_and_modified_are_summed() {
        let root = temp_root("scan-size");
        let item = workshop_content_dir(&root, RWR_APP_ID).join("5");
        fs::create_dir_all(item.join("media").join("nested")).unwrap();
        fs::write(item.join("a.txt"), vec![0u8; 13]).unwrap();
        fs::write(
            item.join("media").join("nested").join("b.bin"),
            vec![0u8; 29],
        )
        .unwrap();

        let items = scan_workshop_items(std::slice::from_ref(&root), RWR_APP_ID);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].size_bytes, 42);
        assert!(items[0].modified_ms > 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn updated_times_parses_acf() {
        let root = temp_root("acf");
        let workshop = root.join("steamapps").join("workshop");
        fs::create_dir_all(&workshop).unwrap();
        let acf = "\"AppWorkshop\"\n{\n\t\"appid\"\t\t\"270150\"\n\t\"WorkshopItemsInstalled\"\n\t{\n\t\t\"1001\"\n\t\t{\n\t\t\t\"size\"\t\t\"1234\"\n\t\t\t\"timeupdated\"\t\t\"1700000001\"\n\t\t}\n\t\t\"1002\"\n\t\t{\n\t\t\t\"timeupdated\"\t\t\"1700000002\"\n\t\t}\n\t}\n}\n";
        fs::write(workshop.join("appworkshop_270150.acf"), acf).unwrap();

        let times = workshop_item_updated_times(&root, RWR_APP_ID);
        assert_eq!(times.len(), 2);
        assert_eq!(times.get("1001"), Some(&1700000001));
        assert_eq!(times.get("1002"), Some(&1700000002));

        assert!(workshop_item_updated_times(&root.join("no-such-lib"), RWR_APP_ID).is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn workshop_content_dir_layout() {
        let lib = PathBuf::from("library");

        assert_eq!(
            workshop_content_dir(&lib, RWR_APP_ID),
            lib.join("steamapps")
                .join("workshop")
                .join("content")
                .join("270150")
        );
    }
}
