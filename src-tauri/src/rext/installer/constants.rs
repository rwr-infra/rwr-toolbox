use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;

/// Game relative directory holding all RExt runtime files (spec §4).
pub const REXT_ROOT_REL: &str = "RExtPlugins";
/// Game relative manager directory (spec §4).
pub const MANAGER_REL: &str = "RExtPlugins/.rext-manager";
/// Sub-plugin code root (spec §4).
pub const SUBPLUGINS_REL: &str = "RExtPlugins/SubPlugins";
/// RExtCore code root (spec §4).
pub const CORE_REL: &str = "RExtPlugins/RExtCore";
/// Plugin configuration root (spec §4).
pub const CONFIGS_REL: &str = "RExtPlugins/Configs";
/// Plugin log root (spec §4).
pub const LOGS_REL: &str = "RExtPlugins/Logs";
/// Native configuration templates (spec §9.13).
pub const DEFAULTS_REL: &str = "RExtPlugins/.rext-manager/defaults";
/// Loader configuration (spec §5.2).
pub const PLUGINS_YAML_REL: &str = "RExtPlugins/plugins.yaml";
/// The game executable patched by RExtCore (spec §8).
pub const GAME_EXE_REL: &str = "rwr_game.exe";
/// Root of every persistent backup (spec §9.12 step 3).
pub const BACKUPS_REL: &str = "RExtPlugins/.rext-manager/backups";
/// Persistent backup of the pristine game EXE (spec §8.5 step 3).
pub const ORIGINAL_EXE_BACKUP_REL: &str = "RExtPlugins/.rext-manager/backups/original/rwr_game.exe";
/// Persistent backups of game files a plugin overwrote (spec §9.12 step 3).
pub const GAME_FILE_BACKUP_ROOT_REL: &str = "RExtPlugins/.rext-manager/backups/game-files";
/// RExtCore loader configuration (spec §5.1).
pub const OGRE_INIT_CFG_REL: &str = "RExtPlugins/RExtCore/ogre_init.cfg";
/// Fixed `ogre_init.cfg` content (spec §5.1): CRLF line endings, 54 bytes.
pub const OGRE_INIT_CFG_CONTENT: &[u8] =
    b"PluginFolder=.\\RExtPlugins\\RExtCore\r\nPlugin=RExtCore\r\n";

pub(super) const JOURNAL_SCHEMA_VERSION: u32 = 1;
pub(super) static SESSION_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Manager directory for one game directory (spec §4).
pub fn manager_dir(game_dir: &Path) -> PathBuf {
    game_dir.join(MANAGER_REL)
}
