import { Injectable, inject, signal } from '@angular/core';
import { GenericItem } from '../../../../shared/models/items.models';
import { yieldToMain } from '../../../../core/utils/performance.utils';
import { ItemService } from './item.service';

/**
 * Component-scoped cache and loader for item HUD icon URLs.
 * Provided by ItemsComponent so the cache/lifetime matches the page instance.
 */
@Injectable()
export class ItemIconCacheService {
    private itemService = inject(ItemService);

    // Image URL cache: item.key -> image URL
    private readonly iconUrls = signal<Map<string, string>>(new Map());

    // T014: Track loading state for icons: item.key -> boolean
    readonly loadingIcons = signal<Set<string>>(new Set());

    private loadToken = 0;

    /** Load icons for the currently visible slice of paginated items */
    async loadVisible(
        items: GenericItem[],
        startIndex: number,
        endIndex: number,
    ): Promise<void> {
        const token = ++this.loadToken;
        const end = Math.min(endIndex, items.length);

        for (let i = startIndex; i < end; i++) {
            if (token !== this.loadToken) return;

            const item = items[i];
            if (!item) continue;
            await this.loadItemIcon(item);

            if (i > startIndex && (i - startIndex) % 6 === 0) {
                await yieldToMain();
            }
        }
    }

    /** Load item icon URL and cache the result */
    private async loadItemIcon(item: GenericItem): Promise<void> {
        const itemKey = item.key || '';
        // Only CarryItem has hudIcon
        if (
            item.itemType !== 'carry_item' ||
            !item.hudIcon ||
            this.iconUrls().has(itemKey) ||
            this.loadingIcons().has(itemKey)
        ) {
            return;
        }

        // T014: Set loading state
        this.loadingIcons.update((set) => {
            const newSet = new Set(set);
            newSet.add(itemKey);
            return newSet;
        });

        try {
            const url = await this.itemService.getIconUrl(item);
            if (url) {
                this.iconUrls.update((map) => {
                    const newMap = new Map(map);
                    newMap.set(itemKey, url);
                    return newMap;
                });
            }
        } catch {
            // Icon loading failed - silently skip
        } finally {
            // T014: Clear loading state
            this.loadingIcons.update((set) => {
                const newSet = new Set(set);
                newSet.delete(itemKey);
                return newSet;
            });
        }
    }

    /** Get cached icon URL for an item */
    getIconUrl(item: GenericItem): string {
        const itemKey = item.key || '';
        return this.iconUrls().get(itemKey) || '';
    }
}
