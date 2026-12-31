//! Sub-plugin install / enable / disable / uninstall transactions
//! (spec §9.3, §9.8–§9.13).
//!
//! ## Scope
//!
//! Sub-plugin and RExtCore lifecycles are implemented here (spec §9.3–§9.13),
//! including the same-baseline RExtCore update (spec §9.6). Workshop download,
//! `.rextpkg` packing and Tauri command wiring live outside this module. A
//! package that declares an unsupported feature is rejected with
//! [`InstallerError::UnsupportedFeature`] instead of silently skipping declared
//! payload, so an install can never leave a half-applied package.
//!
//! `state.yaml` persistence (§9.3 step 8) is not part of CP3 either: installed
//! state is derived from disk and `plugins.yaml` by [`super::state`], which is
//! what the acceptance checks observe.
//!
//! The game install lock / "game is not running" check (spec §9.2 step 7)
//! belongs to the CP5 Tauri command layer and is not part of this module.
//!
//! ## Transaction skeleton (spec §9.3)
//!
//! Every file mutation goes through [`Transaction`]:
//!
//! 1. expand the payload into `.rext-manager/staging/<txid>/`;
//! 2. validate target paths and conflicts;
//! 3. build the replacement / deletion / backup lists;
//! 4. back up everything that will be overwritten or deleted;
//! 5. write `.rext-manager/journal/<txid>.json` (pre-transaction state as
//!    backup references, target state as operations plus expected hashes);
//! 6. commit through same-volume temporary files plus rename;
//! 7. re-read and hash-verify every target;
//! 8. on failure restore the pre-transaction state from the journal.
//!
//! Transaction ids are a timestamp plus a random suffix. All writes stay below
//! the caller supplied game directory; tests run in a `std::env::temp_dir()`
//! sandbox only.

mod constants;
mod core;
mod core_exe;
mod core_install;
mod core_update;
mod error;
mod fs_util;
mod game_files;
mod journal;
mod preconditions;
mod report;
mod resolution;
mod staging;
mod subplugin;
mod transaction;
mod transaction_ops;

#[cfg(test)]
mod tests;

pub use self::constants::{
    manager_dir, BACKUPS_REL, CONFIGS_REL, CORE_REL, DEFAULTS_REL, GAME_EXE_REL,
    GAME_FILE_BACKUP_ROOT_REL, LOGS_REL, MANAGER_REL, OGRE_INIT_CFG_CONTENT, OGRE_INIT_CFG_REL,
    ORIGINAL_EXE_BACKUP_REL, PLUGINS_YAML_REL, REXT_ROOT_REL, SUBPLUGINS_REL,
};
pub use self::core::{disable_rext_core, enable_rext_core, uninstall_rext_core};
pub use self::core_install::install_rext_core;
pub use self::core_update::update_rext_core;
pub use self::error::{ConflictSource, InstallerError};
pub(crate) use self::fs_util::ensure_directory_if_present;
pub use self::report::{
    CoreInstallReport, CoreToggleReport, CoreUninstallReport, CoreUpdateReport, DisableReport,
    EnableReport, GameFileInstall, GameFileOutcome, InstallAndEnableReport, InstallReport,
    UninstallReport,
};
pub use self::subplugin::{
    disable_subplugin, enable_subplugin, install_and_enable_subplugin, install_subplugin,
    uninstall_subplugin,
};
pub use self::transaction::Transaction;

#[cfg(test)]
use self::constants::JOURNAL_SCHEMA_VERSION;
#[cfg(test)]
use self::fs_util::sha256_bytes;
#[cfg(test)]
use self::journal::{restore_backup, Journal, JournalKind, JournalOperation, JournalStatus};
#[cfg(test)]
use crate::rext::compat::StrictVersion;
#[cfg(test)]
use crate::rext::manifest::{names_conflict, parse_manifest_bytes, Manifest, Sha256Hex};
#[cfg(test)]
use crate::rext::patch::apply_patch;
#[cfg(test)]
use crate::rext::pe::{identify_exe, section_fingerprint, ExeIdentity};
#[cfg(test)]
use crate::rext::state::{read_installed_view, BrokenReason, CoreStatus, PluginStatus};
#[cfg(test)]
use sha2::{Digest, Sha256};
#[cfg(test)]
use std::collections::BTreeMap;
#[cfg(test)]
use std::fs;
#[cfg(test)]
use std::io::{Read, Write};
#[cfg(test)]
use std::path::{Path, PathBuf};
#[cfg(test)]
use yaml_rust2::{Yaml, YamlLoader};
