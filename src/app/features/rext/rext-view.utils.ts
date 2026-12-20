import { TranslocoService } from '@jsverse/transloco';
import { RextError, RextPluginView } from '../../shared/models/rext.models';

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
