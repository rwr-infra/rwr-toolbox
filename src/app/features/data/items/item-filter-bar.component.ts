import {
    Component,
    computed,
    inject,
    input,
    output,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import {
    animate,
    state,
    style,
    transition,
    trigger,
} from '@angular/animations';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import type {
    ColumnConfig,
    ColumnVisibility,
} from '../../../shared/models/column.models';
import { ItemService, ItemFilters } from './services/item.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { ScrollingModeService } from '../../shared/services/scrolling-mode.service';

/**
 * Search, filter, column-visibility and page-size toolbar for the items page.
 * Owns the filter panel's local state and calls the item service directly;
 * pagination resets and viewport scroll resets stay with the host component
 * through outputs.
 */
@Component({
    selector: 'app-item-filter-bar',
    standalone: true,
    imports: [TranslocoPipe, LucideDynamicIcon],
    templateUrl: './item-filter-bar.component.html',
    changeDetection: ChangeDetectionStrategy.Eager,
    animations: [
        trigger('expandCollapse', [
            state(
                'collapsed',
                style({
                    height: '0',
                    opacity: 0,
                    overflow: 'hidden',
                    visibility: 'hidden',
                }),
            ),
            state(
                'expanded',
                style({
                    height: '*',
                    opacity: 1,
                    overflow: 'hidden',
                    visibility: 'visible',
                }),
            ),
            transition('collapsed <=> expanded', [
                animate('250ms cubic-bezier(0.4, 0, 0.2, 1)'),
            ]),
        ]),
    ],
})
export class ItemFilterBarComponent {
    private itemService = inject(ItemService);
    private directoryService = inject(DirectoryService);
    private scrollingModeService = inject(ScrollingModeService);
    private transloco = inject(TranslocoService);

    readonly searchTerm = input.required<string>();
    readonly loading = input<boolean>(false);
    readonly pageSize = input.required<number>();
    readonly pageSizeOptions = input.required<number[]>();
    readonly columns = input.required<ColumnConfig[]>();
    readonly visibleColumns = input.required<ColumnVisibility[]>();

    readonly searchChange = output<string>();
    readonly itemTypeFilterChange = output<void>();
    readonly clearFilters = output<void>();
    readonly pageSizeChange = output<number>();
    readonly refreshComplete = output<void>();

    readonly showAdvancedSearch = signal<boolean>(false);
    readonly filters = signal<ItemFilters>({});
    readonly selectedItemType = signal<string | undefined>(undefined);

    readonly availableItemTypes = computed(() => {
        const types = new Set<string>();
        this.itemService.itemsSig().forEach((i) => {
            types.add(i.itemType);
        });
        return Array.from(types).sort();
    });

    readonly isTableOnlyMode = computed(() =>
        this.scrollingModeService.isTableOnlyMode(),
    );

    /** Handle search input */
    onSearch(term: string): void {
        this.searchChange.emit(term);
    }

    /** Handle itemType filter change */
    onItemTypeFilter(itemType: string): void {
        this.selectedItemType.set(itemType || undefined);
        this.updateFilters();
    }

    /** Update filters with current itemType selection */
    private updateFilters(): void {
        const updated: ItemFilters = {
            ...this.filters(),
            itemType: (this.selectedItemType() || undefined) as
                | 'carry_item'
                | 'visual_item'
                | undefined,
        };
        this.filters.set(updated);
        this.itemService.setFilters(updated);
        this.itemTypeFilterChange.emit();
    }

    /** Toggle advanced search panel */
    toggleAdvancedSearch(): void {
        this.showAdvancedSearch.update((v) => !v);
    }

    /** Handle range filter input change */
    onRangeFilter(
        field: 'encumbrance' | 'price' | 'timeToLive',
        type: 'min' | 'max',
        value: string,
    ): void {
        const numValue = value ? parseFloat(value) : undefined;
        const current = this.filters();
        const range = current[field] as
            | { min?: number; max?: number }
            | undefined;

        if (!range) {
            this.filters.update((f) => ({
                ...f,
                [field]: type === 'min' ? { min: numValue } : { max: numValue },
            }));
        } else {
            this.filters.update((f) => ({
                ...f,
                [field]: {
                    ...range,
                    [type]: numValue,
                },
            }));
        }

        this.itemService.setFilters(this.filters());
    }

    /** Handle exact filter checkbox change */
    onExactFilter(
        field: 'canRespawnWith' | 'inStock' | 'draggable',
        value: boolean | 'missing' | undefined,
    ): void {
        this.filters.update((f) => ({
            ...f,
            [field]: value,
        }));
        this.itemService.setFilters(this.filters());
    }

    onDraggableFilterChange(value: string): void {
        let draggableFilter: boolean | 'missing' | undefined;

        if (value === 'true') {
            draggableFilter = true;
        } else if (value === 'false') {
            draggableFilter = false;
        } else if (value === 'missing') {
            draggableFilter = 'missing';
        } else {
            draggableFilter = undefined;
        }

        this.onExactFilter('draggable', draggableFilter);
    }

    /** Clear all filters */
    onClearFilters(): void {
        this.selectedItemType.set(undefined);
        this.filters.set({});
        this.itemService.clearFilters();
        this.clearFilters.emit();
    }

    /** Toggle column visibility */
    onColumnToggle(columnId: string): void {
        const current = this.itemService.visibleColumnsSig();
        const updated = current.map((col) =>
            col.columnId === columnId ? { ...col, visible: !col.visible } : col,
        );
        this.itemService.setColumnVisibility(updated);
    }

    /** Check if a column is visible */
    isColumnVisible(columnKey: string): boolean {
        const col = this.visibleColumns().find((c) => c.columnId === columnKey);
        return col ? col.visible : true;
    }

    /** Check if column toggle should be disabled */
    isColumnDisabled(columnKey: string): boolean {
        const col = this.columns().find((c) => c.key === columnKey);
        if (col?.alwaysVisible) return true;
        const visibleCount = this.visibleColumns().filter(
            (c) => c.visible,
        ).length;
        const isCurrentlyVisible = this.isColumnVisible(columnKey);
        return visibleCount <= 1 && isCurrentlyVisible;
    }

    /** Handle page size dropdown change */
    onPageSizeChange(value: string): void {
        const newSize = parseInt(value, 10);
        this.pageSizeChange.emit(newSize);
    }

    /** Toggle scrolling mode */
    onToggleScrollingMode(): void {
        const newMode = this.isTableOnlyMode() ? 'full-page' : 'table-only';
        this.scrollingModeService.setMode(newMode);
    }

    /** Refresh items from game directory */
    async onRefresh(): Promise<void> {
        const roots = this.directoryService.getCombinedScanRoots();

        if (roots.length === 0) {
            const errorMsg = this.transloco.translate(
                'items.errors.noGamePath',
            );
            this.itemService['error'].set(errorMsg);
            return;
        }

        await this.itemService.batchScanItems(roots);
        this.refreshComplete.emit();
    }
}
