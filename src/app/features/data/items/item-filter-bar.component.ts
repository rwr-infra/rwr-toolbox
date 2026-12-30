import {
    Component,
    computed,
    inject,
    input,
    output,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import type {
    ColumnConfig,
    ColumnVisibility,
} from '../../../shared/models/column.models';
import { ItemService, ItemFilters } from './services/item.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { ScrollingModeService } from '../../shared/services/scrolling-mode.service';
import { PackageMultiSelectComponent } from '../shared/package-multi-select.component';

/**
 * Search, filter, column-visibility and page-size toolbar for the items page.
 * Owns the filter panel's local state and calls the item service directly;
 * pagination resets and viewport scroll resets stay with the host component
 * through outputs.
 */
@Component({
    selector: 'app-item-filter-bar',
    standalone: true,
    imports: [TranslocoPipe, LucideDynamicIcon, PackageMultiSelectComponent],
    templateUrl: './item-filter-bar.component.html',
    changeDetection: ChangeDetectionStrategy.OnPush,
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
    readonly packageFilterChange = output<void>();
    readonly clearFilters = output<void>();
    readonly pageSizeChange = output<number>();
    readonly refreshComplete = output<void>();

    readonly showAdvancedSearch = signal<boolean>(false);
    readonly filters = signal<ItemFilters>({});
    readonly selectedItemType = signal<string | undefined>(undefined);
    readonly selectedPackages = this.itemService.selectedPackagesSig;
    readonly availablePackages = this.itemService.availablePackagesSig;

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

    /** Handle multi-select package filter change */
    onPackagesFilter(keys: string[]): void {
        this.filters.update((f) => ({
            ...f,
            packages: keys.length > 0 ? keys : undefined,
        }));
        this.itemService.setSelectedPackages(keys);
        this.packageFilterChange.emit();
    }

    /** Update filters with current itemType selection */
    private updateFilters(): void {
        const packages = this.selectedPackages();
        const updated: ItemFilters = {
            ...this.filters(),
            itemType: (this.selectedItemType() || undefined) as
                | 'carry_item'
                | 'visual_item'
                | undefined,
            packages: packages.length > 0 ? packages : undefined,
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

        const packages = this.selectedPackages();
        this.itemService.setFilters({
            ...this.filters(),
            packages: packages.length > 0 ? packages : undefined,
        });
    }

    /** Handle exact filter checkbox change */
    onExactFilter(
        field: 'canRespawnWith' | 'inStock' | 'draggable',
        value: boolean | 'missing' | undefined,
    ): void {
        const packages = this.selectedPackages();
        this.filters.update((f) => ({
            ...f,
            [field]: value,
            packages: packages.length > 0 ? packages : undefined,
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
        const exists = current.some((col) => col.columnId === columnId);
        const updated = exists
            ? current.map((col) =>
                  col.columnId === columnId
                      ? { ...col, visible: !col.visible }
                      : col,
              )
            : [
                  ...current,
                  { columnId, visible: false, order: current.length },
              ];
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
