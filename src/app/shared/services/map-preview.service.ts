import { Injectable, inject } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { SettingsService } from '../../core/services/settings.service';
import { DirectoryService } from '../../features/settings/services/directory.service';

export interface MapPreviewView {
    dataUrl: string;
    mapDir: string;
    fileName: string;
    packageName: string;
    sizeBytes: number;
}

export interface MapPreviewTarget {
    mapName: string;
    mapId: string;
}

/** Max cached map data URLs in memory (~1.5MB each typical). */
const MAX_CACHE_ENTRIES = 12;
/** Short TTL for negative cache entries so newly installed maps appear promptly. */
const MISS_TTL_MS = 30_000;

interface CacheEntry {
    value: MapPreviewView | null;
    expiresAt: number | null;
}

@Injectable({ providedIn: 'root' })
export class MapPreviewService {
    private settingsService = inject(SettingsService);
    private directoryService = inject(DirectoryService);
    private cache = new Map<string, CacheEntry>();
    private cacheGeneration = 0;

    getGameDir(): string | null {
        const raw =
            this.settingsService.getGameInstallDirectory()?.trim() ?? '';
        return raw.length > 0 ? raw : null;
    }

    private getExtraDirs(): string[] {
        return this.directoryService
            .directoriesSig()
            .filter((d) => (d.active ?? true) && d.path.trim().length > 0)
            .map((d) => d.path.trim());
    }

    private cacheKey(
        gameDir: string | null,
        extraDirs: string[],
        mapId: string,
        scanWorkshop: boolean,
    ): string {
        // Preserve mapId casing so case-sensitive filesystems never collide.
        return JSON.stringify([
            gameDir ?? '',
            extraDirs,
            mapId.trim(),
            scanWorkshop,
        ]);
    }

    /** Clear cached previews after installing/modifying mod packages. */
    invalidateCache(): void {
        this.cacheGeneration += 1;
        this.cache.clear();
    }

    /** Drop a single map preview entry (e.g. when decoding fails). */
    evictPreview(mapId: string): void {
        const key = this.cacheKey(
            this.getGameDir(),
            this.getExtraDirs(),
            mapId,
            this.settingsService.getWorkshopScanEnabled(),
        );
        this.cache.delete(key);
    }

    async loadPreview(mapId: string): Promise<MapPreviewView | null> {
        const gameDir = this.getGameDir();
        const extraDirs = this.getExtraDirs();
        const scanWorkshop = this.settingsService.getWorkshopScanEnabled();
        const key = this.cacheKey(gameDir, extraDirs, mapId, scanWorkshop);
        const existing = this.cache.get(key);
        if (existing) {
            if (
                existing.expiresAt === null ||
                existing.expiresAt > Date.now()
            ) {
                // Refresh LRU recency order.
                this.cache.delete(key);
                this.cache.set(key, existing);
                return existing.value;
            }
            this.cache.delete(key);
        }

        const generation = this.cacheGeneration;
        const result = await invoke<MapPreviewView | null>('get_map_preview', {
            gameDir,
            extraDirs,
            mapId,
            scanWorkshop,
        });

        // Do not repopulate cache if invalidated while this request was in flight.
        if (generation !== this.cacheGeneration) {
            return result;
        }
        this.cache.set(key, {
            value: result,
            expiresAt: result === null ? Date.now() + MISS_TTL_MS : null,
        });
        if (this.cache.size > MAX_CACHE_ENTRIES) {
            const oldestKey = this.cache.keys().next().value;
            if (oldestKey !== undefined) {
                this.cache.delete(oldestKey);
            }
        }
        return result;
    }

    async revealFolder(
        mapId: string,
        expectedMapDir?: string | null,
    ): Promise<void> {
        const gameDir = this.getGameDir();
        const extraDirs = this.getExtraDirs();
        const scanWorkshop = this.settingsService.getWorkshopScanEnabled();
        await invoke('reveal_map_folder', {
            gameDir,
            extraDirs,
            mapId,
            scanWorkshop,
            expectedMapDir: expectedMapDir ?? null,
        });
    }
}
