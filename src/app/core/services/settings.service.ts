import { Injectable, signal, computed } from '@angular/core';
import type {
    DetectedInstall,
    DirectoryErrorCode,
    InstallSource,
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
import {
    AVAILABLE_ENDPOINTS,
    DEFAULT_API_ENDPOINT,
    DEFAULT_SETTINGS,
    DIRECTORY_ERROR_MESSAGE_KEYS,
    normalizeRextBackupLimit,
    normalizeRextWorkshopDirectories,
} from './settings-config';
import {
    loadStoredSettings,
    migrateStoredSettings,
    persistMigratedSettings,
    persistSettings,
    type SettingsStore,
} from './settings-storage';

export {
    REXT_BACKUP_LIMIT_DEFAULT,
    REXT_BACKUP_LIMIT_MIN,
    REXT_BACKUP_LIMIT_MAX,
    normalizeRextBackupLimit,
    normalizeRextWorkshopDirectories,
} from './settings-config';

/**
 * Settings service with Tauri Store persistence
 * Falls back to localStorage for web mode
 */
@Injectable({
    providedIn: 'root',
})
export class SettingsService {
    /** Upper bound on first-run auto-detection so startup never hangs. */
    private static readonly STARTUP_DETECT_TIMEOUT_MS = 1500;

    // Reactive settings using signals
    private settingsState = signal<AppSettings>(DEFAULT_SETTINGS);

    private getDirectoryErrorMessageKey(errorCode: DirectoryErrorCode): string {
        return (
            DIRECTORY_ERROR_MESSAGE_KEYS[errorCode] || 'settings.errors.unknown'
        );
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
    private storePromise: Promise<SettingsStore | null> | null = null;

    /** Serialized persistence queue to prevent store.set/save races */
    private writeChain: Promise<void> = Promise.resolve();

    private async getTauriStore(): Promise<SettingsStore | null> {
        if (this.storePromise) return this.storePromise;

        this.storePromise = (async () => {
            try {
                // Dynamic import to keep web builds working
                const mod = await import('@tauri-apps/plugin-store');
                // v2: Store constructor is private; use Store.load(...)
                const store = await mod.Store.load(this.TAURI_STORE_FILE);
                return store as unknown as SettingsStore;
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
        const stored = await loadStoredSettings(store, this.LOCAL_STORAGE_KEY);

        if (stored) {
            migrateStoredSettings(stored);
            this.settingsState.set({ ...DEFAULT_SETTINGS, ...stored });

            // Persist if we made migration changes.
            await persistMigratedSettings(
                store,
                this.LOCAL_STORAGE_KEY,
                stored,
            );
        }

        // Best-effort first-run auto-fill; never blocks startup on failure.
        await this.autoDetectGameInstallDirectory();
    }

    /**
     * Auto-fill the game install directory when it is unset and Steam
     * detection yields a valid candidate. Failures are swallowed so startup is
     * never blocked.
     */
    private async autoDetectGameInstallDirectory(): Promise<void> {
        if ((this.getGameInstallDirectory()?.trim() ?? '') !== '') {
            return;
        }

        try {
            let candidates: DetectedInstall[] = [];
            let timer = 0;
            try {
                candidates = await Promise.race([
                    this.detectGameInstallDirectories(),
                    new Promise<DetectedInstall[]>((resolve) => {
                        timer = window.setTimeout(
                            () => resolve([]),
                            SettingsService.STARTUP_DETECT_TIMEOUT_MS,
                        );
                    }),
                ]);
            } finally {
                window.clearTimeout(timer);
            }

            // Re-check after the await: the user may have selected a path
            // while detection was running.
            if ((this.getGameInstallDirectory()?.trim() ?? '') !== '') {
                return;
            }

            const candidate = candidates.find((item) => item.valid);
            if (!candidate) {
                return;
            }
            await this.setGameInstallDirectory(
                candidate.path,
                candidate.source,
            );
        } catch (e) {
            console.warn(
                '[SettingsService] autoDetectGameInstallDirectory failed:',
                e,
            );
        }
    }

    /**
     * Update settings
     * @param updates Partial settings to update
     */
    async updateSettings(updates: Partial<AppSettings>): Promise<void> {
        const newSettings = { ...this.settingsState(), ...updates };
        this.settingsState.set(newSettings);

        const persistTask = this.writeChain
            .catch(() => undefined)
            .then(async () => {
                const store = await this.getTauriStore();
                await persistSettings(
                    store,
                    this.LOCAL_STORAGE_KEY,
                    newSettings,
                );
            });
        this.writeChain = persistTask;
        await persistTask;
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

    getGameInstallDirectorySource(): InstallSource | null {
        return this.settingsState().gameInstallDirectorySource;
    }

    /**
     * Persist the game install directory and its detection source together.
     * Manual selection passes no source, clearing the recorded origin.
     */
    async setGameInstallDirectory(
        path: string | null,
        source: InstallSource | null = null,
    ): Promise<void> {
        await this.updateSettings({
            gameInstallDirectory: path,
            gameInstallDirectorySource: source,
        });
    }

    /**
     * Read-only Steam install detection. Returns an empty list on any error
     * (including web mode where Tauri invoke is unavailable).
     */
    async detectGameInstallDirectories(): Promise<DetectedInstall[]> {
        try {
            // Dynamic import keeps web builds working.
            const mod = await import('@tauri-apps/api/core');
            const raw =
                await mod.invoke<DetectedInstall[]>('detect_rwr_install');
            return Array.isArray(raw) ? raw : [];
        } catch (e) {
            console.warn(
                '[SettingsService] detectGameInstallDirectories failed:',
                e,
            );
            return [];
        }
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
