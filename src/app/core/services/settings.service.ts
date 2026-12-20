import { Injectable, signal, computed } from '@angular/core';
import type {
    DirectoryErrorCode,
    ValidationResult,
} from '../../shared/models/directory.models';
import {
    AppSettings,
    ApiEndpoint,
    FavoriteItem,
    ScanDirectory,
} from '../../shared/models/common.models';
import { DEFAULT_COLUMN_VISIBILITY } from '../../features/players/player-columns';
import { DEFAULT_SERVER_COLUMN_VISIBILITY } from '../../features/servers/server-columns';
import { isRecord } from '../../shared/utils/json.utils';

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
const DEFAULT_SETTINGS: AppSettings = {
    apiEndpoint: 'global',
    gameInstallDirectory: null,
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
 * Default API endpoint (global) used when the configured key is unknown.
 */
const DEFAULT_API_ENDPOINT: ApiEndpoint = {
    key: 'global',
    label: '全球',
    host: 'robin.kreedzt.com',
};

/**
 * Available API endpoints
 */
const AVAILABLE_ENDPOINTS: ApiEndpoint[] = [
    { key: 'cn', label: '中国大陆', host: 'robin.kreedzt.cn' },
    DEFAULT_API_ENDPOINT,
];

/**
 * Settings service with Tauri Store persistence
 * Falls back to localStorage for web mode
 */
@Injectable({
    providedIn: 'root',
})
export class SettingsService {
    // Reactive settings using signals
    private settingsState = signal<AppSettings>(DEFAULT_SETTINGS);

    private getDirectoryErrorMessageKey(errorCode: DirectoryErrorCode): string {
        const messages: Record<DirectoryErrorCode, string> = {
            path_not_found: 'settings.errors.pathNotFound',
            not_a_directory: 'settings.errors.notADirectory',
            access_denied: 'settings.errors.accessDenied',
            missing_media_subdirectory:
                'settings.errors.missingMediaSubdirectory',
            packages_not_found: 'settings.errors.packagesNotFound',
            duplicate_directory: 'settings.errors.duplicateDirectory',
        };

        return messages[errorCode] || 'settings.errors.unknown';
    }

    private gameDirValidationState = signal<ValidationResult | null>(null);

    /** Latest validation for game install directory */
    readonly gameInstallDirectoryValidation = computed(() =>
        this.gameDirValidationState(),
    );

    /** Current settings */
    readonly settings = computed(() => this.settingsState());

    /** Available endpoints */
    readonly endpoints = AVAILABLE_ENDPOINTS;

    /** Local storage key */
    private readonly LOCAL_STORAGE_KEY = 'app_settings';

    /** Tauri store filename (desktop) */
    private readonly TAURI_STORE_FILE = 'settings.json';

    /** Cached store instance promise */
    private storePromise: Promise<{
        get: (key: string) => Promise<any>;
        set: (key: string, value: any) => Promise<void>;
        save: () => Promise<void>;
    } | null> | null = null;

    private async getTauriStore(): Promise<{
        get: (key: string) => Promise<any>;
        set: (key: string, value: any) => Promise<void>;
        save: () => Promise<void>;
    } | null> {
        if (this.storePromise) return this.storePromise;

        this.storePromise = (async () => {
            try {
                // Dynamic import to keep web builds working
                const mod = await import('@tauri-apps/plugin-store');
                // v2: Store constructor is private; use Store.load(...)
                const store = await mod.Store.load(this.TAURI_STORE_FILE);
                return store as any;
            } catch {
                return null;
            }
        })();

        return this.storePromise;
    }

    /**
     * Initialize settings from storage
     */
    async initialize(): Promise<void> {
        // Desktop: prefer Tauri Store. Web: fallback to localStorage.
        const store = await this.getTauriStore();
        let stored: Record<string, unknown> | null = null;

        if (store) {
            try {
                const storedValue: unknown = await store.get(
                    this.LOCAL_STORAGE_KEY,
                );
                stored = isRecord(storedValue) ? storedValue : null;
            } catch (error) {
                console.error(
                    'Failed to load settings from Tauri Store:',
                    error,
                );
            }
        }

        if (!stored) {
            try {
                const storedJson = localStorage.getItem(this.LOCAL_STORAGE_KEY);
                const parsed: unknown = storedJson
                    ? JSON.parse(storedJson)
                    : null;
                stored = isRecord(parsed) ? parsed : null;
            } catch (error) {
                console.error(
                    'Failed to load settings from localStorage:',
                    error,
                );
            }
        }

        if (stored) {
            // T010: Legacy migration (pre-001-game-path-setup)
            // Previously we used a single `gamePath` which later got migrated into `scanDirectories`.
            // Keep this migration for backwards compatibility, but store it as `gameInstallDirectory`
            // (the dedicated base-game setting) instead of a scan directory.
            const legacyGamePath = stored['gamePath'];
            if (
                typeof legacyGamePath === 'string' &&
                legacyGamePath.trim() !== ''
            ) {
                stored['gameInstallDirectory'] = legacyGamePath.trim();
                delete stored['gamePath'];
            }

            // Keep new steam-launch settings backward compatible if missing.
            if (!stored['steamLaunchBoolParams']) {
                stored['steamLaunchBoolParams'] =
                    DEFAULT_SETTINGS.steamLaunchBoolParams;
            }
            if (!stored['steamLaunchKeyValueParams']) {
                stored['steamLaunchKeyValueParams'] =
                    DEFAULT_SETTINGS.steamLaunchKeyValueParams;
            }
            if (!stored['steamLaunchCustomTokens']) {
                stored['steamLaunchCustomTokens'] =
                    DEFAULT_SETTINGS.steamLaunchCustomTokens;
            }
            // Keep mod archive settings backward compatible if missing.
            if (typeof stored['modArchiveEnabled'] !== 'boolean') {
                stored['modArchiveEnabled'] =
                    DEFAULT_SETTINGS.modArchiveEnabled;
            }
            if (
                !stored['modArchiveDirectory'] &&
                stored['modArchiveDirectory'] !== null
            ) {
                stored['modArchiveDirectory'] =
                    DEFAULT_SETTINGS.modArchiveDirectory;
            }
            if (!stored['modArchiveEntries']) {
                stored['modArchiveEntries'] =
                    DEFAULT_SETTINGS.modArchiveEntries;
            }
            // Migrate the single REXT scan directory (pre-multi-directory
            // builds) into the list. The legacy key is unioned, not replaced:
            // a user who runs an older build again can leave both keys present,
            // and the directory configured there must survive the round trip.
            const legacyDirectory = stored['rextWorkshopDirectory'];
            const storedDirectories = stored['rextWorkshopDirectories'];
            stored['rextWorkshopDirectories'] =
                normalizeRextWorkshopDirectories([
                    ...(typeof legacyDirectory === 'string'
                        ? [legacyDirectory]
                        : []),
                    ...(Array.isArray(storedDirectories)
                        ? storedDirectories
                        : []),
                ]);
            delete stored['rextWorkshopDirectory'];

            // Workshop items are imported by default; the list only records the
            // ids a user removed, so a missing key or a non-array is an empty
            // list (every item visible) and junk entries are dropped.
            const storedDisabledItems = stored['disabledWorkshopItems'];
            stored['disabledWorkshopItems'] = Array.isArray(storedDisabledItems)
                ? storedDisabledItems
                      .filter(
                          (entry: unknown): entry is string =>
                              typeof entry === 'string' && entry.trim() !== '',
                      )
                      .map((entry: string) => entry.trim())
                : [...DEFAULT_SETTINGS.disabledWorkshopItems];

            // Keep the REXT transaction backup limit backward compatible:
            if (typeof stored['workshopScanEnabled'] !== 'boolean') {
                stored['workshopScanEnabled'] =
                    DEFAULT_SETTINGS.workshopScanEnabled;
            }

            // settings stored before the key existed (or a non-number) fall
            // back to the default, and out-of-range values are clamped.
            const storedBackupLimit = stored['rextBackupLimit'];
            if (typeof storedBackupLimit !== 'number') {
                stored['rextBackupLimit'] = DEFAULT_SETTINGS.rextBackupLimit;
            } else {
                stored['rextBackupLimit'] =
                    normalizeRextBackupLimit(storedBackupLimit);
            }

            this.settingsState.set({ ...DEFAULT_SETTINGS, ...stored });

            // Persist if we made migration changes.
            if (store) {
                try {
                    await store.set(this.LOCAL_STORAGE_KEY, stored);
                    await store.save();
                } catch (error) {
                    console.error(
                        'Failed to save migrated settings to Tauri Store:',
                        error,
                    );
                }
            } else {
                try {
                    localStorage.setItem(
                        this.LOCAL_STORAGE_KEY,
                        JSON.stringify(stored),
                    );
                } catch (error) {
                    console.error(
                        'Failed to save migrated settings to localStorage:',
                        error,
                    );
                }
            }
        }
    }

    /**
     * Update settings
     * @param updates Partial settings to update
     */
    async updateSettings(updates: Partial<AppSettings>): Promise<void> {
        const newSettings = { ...this.settingsState(), ...updates };
        this.settingsState.set(newSettings);

        const store = await this.getTauriStore();
        if (store) {
            try {
                await store.set(this.LOCAL_STORAGE_KEY, newSettings);
                await store.save();
                return;
            } catch (error) {
                console.error('Failed to save settings to Tauri Store:', error);
            }
        }

        try {
            localStorage.setItem(
                this.LOCAL_STORAGE_KEY,
                JSON.stringify(newSettings),
            );
        } catch (error) {
            console.error('Failed to save settings to localStorage:', error);
        }
    }

    /**
     * Get the current API endpoint host
     * @returns Host address
     */
    getEndpoint(): string {
        const endpointKey = this.settingsState().apiEndpoint;
        const endpoint = this.endpoints.find((e) => e.key === endpointKey);
        return endpoint?.host ?? DEFAULT_API_ENDPOINT.host;
    }

    /**
     * Get the current API endpoint
     * @returns Full endpoint object
     */
    getEndpointConfig(): ApiEndpoint {
        const endpointKey = this.settingsState().apiEndpoint;
        return (
            this.endpoints.find((e) => e.key === endpointKey) ??
            DEFAULT_API_ENDPOINT
        );
    }

    /**
     * Add a favorite item
     * @param item Favorite item to add
     */
    async addFavorite(item: FavoriteItem): Promise<void> {
        const currentFavorites = this.settingsState().favorites;
        const exists = currentFavorites.some(
            (f) => f.id === item.id && f.type === item.type,
        );

        if (!exists) {
            await this.updateSettings({
                favorites: [...currentFavorites, item],
            });
        }
    }

    /**
     * Remove a favorite item
     * @param id Item ID
     * @param type Item type ('server' or 'player')
     */
    async removeFavorite(id: string, type: 'server' | 'player'): Promise<void> {
        const currentFavorites = this.settingsState().favorites;
        await this.updateSettings({
            favorites: currentFavorites.filter(
                (f) => !(f.id === id && f.type === type),
            ),
        });
    }

    /**
     * Get favorite IDs by type
     * @param type Item type
     * @returns Array of favorite IDs
     */
    getFavorites(type: 'server' | 'player'): string[] {
        return this.settingsState()
            .favorites.filter((f) => f.type === type)
            .map((f) => f.id);
    }

    /**
     * Check if item is favorited
     * @param id Item ID
     * @param type Item type
     * @returns True if favorited
     */
    isFavorite(id: string, type: 'server' | 'player'): boolean {
        return this.settingsState().favorites.some(
            (f) => f.id === id && f.type === type,
        );
    }

    /**
     * Toggle favorite status
     * @param id Item ID
     * @param type Item type
     */
    async toggleFavorite(id: string, type: 'server' | 'player'): Promise<void> {
        if (this.isFavorite(id, type)) {
            await this.removeFavorite(id, type);
        } else {
            await this.addFavorite({
                id,
                type,
                addedAt: Date.now(),
            });
        }
    }

    /**
     * Reset settings to defaults
     */
    async resetToDefaults(): Promise<void> {
        this.settingsState.set(DEFAULT_SETTINGS);
        await this.updateSettings(DEFAULT_SETTINGS);
    }

    /**
     * Get player column visibility settings
     * @returns Column visibility record
     */
    getPlayerColumnVisibility(): Record<string, boolean> {
        return this.settingsState().playerColumnVisibility;
    }

    /**
     * Check if a specific player column is visible
     * @param key Column key
     * @returns True if visible
     */
    isPlayerColumnVisible(key: string): boolean {
        const visibility = this.settingsState()
            .playerColumnVisibility as unknown as Record<string, boolean>;
        return visibility[key] ?? false;
    }

    /**
     * Toggle visibility of a player column
     * @param key Column key
     */
    async togglePlayerColumn(key: string): Promise<void> {
        const current = this.settingsState()
            .playerColumnVisibility as unknown as Record<string, boolean>;
        const updated = {
            ...current,
            [key]: !current[key],
        };
        await this.updateSettings({ playerColumnVisibility: updated as any });
    }

    /**
     * Set player column visibility
     * @param visibility Complete visibility record
     */
    async setPlayerColumnVisibility(
        visibility: Record<string, boolean>,
    ): Promise<void> {
        await this.updateSettings({
            playerColumnVisibility: visibility as any,
        });
    }

    /**
     * Reset player column visibility to defaults
     */
    async resetPlayerColumnVisibility(): Promise<void> {
        await this.updateSettings({
            playerColumnVisibility: DEFAULT_COLUMN_VISIBILITY,
        });
    }

    /**
     * Get server column visibility settings
     * @returns Column visibility record
     */
    getServerColumnVisibility(): Record<string, boolean> {
        return this.settingsState().serverColumnVisibility;
    }

    /**
     * Check if a specific server column is visible
     * @param key Column key
     * @returns True if visible
     */
    isServerColumnVisible(key: string): boolean {
        const visibility = this.settingsState()
            .serverColumnVisibility as unknown as Record<string, boolean>;
        return visibility[key] ?? false;
    }

    /**
     * Toggle visibility of a server column
     * @param key Column key
     */
    async toggleServerColumn(key: string): Promise<void> {
        const current = this.settingsState()
            .serverColumnVisibility as unknown as Record<string, boolean>;
        const updated = {
            ...current,
            [key]: !current[key],
        };
        await this.updateSettings({ serverColumnVisibility: updated as any });
    }

    /**
     * Set server column visibility
     * @param visibility Complete visibility record
     */
    async setServerColumnVisibility(
        visibility: Record<string, boolean>,
    ): Promise<void> {
        await this.updateSettings({
            serverColumnVisibility: visibility as any,
        });
    }

    /**
     * Reset server column visibility to defaults
     */
    async resetServerColumnVisibility(): Promise<void> {
        await this.updateSettings({
            serverColumnVisibility: DEFAULT_SERVER_COLUMN_VISIBILITY,
        });
    }

    /**
     * Get scan directories for multi-directory support
     * @returns Array of configured scan directories
     */
    getScanDirectories(): ScanDirectory[] {
        return this.settingsState().scanDirectories;
    }

    /**
     * Update scan directories for multi-directory support
     * @param directories Updated array of scan directories
     */
    async updateScanDirectories(directories: ScanDirectory[]): Promise<void> {
        await this.updateSettings({ scanDirectories: directories });
    }

    getGameInstallDirectory(): string | null {
        return this.settingsState().gameInstallDirectory;
    }

    async setGameInstallDirectory(path: string | null): Promise<void> {
        await this.updateSettings({ gameInstallDirectory: path });
    }

    getRextWorkshopDirectories(): string[] {
        return this.settingsState().rextWorkshopDirectories;
    }

    /**
     * Replace the REXT scan directory list.
     *
     * Entries are trimmed and exact duplicates collapse, matching the backend
     * (`commands.rs` dedupes `PathBuf`s, which are case-sensitive): on a
     * case-sensitive filesystem `C:/mods` and `C:/Mods` are different
     * directories and both are kept.
     */
    async setRextWorkshopDirectories(paths: string[]): Promise<void> {
        await this.updateSettings({
            rextWorkshopDirectories: normalizeRextWorkshopDirectories(paths),
        });
    }

    getDisabledWorkshopItems(): string[] {
        return this.settingsState().disabledWorkshopItems;
    }

    /** Hide (`false`) or restore (`true`) one Workshop item id. */
    async setWorkshopItemEnabled(
        itemId: string,
        enabled: boolean,
    ): Promise<void> {
        const current = this.getDisabledWorkshopItems();
        const next = enabled
            ? current.filter((id) => id !== itemId)
            : current.includes(itemId)
              ? current
              : [...current, itemId];
        await this.updateSettings({ disabledWorkshopItems: next });
    }

    getWorkshopScanEnabled(): boolean {
        return this.settingsState().workshopScanEnabled;
    }

    async setWorkshopScanEnabled(enabled: boolean): Promise<void> {
        await this.updateSettings({ workshopScanEnabled: enabled });
    }

    getRextBackupLimit(): number {
        return this.settingsState().rextBackupLimit;
    }

    async setRextBackupLimit(limit: number): Promise<void> {
        await this.updateSettings({
            rextBackupLimit: normalizeRextBackupLimit(limit),
        });
    }

    /** Mod archive enabled signal */
    readonly modArchiveEnabledSig = computed(
        () => this.settingsState().modArchiveEnabled,
    );

    /** Mod archive directory signal */
    readonly modArchiveDirectorySig = computed(
        () => this.settingsState().modArchiveDirectory,
    );

    /** Mod archive entries signal */
    readonly modArchiveEntriesSig = computed(
        () => this.settingsState().modArchiveEntries,
    );

    async setModArchiveEnabled(enabled: boolean): Promise<void> {
        await this.updateSettings({ modArchiveEnabled: enabled });
    }

    async setModArchiveDirectory(path: string | null): Promise<void> {
        await this.updateSettings({ modArchiveDirectory: path });
    }

    async setModArchiveEntries(
        entries: import('../../shared/models/mod.models').ModArchiveEntry[],
    ): Promise<void> {
        await this.updateSettings({ modArchiveEntries: entries });
    }

    async validateGameInstallDirectory(
        path?: string | null,
    ): Promise<ValidationResult> {
        const value = (path ?? this.getGameInstallDirectory())?.trim() ?? '';
        if (!value) {
            const result: ValidationResult = {
                valid: false,
                errorCode: null,
                message: 'settings.errors.gamePathNotSet',
            };
            this.gameDirValidationState.set(result);
            return result;
        }

        try {
            // Dynamic import keeps web builds working.
            const mod = await import('@tauri-apps/api/core');
            const raw = await mod.invoke<any>(
                'validate_game_install_directory',
                {
                    path: value,
                },
            );

            const errorCode = (raw.errorCode ??
                null) as DirectoryErrorCode | null;
            const result: ValidationResult = {
                valid: raw.valid,
                errorCode,
                message: errorCode
                    ? this.getDirectoryErrorMessageKey(errorCode)
                    : 'settings.pathValid',
                details: raw.details ?? undefined,
                packageCount: raw.packageCount,
            };

            this.gameDirValidationState.set(result);
            return result;
        } catch (e) {
            console.error(
                '[SettingsService] validateGameInstallDirectory failed:',
                e,
            );

            const result: ValidationResult = {
                valid: false,
                errorCode: 'access_denied',
                message: 'settings.errors.accessDenied',
            };
            this.gameDirValidationState.set(result);
            return result;
        }
    }
}
