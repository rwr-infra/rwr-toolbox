use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::path::Path;

use crate::rext::manifest::{names_conflict, Manifest};
use crate::rext::state::{read_installed_view, InstalledPlugin, InstalledView, PluginStatus};

use super::error::{ConflictSource, InstallerError};
use super::preconditions::broken_detail;
use super::subplugin::disable_subplugin;

/// Collect the not-yet-enabled, installed and readable dependency chain of
/// `manifest` in dependency-first order, ending with the target.
///
/// The whole reachable graph is walked for cycle detection even when a node is
/// already enabled; only disabled nodes are added to the enable plan, but
/// every reachable node (including already-enabled intermediates) is returned
/// in the validation list so constraints on enabled nodes are checked too.
/// Missing or broken dependencies are skipped here and surface as structured
/// errors from [`check_dependencies_installed`] during prevalidation.
pub(super) fn build_enable_plan(
    view: &InstalledView,
    target: &InstalledPlugin,
    manifest: &Manifest,
) -> Result<(Vec<String>, Vec<String>), InstallerError> {
    let mut plan = Vec::new();
    let mut validated = vec![target.name.clone()];
    let mut visiting = vec![target.name.clone()];
    let mut visited = Vec::new();
    collect_enable_plan(
        view,
        manifest,
        &mut plan,
        &mut validated,
        &mut visiting,
        &mut visited,
    )?;
    plan.push(target.name.clone());
    Ok((plan, validated))
}

fn collect_enable_plan(
    view: &InstalledView,
    manifest: &Manifest,
    plan: &mut Vec<String>,
    validated: &mut Vec<String>,
    visiting: &mut Vec<String>,
    visited: &mut Vec<String>,
) -> Result<(), InstallerError> {
    for (dependency, _) in &manifest.dependencies {
        if let Some(index) = visiting
            .iter()
            .position(|known| names_conflict(known, dependency))
        {
            return Err(InstallerError::DependencyCycle {
                plugins: visiting[index..].to_vec(),
            });
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            continue;
        };
        if dependency_plugin.status == PluginStatus::Broken {
            continue;
        }
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            continue;
        };
        if visited
            .iter()
            .any(|known| names_conflict(known, &dependency_plugin.name))
        {
            continue;
        }
        let already_enabled = view
            .enabled
            .iter()
            .any(|enabled| names_conflict(enabled, &dependency_plugin.name));
        visiting.push(dependency_plugin.name.clone());
        collect_enable_plan(
            view,
            dependency_manifest,
            plan,
            validated,
            visiting,
            visited,
        )?;
        visiting.pop();
        visited.push(dependency_plugin.name.clone());
        validated.push(dependency_plugin.name.clone());
        if !already_enabled {
            plan.push(dependency_plugin.name.clone());
        }
    }
    Ok(())
}

pub(super) fn check_dependencies_installed(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    for (dependency, range) in &manifest.dependencies {
        if names_conflict(dependency, &manifest.name) {
            return Err(InstallerError::DependencyCycle {
                plugins: vec![manifest.name.clone()],
            });
        }
        let Some(dependency_plugin) = view.plugin(dependency) else {
            return Err(InstallerError::DependencyMissing {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
            });
        };
        let Some(dependency_manifest) = dependency_plugin.manifest.as_ref() else {
            return Err(InstallerError::DependencyUnreadable {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                detail: broken_detail(dependency_plugin),
            });
        };
        if dependency_plugin.status == PluginStatus::Broken {
            return Err(InstallerError::DependencyUnreadable {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                detail: broken_detail(dependency_plugin),
            });
        }
        if !range.matches(dependency_manifest.version) {
            return Err(InstallerError::DependencyVersionUnsatisfied {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
                required: range.to_string(),
                installed: dependency_manifest.version,
            });
        }
    }
    Ok(())
}

pub(super) fn check_dependencies_enabled(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    check_dependencies_installed(manifest, view)?;
    for (dependency, _) in &manifest.dependencies {
        if !view
            .enabled
            .iter()
            .any(|enabled| names_conflict(enabled, dependency))
        {
            return Err(InstallerError::DependencyNotEnabled {
                plugin: manifest.name.clone(),
                dependency: dependency.clone(),
            });
        }
    }
    Ok(())
}

/// Reject an install / reinstall that would break an installed reverse
/// dependency's version range (spec §9.8 step 4 / §9.11 step 4).
pub(super) fn check_dependent_ranges(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    for plugin in &view.plugins {
        if names_conflict(&plugin.name, &manifest.name) {
            continue;
        }
        let Some(dependent_manifest) = plugin.manifest.as_ref() else {
            continue;
        };
        for (dependency, range) in &dependent_manifest.dependencies {
            if names_conflict(dependency, &manifest.name) && !range.matches(manifest.version) {
                return Err(InstallerError::DependentVersionUnsatisfied {
                    plugin: manifest.name.clone(),
                    dependent: plugin.name.clone(),
                    required: range.to_string(),
                    version: manifest.version,
                });
            }
        }
    }
    Ok(())
}

pub(super) fn check_conflicts(
    manifest: &Manifest,
    view: &InstalledView,
) -> Result<(), InstallerError> {
    for conflict in &manifest.conflicts {
        if names_conflict(&conflict.name, &manifest.name) {
            continue;
        }
        let Some(other) = view.plugin(&conflict.name) else {
            continue;
        };
        let Some(other_manifest) = other.manifest.as_ref() else {
            continue;
        };
        if conflict.version.matches(other_manifest.version) {
            return Err(InstallerError::Conflict {
                plugin: manifest.name.clone(),
                conflicting: other.name.clone(),
                source: ConflictSource::PackageDeclares,
                range: conflict.version.to_string(),
            });
        }
    }
    for other in &view.plugins {
        if names_conflict(&other.name, &manifest.name) {
            continue;
        }
        let Some(other_manifest) = other.manifest.as_ref() else {
            continue;
        };
        for conflict in &other_manifest.conflicts {
            if names_conflict(&conflict.name, &manifest.name)
                && conflict.version.matches(manifest.version)
            {
                return Err(InstallerError::Conflict {
                    plugin: manifest.name.clone(),
                    conflicting: other.name.clone(),
                    source: ConflictSource::InstalledDeclares,
                    range: conflict.version.to_string(),
                });
            }
        }
    }
    Ok(())
}

/// Stable topological order of the enabled list plus the new plugin.
///
/// Dependencies are placed before their dependents; unrelated entries keep the
/// user's current relative order and the new plugin starts at the end
/// (spec §9.9 step 5).
pub(super) fn compute_enable_order(
    view: &InstalledView,
    plugin: &InstalledPlugin,
    manifest: &Manifest,
) -> Result<Vec<String>, InstallerError> {
    let mut names = view.enabled.clone();
    names.push(plugin.name.clone());
    let mut dependency_edges: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
    for (index, name) in names.iter().enumerate() {
        let dependencies = if index + 1 == names.len() {
            &manifest.dependencies
        } else {
            match view
                .plugin(name)
                .and_then(|installed| installed.manifest.as_ref())
            {
                Some(installed_manifest) => &installed_manifest.dependencies,
                None => continue,
            }
        };
        for (dependency, _) in dependencies {
            if let Some(dependency_index) = names
                .iter()
                .position(|candidate| names_conflict(candidate, dependency))
            {
                if dependency_index != index {
                    dependency_edges[index].push(dependency_index);
                }
            }
        }
    }

    let mut indegree = vec![0usize; names.len()];
    let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); names.len()];
    for (index, edges) in dependency_edges.iter().enumerate() {
        indegree[index] = edges.len();
        for &dependency in edges {
            dependents[dependency].push(index);
        }
    }
    let mut ready: BinaryHeap<Reverse<usize>> = (0..names.len())
        .filter(|&index| indegree[index] == 0)
        .map(Reverse)
        .collect();
    let mut order = Vec::with_capacity(names.len());
    while let Some(Reverse(index)) = ready.pop() {
        order.push(names[index].clone());
        for &dependent in &dependents[index] {
            indegree[dependent] -= 1;
            if indegree[dependent] == 0 {
                ready.push(Reverse(dependent));
            }
        }
    }
    if order.len() != names.len() {
        let cycle: Vec<String> = names
            .iter()
            .enumerate()
            .filter(|(index, _)| indegree[*index] > 0)
            .map(|(_, name)| name.clone())
            .collect();
        return Err(InstallerError::DependencyCycle { plugins: cycle });
    }
    Ok(order)
}

/// Whether the enabled plugin `candidate` declares a dependency on `name`.
///
/// An enabled plugin whose manifest cannot be read has unknown dependency
/// edges; it is treated as a dependent so a cascade never leaves a dangling
/// enabled entry behind.
fn enabled_depends_on(view: &InstalledView, candidate: &str, name: &str) -> bool {
    let Some(plugin) = view.plugin(candidate) else {
        return false;
    };
    let Some(manifest) = plugin.manifest.as_ref() else {
        return true;
    };
    manifest
        .dependencies
        .iter()
        .any(|(dependency, _)| names_conflict(dependency, name))
}

pub(super) fn direct_enabled_dependents(view: &InstalledView, name: &str) -> Vec<String> {
    view.enabled
        .iter()
        .filter(|enabled| !names_conflict(enabled, name))
        .filter(|enabled| enabled_depends_on(view, enabled, name))
        .cloned()
        .collect()
}

/// Reverse dependency closure below `root`, including `root` itself.
pub(super) fn dependency_closure_for_disable(view: &InstalledView, root: &str) -> Vec<String> {
    let mut removed: Vec<String> = vec![root.to_string()];
    loop {
        let mut added = Vec::new();
        for enabled in &view.enabled {
            if removed
                .iter()
                .any(|removed_name| names_conflict(removed_name, enabled))
            {
                continue;
            }
            if removed
                .iter()
                .any(|removed_name| enabled_depends_on(view, enabled, removed_name))
            {
                added.push(enabled.clone());
            }
        }
        if added.is_empty() {
            return removed;
        }
        removed.extend(added);
    }
}

/// Removal order of a reverse dependency closure: farthest dependents first,
/// `root` last.
///
/// Post-order depth-first walk over the "is required by" edges of `closure`,
/// so every dependent is listed before the plugin it depends on.
pub(super) fn reverse_dependency_closure_order(
    view: &InstalledView,
    root: &str,
    closure: &[String],
) -> Vec<String> {
    fn visit(
        view: &InstalledView,
        name: &str,
        closure: &[String],
        stack: &mut Vec<String>,
        order: &mut Vec<String>,
    ) {
        if order
            .iter()
            .chain(stack.iter())
            .any(|known| names_conflict(known, name))
        {
            return;
        }
        stack.push(name.to_string());
        for candidate in closure {
            if names_conflict(candidate, name) {
                continue;
            }
            if enabled_depends_on(view, candidate, name) {
                visit(view, candidate, closure, stack, order);
            }
        }
        stack.pop();
        order.push(name.to_string());
    }

    let mut stack = Vec::new();
    let mut order = Vec::new();
    visit(view, root, closure, &mut stack, &mut order);
    order
}

/// Disable every enabled sub-plugin, dependents before their dependencies.
///
/// `plugins.yaml` ends up empty; a dependency cycle among the enabled plugins
/// is reported instead of looping forever.
pub(super) fn disable_all_enabled_plugins(game_dir: &Path) -> Result<(), InstallerError> {
    loop {
        let view = read_installed_view(game_dir)?;
        if view.enabled.is_empty() {
            return Ok(());
        }
        let mut progressed = false;
        for name in &view.enabled {
            match disable_subplugin(game_dir, name, false) {
                Ok(_) => progressed = true,
                Err(InstallerError::RequiredByEnabled { .. }) => {}
                Err(error) => return Err(error),
            }
        }
        if !progressed {
            return Err(InstallerError::DependencyCycle {
                plugins: view.enabled,
            });
        }
    }
}
