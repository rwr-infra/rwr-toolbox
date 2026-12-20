import { Injectable } from '@angular/core';
import { isRecord } from '../../shared/utils/json.utils';

/**
 * Cache entry with metadata
 */
interface CacheEntry<T> {
    data: T;
    timestamp: number;
}

function isCacheEntry(value: unknown): value is CacheEntry<unknown> {
    if (!isRecord(value)) {
        return false;
    }
    return (
        'data' in value &&
        typeof value['timestamp'] === 'number' &&
        Number.isFinite(value['timestamp'])
    );
}

/**
 * Cache service with in-memory and localStorage persistence
 */
@Injectable({
    providedIn: 'root',
})
export class CacheService {
    private cache = new Map<string, CacheEntry<unknown>>();
    private readonly CACHE_PREFIX = 'cache_';

    /**
     * Set cache entry
     * @param key Cache key
     * @param value Value to cache
     */
    set<T>(key: string, value: T): void {
        const entry: CacheEntry<T> = {
            data: value,
            timestamp: Date.now(),
        };

        // Store in memory
        this.cache.set(key, entry);

        // Persist to localStorage for offline support
        try {
            localStorage.setItem(
                this.CACHE_PREFIX + key,
                JSON.stringify(entry),
            );
        } catch (error) {
            console.warn('Failed to persist cache to localStorage:', error);
        }
    }

    /**
     * Get cache entry
     * @param key Cache key
     * @returns Cached value or null if not found
     */
    get<T>(key: string): T | null {
        return this.getWithTimestamp<T>(key)?.data ?? null;
    }

    /**
     * Get cache entry with timestamp
     * @param key Cache key
     * @returns Cache entry with metadata or null if not found
     */
    getWithTimestamp<T>(key: string): CacheEntry<T> | null {
        // Check memory cache first
        const cached = this.cache.get(key);
        if (cached) {
            return cached as CacheEntry<T>;
        }

        // Fallback to localStorage
        const stored = this.readStoredEntry(key);
        if (stored) {
            // Restore to memory
            this.cache.set(key, stored);
            return stored as CacheEntry<T>;
        }

        return null;
    }

    /**
     * Delete cache entry
     * @param key Cache key
     */
    delete(key: string): void {
        this.cache.delete(key);
        this.removeStoredEntry(key);
    }

    /**
     * Clear all cache
     */
    clear(): void {
        this.cache.clear();

        // Clear all cache entries from localStorage
        try {
            const keys = Object.keys(localStorage);
            keys.forEach((key) => {
                if (key.startsWith(this.CACHE_PREFIX)) {
                    localStorage.removeItem(key);
                }
            });
        } catch (error) {
            console.warn('Failed to clear cache from localStorage:', error);
        }
    }

    /**
     * Get cache size (number of entries)
     * @returns Number of cached entries
     */
    size(): number {
        return this.cache.size;
    }

    /**
     * Check if key exists in cache
     * @param key Cache key
     * @returns True if key exists
     */
    has(key: string): boolean {
        if (this.cache.has(key)) {
            return true;
        }
        try {
            return localStorage.getItem(this.CACHE_PREFIX + key) !== null;
        } catch (error) {
            console.warn('Failed to check cache in localStorage:', error);
            return false;
        }
    }

    /**
     * Read and validate a persisted cache entry from localStorage.
     * Corrupt or malformed entries are removed and reported.
     */
    private readStoredEntry(key: string): CacheEntry<unknown> | null {
        let raw: string | null;
        try {
            raw = localStorage.getItem(this.CACHE_PREFIX + key);
        } catch (error) {
            console.warn('Failed to read from localStorage:', error);
            return null;
        }

        if (raw === null) {
            return null;
        }

        let parsed: unknown;
        try {
            parsed = JSON.parse(raw);
        } catch (error) {
            console.warn(
                'Failed to parse cache entry from localStorage:',
                error,
            );
            this.removeStoredEntry(key);
            return null;
        }

        if (!isCacheEntry(parsed)) {
            console.warn('Discarding malformed cache entry from localStorage.');
            this.removeStoredEntry(key);
            return null;
        }

        return parsed;
    }

    private removeStoredEntry(key: string): void {
        try {
            localStorage.removeItem(this.CACHE_PREFIX + key);
        } catch (error) {
            console.warn(
                'Failed to remove cache entry from localStorage:',
                error,
            );
        }
    }
}
