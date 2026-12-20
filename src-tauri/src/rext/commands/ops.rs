use std::path::{Path, PathBuf};

use serde_json::{json, Value};

use tauri::{AppHandle, Emitter};

use crate::rext::installer::PLUGINS_YAML_REL;
use crate::rext::manifest::{names_conflict, Manifest};
use crate::rext::scanner::{
    derive_workshop_dirs, scan, scan_derived_workshops, scan_workshops_tolerant,
};
use crate::rext::state::{read_installed_view, write_plugins_yaml, InstalledView};

use super::error::SerializedError;
use super::process::detect_game_running;
use super::process::{ensure_game_dir_configured, ensure_game_not_running};
use super::view_builders::scan_view;
use super::views::{EnabledOrderView, ScanView};

/// Read-only scan core (spec §9.1 / §9.2). No game-running lock applies.
///
/// An empty `game_dir` is "not configured". Empty Workshop entries are
/// ignored and duplicate paths are collapsed preserving the first occurrence.
/// A non-empty manual list scans only those directories (each at its first
/// level, highest version per plugin identity); a path that is not a
/// directory is downgraded to a `scanner.workshop_dir_not_directory` warning
/// and the remaining directories still scan (TASK decision D1/D2/D3: invalid
/// Workshop configuration must not fail the installed view). An empty list
/// falls back to the Steam `appmanifest` auto-derivation, which degrades to
/// the no-workshop scan when no Steam layout is detected.
#[cfg(test)]
pub(super) fn scan_rext(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
    disabled_items: &[String],
) -> Result<ScanView, SerializedError> {
    scan_rext_with(game_dir, workshop_dirs, disabled_items, true)
}

/// [`scan_rext`] with an explicit workshop switch.
///
/// `scan_workshop == false` returns the installed view only (RExtCore and
/// installed sub-plugins) and never reads a Workshop directory, while still
/// requiring a configured game directory.
pub(super) fn scan_rext_with(
    game_dir: &Path,
    workshop_dirs: &[PathBuf],
    disabled_items: &[String],
    scan_workshop: bool,
) -> Result<ScanView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "scanner.game_dir_missing")?;
    if !scan_workshop {
        let report = scan(&game_dir, None)?;
        return Ok(scan_view(&report));
    }
    let mut configured: Vec<PathBuf> = Vec::new();
    for dir in workshop_dirs {
        if dir.as_os_str().is_empty() {
            continue;
        }
        if !configured.contains(dir) {
            configured.push(dir.clone());
        }
    }
    if configured.is_empty() {
        // The Workshop setting is not configured: derive the Steam Workshop
        // item directories from the game installation (spec §9.2). Without a
        // detectable Steam layout this degrades to the no-workshop scan.
        let derived = derive_workshop_dirs(&game_dir, disabled_items);
        let report = if derived.is_empty() {
            scan(&game_dir, None)?
        } else {
            scan_derived_workshops(&game_dir, &derived)?
        };
        return Ok(scan_view(&report));
    }
    let (report, warnings) = scan_workshops_tolerant(&game_dir, &configured)?;
    let mut view = scan_view(&report);
    // Manually configured scan directories have no Workshop item identity:
    // recording an item id from the path would offer a Remove action whose
    // disabled-item list is never consulted for configured sources, so every
    // available row from a manual directory reports `workshopItemId: null`.
    for package in &mut view.available {
        package.workshop_item_id = None;
    }
    view.warnings
        .extend(warnings.into_iter().map(SerializedError::from));
    Ok(view)
}

/// Reorder the `enabled` list of `plugins.yaml` (spec §5.2).
///
/// `names` must be a permutation of the current enabled list — same members,
/// matched with the name-conflict rule. The list defines the sub-plugin load
/// order, so it only ever permutes, never adds or removes. A dependency must
/// load before its dependent (spec §9.9 step 5); a submitted order that
/// violates this is rejected unless `force` is `true`.
pub(super) fn set_plugins_order(
    game_dir: &Path,
    names: &[String],
    force: bool,
    game_running: bool,
) -> Result<EnabledOrderView, SerializedError> {
    let game_dir = ensure_game_dir_configured(game_dir, "state.game_dir_missing")?;
    ensure_game_not_running(game_running)?;
    let view = read_installed_view(&game_dir).map_err(SerializedError::from)?;
    if view.core.is_none() {
        return Err(SerializedError::new(
            "state.core_missing",
            "§5.2",
            "RExtCore is not installed; there is no plugin load order to reorder",
        ));
    }
    if names.len() != view.enabled.len() {
        return Err(SerializedError::new(
            "state.order_mismatch",
            "§5.2",
            format!(
                "the submitted order has {} entries, but {} plugins are enabled",
                names.len(),
                view.enabled.len()
            ),
        ));
    }
    let mut ordered = Vec::with_capacity(names.len());
    let mut remaining: Vec<String> = view.enabled.clone();
    for name in names {
        let position = remaining
            .iter()
            .position(|candidate| names_conflict(candidate, name))
            .ok_or_else(|| {
                SerializedError::new(
                    "state.order_unknown_plugin",
                    "§5.2",
                    format!("\"{name}\" is not part of the enabled plugin list"),
                )
            })?;
        ordered.push(remaining.remove(position));
    }
    let conflicts = order_dependency_conflicts(&view, &ordered);
    if !conflicts.is_empty() && !force {
        let pairs: Vec<Value> = conflicts
            .iter()
            .map(|(dependent, dependency)| {
                json!({ "dependent": dependent, "dependency": dependency })
            })
            .collect();
        return Err(SerializedError::new(
            "order.dependency_conflict",
            "§5.2",
            format!(
                "the submitted order loads plugins before their dependencies: {}",
                conflicts
                    .iter()
                    .map(|(dependent, dependency)| format!("{dependent} requires {dependency}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        )
        .with_details(Some(json!({ "pairs": pairs }))));
    }
    write_plugins_yaml(&game_dir.join(PLUGINS_YAML_REL), &ordered)
        .map_err(SerializedError::from)?;
    Ok(EnabledOrderView { enabled: ordered })
}

/// Pairs `(dependent, dependency)` whose dependency chain loads after the
/// dependent in `ordered` (dependencies must come first, spec §9.9 step 5).
///
/// The comparison uses the transitive dependency closure, so reversing a
/// chain reports both the direct and the inherited inversions.
fn order_dependency_conflicts(view: &InstalledView, ordered: &[String]) -> Vec<(String, String)> {
    let mut conflicts = Vec::new();
    for (index, name) in ordered.iter().enumerate() {
        let Some(manifest) = view
            .plugin(name)
            .and_then(|plugin| plugin.manifest.as_ref())
        else {
            continue;
        };
        let mut dependencies = Vec::new();
        collect_order_dependencies(view, manifest, &mut dependencies, &mut vec![name.clone()]);
        for dependency in &dependencies {
            let Some(dependency_index) = ordered
                .iter()
                .position(|candidate| names_conflict(candidate, dependency))
            else {
                continue;
            };
            if dependency_index > index {
                conflicts.push((name.clone(), dependency.clone()));
            }
        }
    }
    conflicts
}

/// Transitive dependency closure of `manifest` over the installed plugins.
fn collect_order_dependencies(
    view: &InstalledView,
    manifest: &Manifest,
    closure: &mut Vec<String>,
    visiting: &mut Vec<String>,
) {
    for (dependency, _) in &manifest.dependencies {
        if closure
            .iter()
            .chain(visiting.iter())
            .any(|known| names_conflict(known, dependency))
        {
            continue;
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            continue;
        };
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            continue;
        };
        visiting.push(dependency_plugin.name.clone());
        collect_order_dependencies(view, dependency_manifest, closure, visiting);
        visiting.pop();
        closure.push(dependency_plugin.name.clone());
    }
}

/// Event a mutating command emits so the page can label the current step
/// (feedback #4 / #9).
const REXT_PROGRESS_EVENT: &str = "rext://progress";
/// Step emitted before the game-process probe, the slow part of a mutation.
const PROGRESS_GAME_CHECK: &str = "game-check";
/// Step emitted once the probe cleared the mutation.
const PROGRESS_MUTATING: &str = "mutating";

/// Emit one `rext://progress` step to the page.
///
/// A dropped emit only costs the step label — the mutation itself is
/// unaffected — so the send error is deliberately ignored.
fn emit_progress(app: &AppHandle, step: &str) {
    let _ = app.emit(REXT_PROGRESS_EVENT, json!({ "step": step }));
}

/// Progress sink of one command, derived from its [`AppHandle`].
pub(super) fn app_progress(app: &AppHandle) -> impl FnMut(&str) + '_ {
    move |step| emit_progress(app, step)
}

/// Validate the game directory, report progress, probe the game process and
/// hand the resolved directory plus the fail-closed probe result to `body`
/// (spec §9.2 step 7).
///
/// Every mutating command runs through here, so the page always sees
/// `game-check` while the probe runs and `mutating` once the transaction
/// starts. Order matters: an unset or relative game directory is reported
/// before the running lock.
pub(super) fn run_mutation<R>(
    mut progress: impl FnMut(&str),
    game_dir: &str,
    body: impl FnOnce(&Path, bool) -> Result<R, SerializedError>,
) -> Result<R, SerializedError> {
    let game_dir = ensure_game_dir_configured(Path::new(game_dir), "state.game_dir_missing")?;
    progress(PROGRESS_GAME_CHECK);
    let game_running = detect_game_running()?;
    progress(PROGRESS_MUTATING);
    body(&game_dir, game_running)
}
