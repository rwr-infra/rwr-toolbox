import { Injectable, inject, signal } from '@angular/core';
import { Weapon } from '../../../../shared/models/weapons.models';
import { yieldToMain } from '../../../../core/utils/performance.utils';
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

    private loadToken = 0;

    /** Load icons for the currently visible slice of paginated weapons */
    async loadVisible(
        weapons: Weapon[],
        startIndex: number,
        endIndex: number,
    ): Promise<void> {
        const token = ++this.loadToken;
        const end = Math.min(endIndex, weapons.length);

        for (let i = startIndex; i < end; i++) {
            if (token !== this.loadToken) return;

            const weapon = weapons[i];
            if (!weapon) continue;
            await this.loadWeaponIcon(weapon);

            if (i > startIndex && (i - startIndex) % 6 === 0) {
                await yieldToMain();
            }
        }
    }

    /** T004: Load weapon icon URL and cache the result */
    private async loadWeaponIcon(weapon: Weapon): Promise<void> {
        const weaponKey = weapon.key || '';
        if (
            !weapon.hudIcon ||
            this.iconUrls().has(weaponKey) ||
            this.loadingIcons().has(weaponKey)
        ) {
            return;
        }

        this.loadingIcons.update((set) => {
            const next = new Set(set);
            next.add(weaponKey);
            return next;
        });

        try {
            const url = await this.weaponService.getIconUrl(weapon);
            if (url) {
                this.iconUrls.update((map) => {
                    const newMap = new Map(map);
                    newMap.set(weaponKey, url);
                    return newMap;
                });
            }
        } catch {
            // Icon loading failed - silently skip
        } finally {
            this.loadingIcons.update((set) => {
                const next = new Set(set);
                next.delete(weaponKey);
                return next;
            });
        }
    }

    /** T004: Get cached icon URL for a weapon */
    getIconUrl(weapon: Weapon): string {
        const weaponKey = weapon.key || '';
        return this.iconUrls().get(weaponKey) || '';
    }
}
