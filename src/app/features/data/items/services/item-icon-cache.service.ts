import { Injectable, inject, signal } from '@angular/core';
import { GenericItem } from '../../../../shared/models/items.models';
import { yieldToMain } from '../../../../core/utils/performance.utils';
import { getPackageScopedEntityKey } from '../../shared/package-filter.utils';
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

    private generation = 0;

    /** Invalidate queued icon batches from previous pages/views. */
    resetGeneration(): void {
        this.generation += 1;
    }

    /** Load icons for visible items in the current page generation. */
    async loadItems(
        items: GenericItem[],
        generation = this.generation,
    ): Promise<void> {
        let loaded = 0;

        for (const item of items) {
            if (generation !== this.generation) return;
            if (!item) continue;
            await this.loadItemIcon(item);
            loaded += 1;

            if (loaded % 6 === 0) {
                await yieldToMain();
            }
        }
    }

    currentGeneration(): number {
        return this.generation;
    }

    private cacheKey(item: GenericItem): string {
        return getPackageScopedEntityKey(item);
    }

    isLoading(item: GenericItem): boolean {
        return this.loadingIcons().has(this.cacheKey(item));
    }

    /** Load item icon URL and cache the result */
    private async loadItemIcon(item: GenericItem): Promise<void> {
        const itemKey = this.cacheKey(item);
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
        const itemKey = this.cacheKey(item);
        return this.iconUrls().get(itemKey) || '';
    }

    /** Drop a cached URL whose image request failed so re-entry can retry. */
    invalidateIcon(item: GenericItem): void {
        const itemKey = this.cacheKey(item);
        if (!itemKey || !this.iconUrls().has(itemKey)) return;
        this.iconUrls.update((map) => {
            const next = new Map(map);
            next.delete(itemKey);
            return next;
        });
    }
}
