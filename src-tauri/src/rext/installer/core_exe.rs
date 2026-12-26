use std::fs;
use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::rext::compat::{ensure_core_compatible, is_core_compatible};
use crate::rext::manifest::{parse_manifest_bytes, Manifest, PatchReplacement, Sha256Hex};
use crate::rext::pe::{identify_exe, section_fingerprint, ExeIdentity, VersionTags};
use crate::rext::state::InstalledView;

use super::constants::{CORE_REL, GAME_EXE_REL, ORIGINAL_EXE_BACKUP_REL};
use super::error::InstallerError;
use super::fs_util::{io_error, path_exists, sha256_bytes, write_atomic};
use super::preconditions::{ensure_original_exe_matches, require_plugin_manifest};

// ---------------------------------------------------------------------------
// Precondition helpers
// ---------------------------------------------------------------------------

/// Read `<game>/rwr_game.exe` (spec §8).
pub(super) fn read_game_exe(game_dir: &Path) -> Result<Vec<u8>, InstallerError> {
    let path = game_dir.join(GAME_EXE_REL);
    fs::read(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => InstallerError::GameExeMissing {
            path: GAME_EXE_REL.to_string(),
        },
        _ => io_error(format!("read {}", path.display()), error),
    })
}

/// Classify the current game EXE against one known original (spec §8.5).
pub(super) fn classify_exe(
    exe_bytes: &[u8],
    original: Sha256Hex,
) -> Result<ExeIdentity, InstallerError> {
    identify_exe(exe_bytes, &[original]).map_err(InstallerError::Pe)
}

/// Whether `bytes` is the declared game build: its digest equals
/// `originalExeSha256`, or its §8.3 section fingerprint equals the declared
/// `patchedSectionFingerprint`. §8.2 patching preserves the section
/// fingerprint, so the equality holds for the pristine build and the patched
/// modification alike, while a different game build (e.g. after a Steam
/// update) cannot produce it. This is the identity basis for the shipped
/// plugin test tree, whose EXE digest intentionally differs from the
/// manifest-declared `originalExeSha256`.
pub(super) fn exe_matches_declared_build(
    bytes: &[u8],
    original: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> bool {
    if Sha256Hex::from_bytes(sha256_bytes(bytes)) == original {
        return true;
    }
    match declared_fingerprint {
        Some(expected) => section_fingerprint(bytes).is_ok_and(|actual| actual == expected),
        None => false,
    }
}

/// The `patchInfo.replacements.rwr_game.exe` entry of a core manifest
/// (spec §8.2).
pub(super) fn core_replacement(manifest: &Manifest) -> Result<&PatchReplacement, InstallerError> {
    manifest
        .patch_info
        .as_ref()
        .and_then(|info| {
            info.replacements
                .iter()
                .find(|(exe, _)| exe.eq_ignore_ascii_case(GAME_EXE_REL))
        })
        .map(|(_, replacement)| replacement)
        .ok_or(InstallerError::CorePatchMissing {
            exe: GAME_EXE_REL.to_string(),
        })
}

/// Build the four §8.4 tags for a patched core install.
///
/// `GameVersion` comes from `originalInfo.rwr_game.exe.gameVersionLabel`
/// (spec §8.4); an informational label is not mandatory in the manifest, so a
/// missing one is written as `unknown` rather than blocking the install.
pub(super) fn build_core_tags(manifest: &Manifest, section_fingerprint: Sha256Hex) -> VersionTags {
    VersionTags {
        original_sha256: Some(manifest.original_info.original_exe_sha256.to_string()),
        section_fingerprint: Some(section_fingerprint.to_string()),
        game_version: Some(
            manifest
                .original_info
                .game_version_label
                .clone()
                .unwrap_or_else(|| "unknown".to_string()),
        ),
        patched_timestamp: Some(iso8601_utc_now()),
    }
}

/// Current time as `YYYY-MM-DDTHH:MM:SSZ` (spec §8.4).
fn iso8601_utc_now() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0);
    iso8601_utc_from_unix_seconds(seconds)
}

/// Format a Unix timestamp as `YYYY-MM-DDTHH:MM:SSZ` without a date crate.
fn iso8601_utc_from_unix_seconds(seconds: i64) -> String {
    let days = seconds.div_euclid(86_400);
    let time_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_unix_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time_of_day / 3600,
        (time_of_day % 3600) / 60,
        time_of_day % 60
    )
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's `civil_from_days`).
fn civil_from_unix_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted - era * 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * shifted_month + 2) / 5 + 1) as u32;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    } as u32;
    (year + i64::from(month <= 2), month, day)
}

/// Read the pristine EXE backup and verify it is the declared game build:
/// its digest matches `originalExeSha256`, or its section fingerprint
/// matches the declared `patchedSectionFingerprint` (spec §8.5 step 4).
pub(super) fn read_original_backup(
    game_dir: &Path,
    expected: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> Result<Vec<u8>, InstallerError> {
    let path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
    let bytes = fs::read(&path).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => InstallerError::OriginalBackupMissing {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
        },
        _ => io_error(format!("read {}", path.display()), error),
    })?;
    if !exe_matches_declared_build(&bytes, expected, declared_fingerprint) {
        let actual = Sha256Hex::from_bytes(sha256_bytes(&bytes));
        return Err(InstallerError::OriginalBackupMismatch {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            expected,
            actual,
        });
    }
    Ok(bytes)
}

/// Write the pristine EXE backup outside any transaction (spec §8.5 step 3).
///
/// Idempotent: an existing backup that already hashes to `originalExeSha256`
/// is left untouched. The write itself is atomic (staged temporary file plus
/// same-volume rename and `sync_all`), and because it never enters a
/// transaction journal, a rollback can never delete it.
pub(super) fn persist_original_backup(
    game_dir: &Path,
    baseline: &[u8],
    expected: Sha256Hex,
    declared_fingerprint: Option<Sha256Hex>,
) -> Result<(), InstallerError> {
    let path = game_dir.join(ORIGINAL_EXE_BACKUP_REL);
    if path_exists(&path)? {
        let existing =
            fs::read(&path).map_err(|error| io_error(format!("read {}", path.display()), error))?;
        if exe_matches_declared_build(&existing, expected, declared_fingerprint) {
            return Ok(());
        }
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| io_error(format!("create {}", parent.display()), error))?;
    }
    write_atomic(&path, baseline)?;
    let written =
        fs::read(&path).map_err(|error| io_error(format!("read {}", path.display()), error))?;
    if written != baseline {
        let actual = Sha256Hex::from_bytes(sha256_bytes(&written));
        return Err(InstallerError::VerificationFailed {
            path: ORIGINAL_EXE_BACKUP_REL.to_string(),
            expected: Sha256Hex::from_bytes(sha256_bytes(baseline)).to_string(),
            actual: actual.to_string(),
        });
    }
    Ok(())
}

/// Re-read the written EXE and check identity, tags and fingerprint
/// (spec §9.3 step 7).
pub(super) fn verify_core_exe(
    exe_path: &Path,
    original: Sha256Hex,
    tags: &VersionTags,
    expected_fingerprint: Sha256Hex,
) -> Result<(), InstallerError> {
    let bytes = fs::read(exe_path)
        .map_err(|error| io_error(format!("read {}", exe_path.display()), error))?;
    match classify_exe(&bytes, original)? {
        ExeIdentity::Managed(found) if &found == tags => {}
        found => {
            return Err(InstallerError::VerificationFailed {
                path: GAME_EXE_REL.to_string(),
                expected: format!("managed modification with tags {tags:?}"),
                actual: format!("{found:?}"),
            })
        }
    }
    let actual_fingerprint = section_fingerprint(&bytes)?;
    if actual_fingerprint != expected_fingerprint {
        return Err(InstallerError::VerificationFailed {
            path: GAME_EXE_REL.to_string(),
            expected: expected_fingerprint.to_string(),
            actual: actual_fingerprint.to_string(),
        });
    }
    Ok(())
}

/// Reject an install that is not a same-core reinstall (spec §9.4 premise).
///
/// A core package for another game baseline or another core version is a core
/// update (spec §9.6) and belongs to [`update_rext_core`]; it is rejected here
/// instead of being half-applied as a reinstall. A core directory whose
/// manifest cannot be read is treated as a repair reinstall of the same core.
///
/// Returns the parsed installed core manifest when present and readable —
/// the install flow uses its backfilled `patchedSectionFingerprint` when the
/// package declares none.
pub(super) fn check_reinstall_only(
    game_dir: &Path,
    manifest: &Manifest,
) -> Result<Option<Manifest>, InstallerError> {
    let core_manifest_path = game_dir.join(format!("{CORE_REL}/manifest.yaml"));
    let Ok(bytes) = fs::read(&core_manifest_path) else {
        return Ok(None);
    };
    let Ok(installed) = parse_manifest_bytes(&bytes) else {
        return Ok(None);
    };
    if installed.name != manifest.name
        || installed.original_info.original_exe_sha256 != manifest.original_info.original_exe_sha256
        || installed.version != manifest.version
    {
        // §9.6 (RExtCore update) is not implemented in this checkpoint: a
        // different game baseline or a different core version is an update,
        // and updates must never be half-applied as a reinstall.
        return Err(InstallerError::UnsupportedFeature {
            feature: "rextcore-update",
        });
    }
    Ok(Some(installed))
}

/// Names of the enabled sub-plugins that `core` does not satisfy, in
/// `plugins.yaml` order (spec §9.6 steps 4–6).
///
/// The game baseline is identical before and after a same-baseline update, so
/// the declared `originalExeSha256` of a plugin cannot newly mismatch; only
/// the core compatibility rule (§7.3) can block.
pub(super) fn incompatible_enabled_plugins(
    view: &InstalledView,
    core: &Manifest,
) -> Result<Vec<String>, InstallerError> {
    let mut incompatible = Vec::new();
    for name in &view.enabled {
        let plugin = view
            .plugin(name)
            .ok_or_else(|| InstallerError::PluginNotInstalled { name: name.clone() })?;
        let manifest = require_plugin_manifest(plugin)?;
        // §9.6 step 4: both the compat rule and the original-game identity
        // are checked explicitly; within one same-baseline baseline they can
        // only diverge if a plugin was installed against a foreign core.
        if manifest.original_info.original_exe_sha256 != core.original_info.original_exe_sha256
            || !is_core_compatible(
                core.rextcore_compat_version,
                manifest.rextcore_compat_version,
            )
        {
            incompatible.push(manifest.name.clone());
        }
    }
    Ok(incompatible)
}

/// Every enabled sub-plugin must stay compatible with `core` before the EXE
/// is written (spec §9.5 step 4).
pub(super) fn check_enabled_plugins_compatible(
    view: &InstalledView,
    core: &Manifest,
) -> Result<(), InstallerError> {
    for name in &view.enabled {
        let plugin = view
            .plugin(name)
            .ok_or_else(|| InstallerError::PluginNotInstalled { name: name.clone() })?;
        let manifest = require_plugin_manifest(plugin)?;
        ensure_core_compatible(
            core.rextcore_compat_version,
            manifest.rextcore_compat_version,
            &manifest.name,
        )?;
        ensure_original_exe_matches(manifest, core)?;
    }
    Ok(())
}
