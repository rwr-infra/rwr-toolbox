import { Pipe, PipeTransform } from '@angular/core';
import { TranslocoService } from '@jsverse/transloco';
import {
    RextDescription,
    RextError,
    RextPluginView,
    RextScanView,
} from '../../shared/models/rext.models';

/**
 * Pick the best localized description text for `activeLang`.
 * Supports plain strings and locale maps (`zh-CN`, `en`, ...). Prefers exact
 * match, preferred regional variants, any other variant of the same base
 * language (e.g. `zh-TW` for `zh`, `en-AU` for `en`), then cross-language
 * fallback. Returns `null` when missing or blank.
 */
export function resolveRextDescription(
    description: RextDescription | null | undefined,
    activeLang: string,
): string | null {
    if (!description) return null;
    if (typeof description === 'string') {
        return description.trim() || null;
    }

    const entries = new Map<string, string>();
    for (const [locale, value] of Object.entries(description)) {
        if (typeof value !== 'string') continue;
        const trimmed = value.trim();
        if (!trimmed) continue;
        entries.set(locale.toLowerCase(), trimmed);
    }
    if (entries.size === 0) return null;

    const lang = activeLang.trim().toLowerCase();
    const baseLang = lang.split(/[-_]/)[0] || '';
    const preferred = lang.startsWith('zh')
        ? [lang, 'zh-cn', 'zh-hans', 'zh']
        : lang.startsWith('en')
          ? [lang, 'en', 'en-us', 'en-gb']
          : [lang, baseLang];

    for (const key of preferred) {
        if (!key) continue;
        const match = entries.get(key);
        if (match) return match;
    }

    // Prefer any other regional variant of the active base language before
    // falling back to a different language (e.g. `zh-TW` over `en`).
    if (baseLang) {
        const prefixHyphen = `${baseLang}-`;
        const prefixUnderscore = `${baseLang}_`;
        for (const [key, value] of entries) {
            if (
                key.startsWith(prefixHyphen) ||
                key.startsWith(prefixUnderscore)
            ) {
                return value;
            }
        }
    }

    const secondary = lang.startsWith('zh')
        ? ['en', 'en-us', 'en-gb']
        : ['zh-cn', 'zh-hans', 'zh'];
    for (const key of secondary) {
        const match = entries.get(key);
        if (match) return match;
    }

    return entries.values().next().value ?? null;
}

/** Pure pipe memoizing localized description lookup across CD passes. */
@Pipe({
    name: 'rextDescription',
    standalone: true,
    pure: true,
})
export class RextDescriptionPipe implements PipeTransform {
    transform(
        description: RextDescription | null | undefined,
        activeLang: string,
    ): string | null {
        return resolveRextDescription(description, activeLang);
    }
}

/** Whether a dotted translation key resolves to a string in `translations`. */
export function translationExists(
    translations: Record<string, unknown>,
    key: string,
): boolean {
    let node: unknown = translations;
    for (const part of key.split('.')) {
        if (typeof node !== 'object' || node === null) {
            return false;
        }
        node = (node as Record<string, unknown>)[part];
    }
    return typeof node === 'string';
}

/**
 * Localised headline for a backend error code, when one exists.
 *
 * Every backend code ships a `rext.errors.<code_with_underscores>` entry;
 * unknown codes (a JS failure, a newer backend) fall back to the raw
 * message so nothing is hidden.
 */
export function resolveErrorHeadline(
    error: RextError,
    translocoService: TranslocoService,
): string | null {
    const key = `rext.errors.${error.code.replace(/\./g, '_')}`;
    const translations = translocoService.getTranslation(
        translocoService.getActiveLang(),
    );
    return translationExists(translations, key) ? key : null;
}

/**
 * The concrete plugin/dependency names behind a dependency error.
 *
 * The i18n headline states the situation in the player's language; this
 * adds which plugin and which dependency, which the generic sentence
 * cannot express. Empty when the backend sent no names.
 */
export function resolveDependencyContext(
    error: RextError | null,
    translocoService: TranslocoService,
): string | null {
    const details = error?.details;
    if (!details) {
        return null;
    }
    const text = (key: string): string | null => {
        const value = details[key];
        return typeof value === 'string' && value !== '' ? value : null;
    };
    const plugin = text('plugin');
    const dependency = text('dependency');
    const required = text('required');
    const installed = text('installed');
    const dependent = text('dependent');

    if (plugin && dependency) {
        if (required && installed) {
            return translocoService.translate('rext.errors.detail_version', {
                plugin,
                dependency,
                required,
                installed,
            });
        }
        switch (error?.code) {
            case 'installer.dependency_missing':
                return translocoService.translate('rext.errors.detail_pair', {
                    plugin,
                    dependency,
                });
            case 'installer.dependency_unreadable':
                return translocoService.translate(
                    'rext.errors.detail_unreadable',
                    { plugin, dependency },
                );
            case 'installer.dependency_not_enabled':
                return translocoService.translate(
                    'rext.errors.detail_not_enabled',
                    { plugin, dependency },
                );
            default:
                // Unknown code: the headline already explains the
                // situation; do not claim the dependency is missing.
                return null;
        }
    }
    if (dependent && plugin && required) {
        return translocoService.translate('rext.errors.detail_dependent', {
            dependent,
            plugin,
            required,
        });
    }
    return null;
}

/** String entries of `details.dependents`, when the backend supplied them. */
export function dependentNames(error: RextError | null): string[] {
    const dependents = error?.details?.['dependents'];
    if (!Array.isArray(dependents)) {
        return [];
    }
    return dependents.filter(
        (name): name is string => typeof name === 'string',
    );
}

/** `{ dependent, dependency }` pairs of an order conflict. */
export function orderConflictPairs(
    error: RextError,
): { dependent: string; dependency: string }[] {
    const pairs = error.details?.['pairs'];
    if (!Array.isArray(pairs)) {
        return [];
    }
    return pairs.flatMap((pair) => {
        if (typeof pair !== 'object' || pair === null) {
            return [];
        }
        const { dependent, dependency } = pair as Record<string, unknown>;
        return typeof dependent === 'string' && typeof dependency === 'string'
            ? [{ dependent, dependency }]
            : [];
    });
}

/** i18n key of the plugin status badge. */
export function pluginBadgeKey(status: string): string {
    if (status === 'enabled') {
        return 'rext.plugins.badgeEnabled';
    }
    if (status === 'broken') {
        return 'rext.plugins.badgeBroken';
    }
    return 'rext.plugins.badgeInstalled';
}

/** Icon of the plugin status badge. */
export function pluginStatusIcon(status: string): string {
    if (status === 'enabled') {
        return 'check-circle';
    }
    if (status === 'broken') {
        return 'x-circle';
    }
    return 'circle-dot';
}

/** i18n key of the RExtCore status badge. */
export function coreStatusKey(status: string): string {
    if (status === 'active') {
        return 'rext.status.active';
    }
    if (status === 'disabled') {
        return 'rext.status.disabled';
    }
    if (status === 'broken') {
        return 'rext.status.broken';
    }
    return 'rext.status.installed';
}

/** Icon of the RExtCore status badge. */
export function coreStatusIcon(status: string): string {
    if (status === 'broken') {
        return 'x-circle';
    }
    if (status === 'disabled') {
        return 'circle-dot';
    }
    return 'check-circle';
}

/** Enabled plugins in `plugins.yaml` order, then the rest by name. */
export function sortPlugins(plugins: RextPluginView[]): RextPluginView[] {
    return [...plugins].sort((first, second) => {
        const firstOrder = first.order ?? Number.MAX_SAFE_INTEGER;
        const secondOrder = second.order ?? Number.MAX_SAFE_INTEGER;
        if (firstOrder !== secondOrder) {
            return firstOrder - secondOrder;
        }
        return first.name.localeCompare(second.name, undefined, {
            sensitivity: 'base',
        });
    });
}

/** Case-insensitive sort by `name` without mutating the source array. */
export function sortByName<T extends { name: string }>(items: T[]): T[] {
    return [...items].sort((first, second) =>
        first.name.localeCompare(second.name, undefined, {
            sensitivity: 'base',
        }),
    );
}

/** One serial operation produced by [`planRextInstallAll`]. */
export type RextInstallAllStep =
    | { kind: 'install-core'; name: string; path: string }
    | { kind: 'update-core'; name: string; path: string }
    | { kind: 'enable-core'; name: string }
    | { kind: 'install-plugin'; name: string; path: string }
    | { kind: 'enable-plugin'; name: string };

/** Pre-flight failure that prevents starting a one-click install. */
export type RextInstallAllPlanError =
    | { code: 'no-core' }
    | { code: 'core-broken' }
    | { code: 'missing-dep'; plugin: string; dependency: string }
    | { code: 'cycle'; names: string[] };

export interface RextInstallAllPlan {
    steps: RextInstallAllStep[];
    skippedIncompatible: string[];
    error: RextInstallAllPlanError | null;
}

/**
 * Plan a deterministic, dependency-ordered full REXT install from the current
 * scan view: RExtCore first (install/update/enable as needed), then compatible
 * Workshop sub-plugins topologically sorted via Kahn's algorithm with
 * case-insensitive matching and alphabetical tie-breaking.
 */
export function planRextInstallAll(scan: RextScanView): RextInstallAllPlan {
    const coreSteps: RextInstallAllStep[] = [];
    const skippedIncompatible: string[] = [];
    const corePkg = scan.available.find((pkg) => pkg.kind === 'core') ?? null;
    const core = scan.core;

    if (!core) {
        if (!corePkg) {
            return {
                steps: [],
                skippedIncompatible,
                error: { code: 'no-core' },
            };
        }
        coreSteps.push({
            kind: 'install-core',
            name: corePkg.name,
            path: corePkg.path,
        });
    } else if (core.status === 'broken') {
        if (!corePkg) {
            return {
                steps: [],
                skippedIncompatible,
                error: { code: 'core-broken' },
            };
        }
        coreSteps.push({
            kind: 'update-core',
            name: corePkg.name,
            path: corePkg.path,
        });
        coreSteps.push({
            kind: 'enable-core',
            name: core.name ?? corePkg.name,
        });
    } else if (core.status === 'disabled' || core.status === 'installed') {
        if (corePkg?.needsUpdate) {
            coreSteps.push({
                kind: 'update-core',
                name: corePkg.name,
                path: corePkg.path,
            });
        }
        coreSteps.push({
            kind: 'enable-core',
            name: core.name ?? corePkg?.name ?? 'RExtCore',
        });
    } else if (core.status === 'active' && corePkg?.needsUpdate) {
        coreSteps.push({
            kind: 'update-core',
            name: corePkg.name,
            path: corePkg.path,
        });
    }

    const coreWillChange = coreSteps.some(
        (step) => step.kind === 'install-core' || step.kind === 'update-core',
    );

    const installedByKey = new Map<string, RextPluginView>();
    for (const plugin of scan.plugins) {
        installedByKey.set(plugin.name.toLowerCase(), plugin);
    }

    interface Candidate {
        key: string;
        step: RextInstallAllStep;
        dependencies: string[];
    }
    const candidates = new Map<string, Candidate>();

    for (const pkg of scan.available) {
        if (pkg.kind !== 'plugin') {
            continue;
        }
        if (!coreWillChange && !pkg.compatible) {
            skippedIncompatible.push(pkg.name);
            continue;
        }
        const key = pkg.name.toLowerCase();
        const installed = installedByKey.get(key);
        if (!installed || pkg.needsUpdate) {
            candidates.set(key, {
                key,
                step: {
                    kind: 'install-plugin',
                    name: pkg.name,
                    path: pkg.path,
                },
                dependencies: pkg.dependencies ?? [],
            });
        } else if (
            installed.status !== 'enabled' &&
            installed.status !== 'broken'
        ) {
            candidates.set(key, {
                key,
                step: {
                    kind: 'enable-plugin',
                    name: installed.name,
                },
                dependencies: pkg.dependencies ?? [],
            });
        }
    }

    const indegree = new Map<string, number>();
    const dependents = new Map<string, string[]>();
    for (const key of candidates.keys()) {
        indegree.set(key, 0);
        dependents.set(key, []);
    }

    for (const candidate of candidates.values()) {
        const seenDeps = new Set<string>();
        for (const dep of candidate.dependencies) {
            const depKey = dep.toLowerCase();
            if (seenDeps.has(depKey)) {
                continue;
            }
            seenDeps.add(depKey);
            if (candidates.has(depKey)) {
                indegree.set(
                    candidate.key,
                    (indegree.get(candidate.key) ?? 0) + 1,
                );
                dependents.get(depKey)?.push(candidate.key);
                continue;
            }
            const installedDep = installedByKey.get(depKey);
            if (!installedDep || installedDep.status === 'broken') {
                return {
                    steps: [],
                    skippedIncompatible,
                    error: {
                        code: 'missing-dep',
                        plugin: candidate.step.name,
                        dependency: dep,
                    },
                };
            }
        }
    }

    const ready = [...candidates.keys()].filter(
        (key) => (indegree.get(key) ?? 0) === 0,
    );
    const compareKeys = (a: string, b: string) =>
        (candidates.get(a)?.step.name ?? a).localeCompare(
            candidates.get(b)?.step.name ?? b,
            undefined,
            { sensitivity: 'base' },
        );
    ready.sort(compareKeys);

    const orderedPluginSteps: RextInstallAllStep[] = [];
    while (ready.length > 0) {
        const nextKey = ready.shift()!;
        const candidate = candidates.get(nextKey);
        if (candidate) {
            orderedPluginSteps.push(candidate.step);
        }
        for (const dependentKey of dependents.get(nextKey) ?? []) {
            const updated = (indegree.get(dependentKey) ?? 0) - 1;
            indegree.set(dependentKey, updated);
            if (updated === 0) {
                ready.push(dependentKey);
                ready.sort(compareKeys);
            }
        }
    }

    if (orderedPluginSteps.length !== candidates.size) {
        const remaining = [...candidates.entries()]
            .filter(([key]) => (indegree.get(key) ?? 0) > 0)
            .map(([, candidate]) => candidate.step.name)
            .sort((a, b) =>
                a.localeCompare(b, undefined, { sensitivity: 'base' }),
            );
        return {
            steps: [],
            skippedIncompatible,
            error: {
                code: 'cycle',
                names: remaining,
            },
        };
    }

    return {
        steps: [...coreSteps, ...orderedPluginSteps],
        skippedIncompatible,
        error: null,
    };
}
