/**
 * Shared helpers for scoping weapons/items by their exact source package
 * (`sourceDirectory::packageName`), preventing cross-mod key collisions
 * when multiple Steam Workshop packages are loaded together.
 */

export interface PackageFilterOption {
    /** Unique key `${normalizedSourceDirectory}::${packageName}`. */
    key: string;
    /** Directory name under `media/packages/`. */
    packageName: string;
    /** Root path where this package was scanned from. */
    sourceDirectory: string;
    /** Total matching entries in this package. */
    count: number;
    /** True when scanned from the configured base game install directory. */
    isBaseGame: boolean;
    /** True when path matches a Steam Workshop `content/270150/<id>` directory. */
    isWorkshop: boolean;
    /** Steam Workshop item ID if `isWorkshop` is true. */
    workshopItemId: string | null;
    /** Short source label (e.g. "base", "#2513537759", or folder name). */
    sourceLabel: string;
}

interface PackageScopedRecord {
    id: string;
    key?: string;
    packageName: string;
    sourceDirectory: string;
}

const WINDOWS_PATH_PREFIX = /^(?:[a-zA-Z]:[\\/]|\\\\)/;
const WORKSHOP_ID_PATTERN =
    /[/\\]workshop[/\\]content[/\\]270150[/\\]([^/\\]+)(?:[/\\]|$)/i;

/**
 * Platform-aware path key normalization:
 * - Windows paths (drive letter or UNC): unify separators, strip trailing
 *   slashes, lowercase for case-insensitive matching.
 * - POSIX paths: preserve case and literal backslashes, strip trailing `/`.
 */
export function normalizePathKey(path: string): string {
    if (WINDOWS_PATH_PREFIX.test(path)) {
        return path.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
    }
    const stripped = path.replace(/\/+$/, '');
    return stripped.length === 0 && path.startsWith('/') ? '/' : stripped;
}

export function getPackageKey(
    sourceDirectory: string,
    packageName: string,
): string {
    return `${normalizePathKey(sourceDirectory)}::${packageName}`;
}

export function getPackageScopedEntityKey(record: PackageScopedRecord): string {
    const pkgKey = getPackageKey(
        record.sourceDirectory || '',
        record.packageName || '',
    );
    return `${pkgKey}::${record.key || record.id}`;
}

export function extractWorkshopItemId(path: string): string | null {
    const match = WORKSHOP_ID_PATTERN.exec(path);
    return match?.[1] ?? null;
}

function directoryBasename(path: string): string {
    const trimmed = WINDOWS_PATH_PREFIX.test(path)
        ? path.replace(/\\/g, '/').replace(/\/+$/, '')
        : path.replace(/\/+$/, '');
    const idx = trimmed.lastIndexOf('/');
    return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
}

export function buildPackageOptions(
    records: ReadonlyArray<PackageScopedRecord>,
    gameInstallDir: string | null | undefined,
): PackageFilterOption[] {
    const normalizedGameDir = gameInstallDir
        ? normalizePathKey(gameInstallDir)
        : '';
    const map = new Map<string, PackageFilterOption>();

    for (const record of records) {
        const sourceDir = record.sourceDirectory || '';
        const pkgName = record.packageName || 'unknown';
        const key = getPackageKey(sourceDir, pkgName);
        const existing = map.get(key);
        if (existing) {
            existing.count += 1;
            continue;
        }

        const isBaseGame =
            normalizedGameDir.length > 0 &&
            normalizePathKey(sourceDir) === normalizedGameDir;
        const workshopItemId = isBaseGame
            ? null
            : extractWorkshopItemId(sourceDir);
        const isWorkshop = workshopItemId !== null;
        const sourceLabel = isBaseGame
            ? 'base'
            : isWorkshop
              ? `#${workshopItemId}`
              : directoryBasename(sourceDir);

        map.set(key, {
            key,
            packageName: pkgName,
            sourceDirectory: sourceDir,
            count: 1,
            isBaseGame,
            isWorkshop,
            workshopItemId,
            sourceLabel,
        });
    }

    return Array.from(map.values()).sort((a, b) => {
        if (a.isBaseGame !== b.isBaseGame) {
            return a.isBaseGame ? -1 : 1;
        }
        const pkgCmp = a.packageName.localeCompare(b.packageName);
        if (pkgCmp !== 0) return pkgCmp;
        return a.sourceLabel.localeCompare(b.sourceLabel);
    });
}
