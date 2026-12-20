import type { AppSettings } from '../../shared/models/common.models';
import { isRecord } from '../../shared/utils/json.utils';
import {
    DEFAULT_SETTINGS,
    normalizeRextBackupLimit,
    normalizeRextWorkshopDirectories,
} from './settings-config';

/**
 * Minimal Tauri Store handle used by the settings service.
 */
export interface SettingsStore {
    get: (key: string) => Promise<unknown>;
    set: (key: string, value: unknown) => Promise<void>;
    save: () => Promise<void>;
}

/**
 * Load the stored settings record, preferring Tauri Store on desktop and
 * falling back to localStorage for web mode.
 */
export async function loadStoredSettings(
    store: SettingsStore | null,
    storageKey: string,
): Promise<Record<string, unknown> | null> {
    let stored: Record<string, unknown> | null = null;

    if (store) {
        try {
            const storedValue: unknown = await store.get(storageKey);
            stored = isRecord(storedValue) ? storedValue : null;
        } catch (error) {
            console.error('Failed to load settings from Tauri Store:', error);
        }
    }

    if (!stored) {
        try {
            const storedJson = localStorage.getItem(storageKey);
            const parsed: unknown = storedJson ? JSON.parse(storedJson) : null;
            stored = isRecord(parsed) ? parsed : null;
        } catch (error) {
            console.error('Failed to load settings from localStorage:', error);
        }
    }

    return stored;
}

/**
 * Apply legacy migrations to a stored settings record in place.
 */
export function migrateStoredSettings(
    stored: Record<string, unknown>,
): Record<string, unknown> {
    // T010: Legacy migration (pre-001-game-path-setup)
    // Previously we used a single `gamePath` which later got migrated into `scanDirectories`.
    // Keep this migration for backwards compatibility, but store it as `gameInstallDirectory`
    // (the dedicated base-game setting) instead of a scan directory.
    const legacyGamePath = stored['gamePath'];
    if (typeof legacyGamePath === 'string' && legacyGamePath.trim() !== '') {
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
        stored['modArchiveEnabled'] = DEFAULT_SETTINGS.modArchiveEnabled;
    }
    if (
        !stored['modArchiveDirectory'] &&
        stored['modArchiveDirectory'] !== null
    ) {
        stored['modArchiveDirectory'] = DEFAULT_SETTINGS.modArchiveDirectory;
    }
    if (!stored['modArchiveEntries']) {
        stored['modArchiveEntries'] = DEFAULT_SETTINGS.modArchiveEntries;
    }
    // Migrate the single REXT scan directory (pre-multi-directory
    // builds) into the list. The legacy key is unioned, not replaced:
    // a user who runs an older build again can leave both keys present,
    // and the directory configured there must survive the round trip.
    const legacyDirectory = stored['rextWorkshopDirectory'];
    const storedDirectories = stored['rextWorkshopDirectories'];
    stored['rextWorkshopDirectories'] = normalizeRextWorkshopDirectories([
        ...(typeof legacyDirectory === 'string' ? [legacyDirectory] : []),
        ...(Array.isArray(storedDirectories) ? storedDirectories : []),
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
        stored['workshopScanEnabled'] = DEFAULT_SETTINGS.workshopScanEnabled;
    }

    // settings stored before the key existed (or a non-number) fall
    // back to the default, and out-of-range values are clamped.
    const storedBackupLimit = stored['rextBackupLimit'];
    if (typeof storedBackupLimit !== 'number') {
        stored['rextBackupLimit'] = DEFAULT_SETTINGS.rextBackupLimit;
    } else {
        stored['rextBackupLimit'] = normalizeRextBackupLimit(storedBackupLimit);
    }

    return stored;
}

/**
 * Persist a migrated settings record, preferring Tauri Store on desktop and
 * falling back to localStorage for web mode.
 */
export async function persistMigratedSettings(
    store: SettingsStore | null,
    storageKey: string,
    stored: Record<string, unknown>,
): Promise<void> {
    if (store) {
        try {
            await store.set(storageKey, stored);
            await store.save();
        } catch (error) {
            console.error(
                'Failed to save migrated settings to Tauri Store:',
                error,
            );
        }
    } else {
        try {
            localStorage.setItem(storageKey, JSON.stringify(stored));
        } catch (error) {
            console.error(
                'Failed to save migrated settings to localStorage:',
                error,
            );
        }
    }
}

/**
 * Persist settings, preferring Tauri Store on desktop and falling back to
 * localStorage for web mode.
 */
export async function persistSettings(
    store: SettingsStore | null,
    storageKey: string,
    settings: AppSettings,
): Promise<void> {
    if (store) {
        try {
            await store.set(storageKey, settings);
            await store.save();
            return;
        } catch (error) {
            console.error('Failed to save settings to Tauri Store:', error);
        }
    }

    try {
        localStorage.setItem(storageKey, JSON.stringify(settings));
    } catch (error) {
        console.error('Failed to save settings to localStorage:', error);
    }
}
