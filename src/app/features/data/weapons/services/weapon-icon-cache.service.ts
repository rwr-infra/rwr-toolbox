import { Injectable, inject, signal } from '@angular/core';
import { Weapon } from '../../../../shared/models/weapons.models';
import { yieldToMain } from '../../../../core/utils/performance.utils';
import { getPackageScopedEntityKey } from '../../shared/package-filter.utils';
import { WeaponService } from './weapon.service';

/**
 * Component-scoped cache and loader for weapon HUD icon URLs.
 * Provided by WeaponsComponent so the cache/lifetime matches the page instance.
 */
@Injectable()
export class WeaponIconCacheService {
    private weaponService = inject(WeaponService);

    // T004: Image URL cache: weapon.key -> image URL
    private readonly iconUrls = signal<Map<string, string>>(new Map());

    // T013: Track loading state for icons: weapon.key -> boolean
    readonly loadingIcons = signal<Set<string>>(new Set());

    private generation = 0;
    private refreshEpoch = 0;
    private readonly keyCache = new WeakMap<Weapon, string>();
    private readonly missingUrls = new Set<string>();

    /** Clear cached negative lookups and discard in-flight lookups so refresh can retry cleanly. */
    clearMissing(): void {
        this.refreshEpoch += 1;
        this.missingUrls.clear();
        if (this.loadingIcons().size > 0) {
            this.loadingIcons.set(new Set());
        }
    }

    /** Invalidate queued icon batches from previous pages/views. */
    resetGeneration(): void {
        this.generation += 1;
    }

    /** Load icons for visible weapons in the current page generation. */
    async loadItems(
        weapons: Weapon[],
        generation = this.generation,
    ): Promise<void> {
        let loaded = 0;

        for (const weapon of weapons) {
            if (generation !== this.generation) return;
            if (!weapon) continue;
            await this.loadWeaponIcon(weapon);
            loaded += 1;

            if (loaded % 6 === 0) {
                await yieldToMain();
            }
        }
    }

    currentGeneration(): number {
        return this.generation;
    }

    private cacheKey(weapon: Weapon): string {
        let key = this.keyCache.get(weapon);
        if (key === undefined) {
            key = getPackageScopedEntityKey(weapon);
            this.keyCache.set(weapon, key);
        }
        return key;
    }

    isLoading(weapon: Weapon): boolean {
        return this.loadingIcons().has(this.cacheKey(weapon));
    }

    /** T004: Load weapon icon URL and cache the result */
    private async loadWeaponIcon(weapon: Weapon): Promise<void> {
        const weaponKey = this.cacheKey(weapon);
        if (
            !weapon.hudIcon ||
            this.iconUrls().has(weaponKey) ||
            this.missingUrls.has(weaponKey) ||
            this.loadingIcons().has(weaponKey)
        ) {
            return;
        }

        const epoch = this.refreshEpoch;
        this.loadingIcons.update((set) => {
            const next = new Set(set);
            next.add(weaponKey);
            return next;
        });

        try {
            const url = await this.weaponService.getIconUrl(weapon);
            if (epoch !== this.refreshEpoch) return;
            if (url) {
                this.iconUrls.update((map) => {
                    const newMap = new Map(map);
                    newMap.set(weaponKey, url);
                    return newMap;
                });
            } else {
                this.missingUrls.add(weaponKey);
            }
        } catch {
            if (epoch !== this.refreshEpoch) return;
            this.missingUrls.add(weaponKey);
        } finally {
            if (epoch === this.refreshEpoch) {
                this.loadingIcons.update((set) => {
                    const next = new Set(set);
                    next.delete(weaponKey);
                    return next;
                });
            }
        }
    }

    /** T004: Get cached icon URL for a weapon */
    getIconUrl(weapon: Weapon): string {
        const weaponKey = this.cacheKey(weapon);
        return this.iconUrls().get(weaponKey) || '';
    }

    /** Drop a cached URL whose image request failed so re-entry can retry. */
    invalidateIcon(weapon: Weapon): void {
        const weaponKey = this.cacheKey(weapon);
        if (!weaponKey || !this.iconUrls().has(weaponKey)) return;
        this.missingUrls.delete(weaponKey);
        this.iconUrls.update((map) => {
            const next = new Map(map);
            next.delete(weaponKey);
            return next;
        });
    }
}
