import { Injectable, effect, signal, computed, inject } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { Store } from '@tauri-apps/plugin-store';
import {
    ScanDirectory,
    DirectoryStatus,
    ValidationResult,
    ScanProgress,
    ScanState,
    DirectoryErrorCode,
    WorkshopMediaSource,
} from '../../../shared/models/directory.models';
import { SettingsService } from '../../../core/services/settings.service';
import {
    extractWorkshopItemId,
    normalizePathKey,
} from '../../data/shared/package-filter.utils';
import { WeaponService } from '../../data/weapons/services/weapon.service';
import { ItemService } from '../../data/items/services/item.service';

const SCAN_DIRECTORIES_KEY = 'scan_directories';

/**
 * Default scan directories (empty for multi-directory support)
 */
const DEFAULT_SCAN_DIRECTORIES: ScanDirectory[] = [];

/**
 * Directory management service for multi-directory scanning support.
 * Feature: 001-multi-directory-support
 *
 * Manages user-configured scan directories with validation and progress tracking.
 * Uses Angular v20 Signals pattern for reactive state management.
 */
@Injectable({
    providedIn: 'root',
})
export class DirectoryService {
    private settingsService: SettingsService = inject(SettingsService);
    private weaponService = inject(WeaponService);
    private itemService = inject(ItemService);
    private store: Store | null = null;
    private initPromise: Promise<void> | null = null;

    // T016: Private writable signals
    private directoriesState = signal<ScanDirectory[]>(
        DEFAULT_SCAN_DIRECTORIES,
    );
    private validatingState = signal<Record<string, boolean>>({});
    private scanProgressState = signal<ScanProgress>({
        total: 0,
        completed: 0,
        currentPath: null,
        state: 'idle',
        errors: {},
    });
    private loadingState = signal<boolean>(false);
    private errorState = signal<string | null>(null);
    private initializedState = signal<boolean>(false);
    private workshopSourcesState = signal<WorkshopMediaSource[]>([]);
    private workshopLoadingState = signal<boolean>(false);
    private workshopErrorState = signal<string | null>(null);
    private workshopDiscoverGen = 0;
    private lastDiscoveryKey: string | null = null;
    private scanInFlight = false;

    // T017: Public readonly signals
    readonly directoriesSig = this.directoriesState.asReadonly();
    readonly validatingSig = this.validatingState.asReadonly();
    readonly scanProgressSig = this.scanProgressState.asReadonly();
    readonly loadingSig = this.loadingState.asReadonly();
    readonly errorSig = this.errorState.asReadonly();
    readonly initializedSig = this.initializedState.asReadonly();
    readonly workshopSourcesSig = this.workshopSourcesState.asReadonly();
    readonly workshopLoadingSig = this.workshopLoadingState.asReadonly();
    readonly workshopErrorSig = this.workshopErrorState.asReadonly();

    readonly workshopSummarySig = computed(() => {
        const sources = this.workshopSourcesState();
        return sources.reduce(
            (acc, s) => ({
                itemCount: acc.itemCount + 1,
                packageCount: acc.packageCount + s.packages.length,
                weaponCount: acc.weaponCount + s.weaponCount,
                gameItemCount: acc.gameItemCount + s.itemCount,
                mapCount: acc.mapCount + s.mapCount,
                fileCount: acc.fileCount + s.fileCount,
                sizeBytes: acc.sizeBytes + s.sizeBytes,
            }),
            {
                itemCount: 0,
                packageCount: 0,
                weaponCount: 0,
                gameItemCount: 0,
                mapCount: 0,
                fileCount: 0,
                sizeBytes: 0,
            },
        );
    });

    constructor() {
        // Kick off initialization on first injection so pages like Weapons/Items work even
        // if the user never visits Settings (where directories were previously loaded).
        this.ensureInitialized().catch((e) =>
            console.error('[DirectoryService] Initialization failed:', e),
        );

        // Centrally invalidate Workshop discovery and loaded weapon/item caches
        // whenever gameInstallDirectory, workshopScanEnabled, or disabledWorkshopItems changes.
        effect(() => {
            const gameDir = this.settingsService.getGameInstallDirectory() || '';
            const enabled = this.settingsService.settings().workshopScanEnabled;
            const disabled =
                this.settingsService.settings().disabledWorkshopItems ?? [];
            const key = `${normalizePathKey(gameDir)}|${enabled ? 1 : 0}|${[...disabled].sort().join(',')}`;

            if (!this.initializedState()) {
                return;
            }
            if (this.lastDiscoveryKey === null) {
                this.lastDiscoveryKey = key;
                return;
            }
            if (key === this.lastDiscoveryKey) {
                return;
            }
            this.lastDiscoveryKey = key;
            // Cancel in-flight batches and clear stale records so /data re-scans cleanly.
            this.weaponService.clearWeapons();
            this.itemService.clearItems();
            void this.refreshWorkshopSources();
        });
    }

    /**
     * Ensure initialization runs at most once.
     * Safe to call from any component that depends on directories being loaded.
     */
    ensureInitialized(): Promise<void> {
        if (this.initializedState()) {
            return Promise.resolve();
        }
        if (!this.initPromise) {
            this.initPromise = this.initialize();
        }
        return this.initPromise;
    }

    /**
     * T004: Computed signal: Get selected directory object from SettingsService
     */
    readonly selectedDirectorySig = computed(() => {
        const selectedId = this.settingsService.settings().selectedDirectoryId;
        if (!selectedId) return null;
        return this.directoriesState().find((d) => d.id === selectedId) || null;
    });

    /**
     * Computed signal: Is any directory currently being validated?
     */
    readonly isAnyValidatingSig = computed(() => {
        const validating = this.validatingState();
        return Object.values(validating).some((v) => v);
    });

    /**
     * T057: Computed signal: Validation progress percentage (0-100)
     */
    readonly validationProgressSig = computed(() => {
        const validating = this.validatingState();
        const activeCount = Object.values(validating).filter((v) => v).length;
        if (activeCount === 0) return 0;

        const totalToValidate = Object.keys(validating).length;
        return ((totalToValidate - activeCount) / totalToValidate) * 100;
    });

    /**
     * Computed signal: Get all active directories (for reactive access)
     * Filters by active state only, regardless of validation status
     */
    readonly activeDirectoriesSig = computed(() => {
        return this.directoriesState().filter((d) => d.active ?? true);
    });

    /**
     * Computed signal: Count of valid directories (reactive)
     * Used by components to detect when directories become available for scanning
     */
    readonly validDirectoryCountSig = computed(() => {
        return this.directoriesState().filter(
            (d) => d.status === 'valid' && (d.active ?? true),
        ).length;
    });

    /**
     * T026: Initialize service by loading scanDirectories from plugin-store
     */
    async initialize(): Promise<void> {
        try {
            // Load from plugin-store first (persisted settings)
            await this.loadDirectories();

            // Check if we have any directories configured (status will be 'pending' until revalidated)
            const hasAnyDirectories = this.directoriesState().length > 0;

            // T065: Initial revalidation of all directories to detect external changes
            // Must be awaited so we don't attempt an auto-scan while directories are still "pending".
            await this.revalidateAll();

            // Snapshot settings key before discovery so concurrent settings edits
            // after initialization still trigger a fresh invalidation pass.
            const gameDir = this.settingsService.getGameInstallDirectory() || '';
            const enabled = this.settingsService.settings().workshopScanEnabled;
            const disabled =
                this.settingsService.settings().disabledWorkshopItems ?? [];
            this.lastDiscoveryKey = `${normalizePathKey(gameDir)}|${enabled ? 1 : 0}|${[...disabled].sort().join(',')}`;

            // Auto-discover Steam Workshop media packages (respects workshopScanEnabled & disabledWorkshopItems).
            await this.refreshWorkshopSources();

            // Auto-scan if we have any valid manual directories (reusing the startup discovery result).
            if (hasAnyDirectories && this.getValidDirectories().length > 0) {
                // Reserve scanProgressState synchronously inside scanAllDirectories before marking initialized.
                this.scanAllDirectories({ skipWorkshopRefresh: true }).catch(
                    (e) => console.error('Auto-scan failed on startup:', e),
                );
            }
        } finally {
            // Mark service as initialized regardless of errors
            this.initializedState.set(true);
        }
    }

    /**
     * Discover unpacked Steam Workshop `media/packages/*` sources and refresh their resource counts.
     * Clears the list when Workshop scanning is disabled or no game directory is configured.
     * Preserves `workshopErrorSig` on failure instead of conflating failure with an empty result.
     */
    async refreshWorkshopSources(): Promise<WorkshopMediaSource[]> {
        const gen = ++this.workshopDiscoverGen;
        const gameDir = this.settingsService.getGameInstallDirectory();
        const workshopEnabled =
            this.settingsService.settings().workshopScanEnabled;

        if (!gameDir || !workshopEnabled) {
            this.workshopSourcesState.set([]);
            this.workshopErrorState.set(null);
            this.workshopLoadingState.set(false);
            return [];
        }

        const disabledItems =
            this.settingsService.settings().disabledWorkshopItems ?? [];
        this.workshopLoadingState.set(true);
        this.workshopErrorState.set(null);

        try {
            const sources = await invoke<WorkshopMediaSource[]>(
                'discover_workshop_media',
                {
                    gameDir,
                    disabledItems,
                },
            );
            if (gen !== this.workshopDiscoverGen) {
                return this.workshopSourcesState();
            }
            const next = Array.isArray(sources) ? sources : [];
            this.workshopSourcesState.set(next);
            this.workshopErrorState.set(null);
            return next;
        } catch (e) {
            if (gen === this.workshopDiscoverGen) {
                console.warn(
                    '[DirectoryService] Workshop media discovery failed:',
                    e,
                );
                this.workshopErrorState.set(
                    e instanceof Error ? e.message : String(e),
                );
                this.workshopSourcesState.set([]);
            }
            return [];
        } finally {
            if (gen === this.workshopDiscoverGen) {
                this.workshopLoadingState.set(false);
            }
        }
    }

    /**
     * Revalidate all directories
     */
    async revalidateAll(): Promise<void> {
        const directories = this.directoriesState();
        await Promise.all(
            directories.map((dir) =>
                this.revalidateDirectory(dir.id).catch((e) => {
                    console.error(`Failed to revalidate ${dir.path}:`, e);
                }),
            ),
        );
    }

    /**
     * T018: Add a new directory with validation
     * @param path Directory path to add
     */
    async addDirectory(path: string): Promise<void> {
        // Check for duplicate directory
        if (this.hasPath(path)) {
            const errorMsg = this.getErrorMessage('duplicate_directory');
            this.errorState.set(errorMsg);
            throw new Error(errorMsg);
        }

        this.loadingState.set(true);
        this.errorState.set(null);

        try {
            // Validate directory
            const result = await this.validateDirectory(path);

            if (!result.valid) {
                const errorMsg = result.message;
                this.errorState.set(errorMsg);
                throw new Error(errorMsg);
            }

            // Create new ScanDirectory entry
            const newDirectory: ScanDirectory = {
                id: this.generateId(),
                path,
                status: 'valid',
                displayName: this.extractDisplayName(path),
                addedAt: Date.now(),
                lastScannedAt: 0,
                itemCount: 0,
                weaponCount: 0,
                active: true, // Default to active for new directories
                packageCount: result.packageCount,
            };

            // Update state
            const updated = [...this.directoriesState(), newDirectory];
            this.directoriesState.set(updated);

            // Persist to plugin-store
            await this.saveScanDirs(updated);
        } finally {
            this.loadingState.set(false);
        }
    }

    /**
     * T019: Remove a directory by ID
     * @param directoryId ID of directory to remove
     */
    async removeDirectory(directoryId: string): Promise<void> {
        const updated = this.directoriesState().filter(
            (d) => d.id !== directoryId,
        );
        this.directoriesState.set(updated);
        await this.saveScanDirs(updated);
    }

    /**
     * Toggle active state of a directory
     * @param directoryId ID of directory to toggle
     */
    async toggleActive(directoryId: string): Promise<void> {
        const updated = this.directoriesState().map((d) =>
            d.id === directoryId ? { ...d, active: !(d.active ?? true) } : d,
        );
        this.directoriesState.set(updated);
        await this.saveScanDirs(updated);
    }

    /**
     * T020: Validate a directory path using Tauri command
     * @param path Directory path to validate
     * @returns Validation result with error code and message
     */
    async validateDirectory(path: string): Promise<ValidationResult> {
        try {
            const result = await invoke<any>('validate_directory', { path });

            // Map Rust result to TypeScript ValidationResult
            const errorCode = (result.errorCode ||
                null) as DirectoryErrorCode | null;
            return {
                valid: result.valid,
                errorCode,
                message:
                    !result.valid && errorCode
                        ? this.getErrorMessage(errorCode)
                        : result.message,
                details: result.details || undefined,
                packageCount: result.packageCount,
            };
        } catch (e) {
            return {
                valid: false,
                errorCode: 'access_denied' as DirectoryErrorCode,
                message: String(e),
            };
        }
    }

    /**
     * T021: Revalidate an existing directory
     * @param directoryId ID of directory to revalidate
     */
    async revalidateDirectory(directoryId: string): Promise<void> {
        const dir = this.getDirectory(directoryId);
        if (!dir) {
            throw new Error(`Directory not found: ${directoryId}`);
        }

        this.validatingState.update((v) => ({ ...v, [directoryId]: true }));

        try {
            const result = await this.validateDirectory(dir.path);

            // Update directory status
            const updated = this.directoriesState().map((d) =>
                d.id === directoryId
                    ? {
                          ...d,
                          status: (result.valid
                              ? 'valid'
                              : 'invalid') as DirectoryStatus,
                          lastError: result.valid ? undefined : result,
                          packageCount: result.packageCount,
                      }
                    : d,
            );
            this.directoriesState.set(updated);

            if (!result.valid) {
                this.errorState.set(result.message);
            }

            // Persist to settings
            await this.settingsService.updateScanDirectories(updated);
        } finally {
            this.validatingState.update((v) => ({
                ...v,
                [directoryId]: false,
            }));
        }
    }

    /**
     * T022: Scan all configured directories in parallel and batch updates
     */
    async scanAllDirectories(options?: {
        skipWorkshopRefresh?: boolean;
    }): Promise<void> {
        if (this.scanInFlight) {
            return;
        }
        this.scanInFlight = true;

        // Reserve scanning state synchronously BEFORE awaiting discovery so
        // concurrent UI triggers and component effects do not overlap.
        this.scanProgressState.set({
            total: 0,
            completed: 0,
            currentPath: 'Scanning all directories...',
            state: 'scanning',
            errors: {},
        });

        try {
            if (!options?.skipWorkshopRefresh) {
                await this.refreshWorkshopSources();
            }
            const workshopErr = this.workshopErrorState();
            const paths = this.getCombinedScanRoots();
            if (paths.length === 0) {
                this.errorState.set('No valid directories to scan');
                this.scanProgressState.set({
                    total: 0,
                    completed: 0,
                    currentPath: null,
                    state: workshopErr ? 'partial' : 'idle',
                    errors: workshopErr ? { workshop: workshopErr } : {},
                });
                return;
            }

            this.scanProgressState.set({
                total: paths.length,
                completed: 0,
                currentPath: 'Scanning all directories...',
                state: 'scanning',
                errors: workshopErr ? { workshop: workshopErr } : {},
            });

            // Execute batch scans which handle parallel backend calls and single signal updates
            const [weapons, items] = await Promise.all([
                this.weaponService.batchScanWeapons(paths) as Promise<any[]>,
                this.itemService.batchScanItems(paths) as Promise<any[]>,
            ]);

            // Update manual directory metadata based on the loaded data
            const updated = this.directoriesState().map((d) => {
                const dirKey = normalizePathKey(d.path);
                const dirWeaponCount = weapons.filter(
                    (w: any) =>
                        normalizePathKey(w.sourceDirectory || '') === dirKey,
                ).length;
                const dirItemCount = items.filter(
                    (i: any) =>
                        normalizePathKey(i.sourceDirectory || '') === dirKey,
                ).length;

                return {
                    ...d,
                    lastScannedAt: Date.now(),
                    weaponCount: dirWeaponCount,
                    itemCount: dirItemCount,
                };
            });

            this.directoriesState.set(updated);
            await this.settingsService.updateScanDirectories(updated);

            this.scanProgressState.update((p) => ({
                ...p,
                state: workshopErr ? 'partial' : 'completed',
                completed: paths.length,
                currentPath: null,
            }));
        } catch (e) {
            console.error('[DirectoryService] Batch scan failed:', e);
            this.scanProgressState.update((p) => ({
                ...p,
                state: 'partial',
                currentPath: null,
            }));
        } finally {
            this.scanInFlight = false;
        }
    }

    /**
     * T023: Scan a single directory by ID
     * @param directoryId ID of directory to scan
     */
    async scanDirectory(directoryId: string): Promise<void> {
        const dir = this.getDirectory(directoryId);
        if (!dir) {
            throw new Error(`Directory not found: ${directoryId}`);
        }

        // Single directory scan (usually for refresh)
        // Note: This replaces results if append=false
        const weapons = await this.weaponService.scanWeapons(
            dir.path,
            dir.path,
        );
        const items = await this.itemService.scanItems(dir.path, dir.path);

        const updated = this.directoriesState().map((d) =>
            d.id === directoryId
                ? {
                      ...d,
                      lastScannedAt: Date.now(),
                      weaponCount: weapons.length,
                      itemCount: items.length,
                  }
                : d,
        );
        this.directoriesState.set(updated);
        await this.settingsService.updateScanDirectories(updated);
    }

    /**
     * T024: Cancel ongoing scan
     */
    cancelScan(): void {
        this.scanProgressState.update((p) => ({
            ...p,
            state: 'idle',
            currentPath: null,
        }));
    }

    /**
     * Query methods for directory information
     */
    getDirectory(directoryId: string): ScanDirectory | undefined {
        return this.directoriesState().find((d) => d.id === directoryId);
    }

    hasDirectory(directoryId: string): boolean {
        return this.directoriesState().some((d) => d.id === directoryId);
    }

    getValidDirectories(): ScanDirectory[] {
        return this.directoriesState().filter(
            (d) => d.status === 'valid' && (d.active ?? true),
        );
    }

    /**
     * Get all active directories (non-reactive access)
     * Filters by active state only, regardless of validation status
     */
    getActiveDirectories(): ScanDirectory[] {
        return this.directoriesState().filter((d) => d.active ?? true);
    }

    getTotalItemCount(): number {
        return this.directoriesState().reduce(
            (sum, d) => sum + (d.itemCount || 0),
            0,
        );
    }

    getTotalWeaponCount(): number {
        return this.directoriesState().reduce(
            (sum, d) => sum + (d.weaponCount || 0),
            0,
        );
    }

    /**
     * Load scan directories from Tauri plugin-store
     * Used for persistence across application sessions
     * Converts stored string[] paths to ScanDirectory[] objects
     */
    async loadDirectories(): Promise<void> {
        this.loadingState.set(true);
        try {
            if (!this.store) {
                this.store = await Store.load('settings.json');
            }
            const dirs = await this.store.get<string[]>(SCAN_DIRECTORIES_KEY);
            if (dirs) {
                const scanDirs: ScanDirectory[] = dirs.map((path) => ({
                    id: this.generateId(),
                    path,
                    status: 'pending',
                    displayName: this.extractDisplayName(path),
                    addedAt: Date.now(),
                    lastScannedAt: 0,
                    itemCount: 0,
                    weaponCount: 0,
                    active: true, // Default to active for existing directories
                }));
                this.directoriesState.set(scanDirs);
            } else {
                // No persisted settings found, use default (empty array)
                this.directoriesState.set(DEFAULT_SCAN_DIRECTORIES);
            }
        } catch (error) {
            console.error('Failed to load scan directories:', error);
            // Graceful fallback - use empty array on corrupted settings
            this.directoriesState.set(DEFAULT_SCAN_DIRECTORIES);
        } finally {
            this.loadingState.set(false);
        }
    }

    /**
     * Save scan directories to Tauri plugin-store
     * Used for persistence across application sessions
     * Extracts paths from ScanDirectory[] and saves to Tauri store
     */
    async saveScanDirs(directories: ScanDirectory[]): Promise<void> {
        try {
            if (!this.store) {
                this.store = await Store.load('settings.json');
            }
            const paths = directories.map((d) => d.path);
            await this.store.set(SCAN_DIRECTORIES_KEY, paths);
            await this.store.save();
            await this.settingsService.updateScanDirectories(directories);
        } catch (error) {
            console.error('Failed to save scan directories:', error);
            throw error;
        }
    }

    /**
     * Check if a path already exists in directories
     */
    private hasPath(path: string): boolean {
        return this.directoriesState().some((d) => d.path === path);
    }

    /**
     * Generate unique ID for new directory
     */
    private generateId(): string {
        return `dir_${Date.now()}_${Math.random().toString(36).substring(2, 11)}`;
    }

    /**
     * Extract display name from path
     */
    private extractDisplayName(path: string): string {
        const parts = path.split(/[/\\]/);
        return parts[parts.length - 1] || path;
    }

    /**
     * Get localized error message for error code
     */
    private getErrorMessage(errorCode: DirectoryErrorCode): string {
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

    /**
     * T004: Set the selected directory ID
     * @param directoryId Directory ID to select, or null to clear selection
     */
    async setSelectedDirectory(directoryId: string | null): Promise<void> {
        await this.settingsService.updateSettings({
            selectedDirectoryId: directoryId,
        });
    }

    /**
     * T004: Get the currently selected directory
     * @returns Selected ScanDirectory or null
     */
    getSelectedDirectory(): ScanDirectory | null {
        return this.selectedDirectorySig();
    }

    /**
     * T004: Get the first valid directory as a fallback
     * @returns First valid ScanDirectory or null
     */
    getFirstValidDirectory(): ScanDirectory | null {
        return this.getValidDirectories()[0] || null;
    }

    /**
     * Roots used by Data pages: game install directory + valid manual scan
     * directories + auto-detected Steam Workshop media item directories.
     */
    getCombinedScanRoots(): string[] {
        const roots: string[] = [];
        const seen = new Set<string>();
        const pushUnique = (path: string | null | undefined) => {
            if (!path) return;
            const key = normalizePathKey(path);
            if (!key || seen.has(key)) return;
            seen.add(key);
            roots.push(path);
        };

        pushUnique(this.settingsService.getGameInstallDirectory());

        // Include all valid/active manual scan directories.
        for (const dir of this.getValidDirectories()) {
            pushUnique(dir.path);
        }

        // Include auto-detected Steam Workshop media directories when enabled,
        // filtering currently disabled IDs immediately even before async refresh finishes.
        if (this.settingsService.settings().workshopScanEnabled) {
            const disabled = new Set(
                this.settingsService.settings().disabledWorkshopItems ?? [],
            );
            for (const source of this.workshopSourcesState()) {
                const itemId =
                    source.itemId || extractWorkshopItemId(source.path);
                if (itemId && disabled.has(itemId)) {
                    continue;
                }
                pushUnique(source.path);
            }
        }

        return roots;
    }
}
