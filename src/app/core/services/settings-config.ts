import type {
    DirectoryErrorCode,
    InstallSource,
} from '../../shared/models/directory.models';
import { AppSettings, ApiEndpoint } from '../../shared/models/common.models';
import { DEFAULT_COLUMN_VISIBILITY } from '../../features/players/player-columns';
import { DEFAULT_SERVER_COLUMN_VISIBILITY } from '../../features/servers/server-columns';

/** Default number of transaction backup directories kept after a mutation. */
export const REXT_BACKUP_LIMIT_DEFAULT = 20;
/** Smallest backup retention limit the settings UI accepts. */
export const REXT_BACKUP_LIMIT_MIN = 5;
/** Largest backup retention limit the settings UI accepts. */
export const REXT_BACKUP_LIMIT_MAX = 500;

/**
 * Clamp a backup retention limit into the supported range.
 *
 * An empty or non-numeric input reaches this as `NaN` and falls back to the
 * default instead of being persisted; a numeric value outside the range is
 * clamped so the setting can never disable retention entirely.
 */
export function normalizeRextBackupLimit(limit: number): number {
    if (!Number.isFinite(limit)) {
        return REXT_BACKUP_LIMIT_DEFAULT;
    }
    return Math.min(
        REXT_BACKUP_LIMIT_MAX,
        Math.max(REXT_BACKUP_LIMIT_MIN, Math.round(limit)),
    );
}

/**
 * Normalize a stored REXT scan directory list.
 *
 * Non-strings and blanks are dropped, entries are trimmed, and exact
 * duplicates collapse keeping the first occurrence. Matching is exact because
 * the backend dedupes `PathBuf`s, which are case-sensitive: on such a
 * filesystem `C:/mods` and `C:/Mods` are two different directories and both
 * must stay scannable.
 */
export function normalizeRextWorkshopDirectories(value: unknown): string[] {
    if (!Array.isArray(value)) {
        return [];
    }
    const seen = new Set<string>();
    const directories: string[] = [];
    for (const entry of value) {
        if (typeof entry !== 'string') continue;
        const trimmed = entry.trim();
        if (trimmed === '') continue;
        if (seen.has(trimmed)) continue;
        seen.add(trimmed);
        directories.push(trimmed);
    }
    return directories;
}

/**
 * Default application settings
 */
export const DEFAULT_SETTINGS: AppSettings = {
    apiEndpoint: 'global',
    gameInstallDirectory: null,
    gameInstallDirectorySource: null,
    rextWorkshopDirectories: [],
    disabledWorkshopItems: [],
    workshopScanEnabled: true,
    rextBackupLimit: REXT_BACKUP_LIMIT_DEFAULT,
    steamLaunchBoolParams: {
        skip_nat_server_usage: false,
        debugmode: false,
        no_simulation: false,
        no_ai: false,
        metagame_debugmode: false,
        verbose: false,
        opengl: false,
        flip: false,
        big_water: false,
    },
    steamLaunchKeyValueParams: {},
    steamLaunchCustomTokens: [],
    serverPageSize: 100,
    playerPageSize: 100,
    enablePing: true,
    pingTimeout: 10000,
    cacheEnabled: true,
    favorites: [],
    playerColumnVisibility: DEFAULT_COLUMN_VISIBILITY,
    serverColumnVisibility: DEFAULT_SERVER_COLUMN_VISIBILITY,
    modInstallHistory: [],
    scanDirectories: [],
    selectedDirectoryId: null,
    modArchiveEnabled: false,
    modArchiveDirectory: null,
    modArchiveEntries: [],
};

/**
 * i18n message keys for game install directory validation error codes.
 */
export const DIRECTORY_ERROR_MESSAGE_KEYS: Record<DirectoryErrorCode, string> =
    {
        path_not_found: 'settings.errors.pathNotFound',
        not_a_directory: 'settings.errors.notADirectory',
        access_denied: 'settings.errors.accessDenied',
        missing_media_subdirectory: 'settings.errors.missingMediaSubdirectory',
        packages_not_found: 'settings.errors.packagesNotFound',
        duplicate_directory: 'settings.errors.duplicateDirectory',
    };

/**
 * i18n label keys for detected install sources.
 */
export const DETECT_SOURCE_LABEL_KEYS: Record<InstallSource, string> = {
    uninstall: 'settings.detect.source.uninstall',
    steamPath: 'settings.detect.source.steamPath',
    manifest: 'settings.detect.source.manifest',
    wellKnown: 'settings.detect.source.wellKnown',
    envFallback: 'settings.detect.source.envFallback',
};

/**
 * Default API endpoint (global) used when the configured key is unknown.
 */
export const DEFAULT_API_ENDPOINT: ApiEndpoint = {
    key: 'global',
    label: '全球',
    host: 'robin.kreedzt.com',
};

/**
 * Available API endpoints
 */
export const AVAILABLE_ENDPOINTS: ApiEndpoint[] = [
    { key: 'cn', label: '中国大陆', host: 'robin.kreedzt.cn' },
    DEFAULT_API_ENDPOINT,
];
