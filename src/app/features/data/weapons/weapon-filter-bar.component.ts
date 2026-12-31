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
import { WeaponService } from './services/weapon.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { ScrollingModeService } from '../../shared/services/scrolling-mode.service';
import { PackageMultiSelectComponent } from '../shared/package-multi-select.component';
import type {
    AdvancedFilters,
    ColumnVisibility,
    WeaponColumn,
} from '../../../shared/models/weapons.models';

/**
 * Search, filter, column-visibility and page-size toolbar for the weapons page.
 * Owns the filter panel's local state and calls the weapon service directly;
 * pagination resets and viewport scroll resets stay with the host component
 * through outputs.
 */
@Component({
    selector: 'app-weapon-filter-bar',
    standalone: true,
    imports: [TranslocoPipe, LucideDynamicIcon, PackageMultiSelectComponent],
    templateUrl: './weapon-filter-bar.component.html',
    changeDetection: ChangeDetectionStrategy.OnPush,
})
export class WeaponFilterBarComponent {
    private weaponService = inject(WeaponService);
    private directoryService = inject(DirectoryService);
    private scrollingModeService = inject(ScrollingModeService);
    private transloco = inject(TranslocoService);

    readonly searchTerm = input.required<string>();
    readonly loading = input<boolean>(false);
    readonly pageSize = input.required<number>();
    readonly pageSizeOptions = input.required<number[]>();
    readonly columns = input.required<WeaponColumn[]>();
    readonly visibleColumns = input.required<ColumnVisibility[]>();

    readonly searchChange = output<string>();
    readonly tagFilterChange = output<void>();
    readonly packageFilterChange = output<void>();
    readonly clearFilters = output<void>();
    readonly pageSizeChange = output<number>();
    readonly refreshComplete = output<void>();

    readonly showAdvancedSearch = signal<boolean>(false);
    readonly filters = signal<AdvancedFilters>({});
    readonly selectedTag = signal<string | undefined>(undefined);
    readonly selectedPackages = this.weaponService.selectedPackagesSig;
    readonly availablePackages = this.weaponService.availablePackagesSig;

    readonly availableTags = computed(() => {
        const tags = new Set<string>();
        this.weaponService.weaponsSig().forEach((w) => {
            if (w.tag) tags.add(w.tag);
        });
        return Array.from(tags).sort();
    });

    readonly isTableOnlyMode = computed(() =>
        this.scrollingModeService.isTableOnlyMode(),
    );

    /** Handle search input */
    onSearch(term: string): void {
        this.searchChange.emit(term);
    }

    /** Handle tag filter change */
    onTagFilter(tag: string): void {
        this.selectedTag.set(tag || undefined);
        this.updateFilters();
    }

    /** Handle multi-select package filter change */
    onPackagesFilter(keys: string[]): void {
        this.filters.update((f) => ({
            ...f,
            packages: keys.length > 0 ? keys : undefined,
        }));
        this.weaponService.setSelectedPackages(keys);
        this.packageFilterChange.emit();
    }

    /** Update advanced filters with current tag selection */
    private updateFilters(): void {
        const packages = this.selectedPackages();
        const updated: AdvancedFilters = {
            ...this.filters(),
            tag: this.selectedTag(),
            packages: packages.length > 0 ? packages : undefined,
        };
        this.filters.set(updated);
        this.weaponService.setAdvancedFilters(updated);
        this.tagFilterChange.emit();
    }

    /** Toggle advanced search panel */
    toggleAdvancedSearch(): void {
        this.showAdvancedSearch.update((v) => !v);
    }

    /** Handle range filter input change */
    onRangeFilter(
        field: keyof AdvancedFilters,
        type: 'min' | 'max',
        value: string,
    ): void {
        const numValue = value ? parseFloat(value) : undefined;
        const current = this.filters();
        const range = current[field] as
            | { min?: number; max?: number }
            | undefined;

        if (!range) {
            // Initialize range if it doesn't exist
            this.filters.update((f) => ({
                ...f,
                [field]: type === 'min' ? { min: numValue } : { max: numValue },
            }));
        } else {
            // Update existing range
            this.filters.update((f) => ({
                ...f,
                [field]: {
                    ...range,
                    [type]: numValue,
                },
            }));
        }

        const packages = this.selectedPackages();
        this.weaponService.setAdvancedFilters({
            ...this.filters(),
            packages: packages.length > 0 ? packages : undefined,
        });
    }

    /** Handle exact filter checkbox change */
    onExactFilter(
        field: 'suppressed' | 'canRespawnWith',
        value: boolean | undefined,
    ): void {
        const packages = this.selectedPackages();
        this.filters.update((f) => ({
            ...f,
            [field]: value,
            packages: packages.length > 0 ? packages : undefined,
        }));
        this.weaponService.setAdvancedFilters(this.filters());
    }

    /** Clear all filters */
    onClearFilters(): void {
        this.selectedTag.set(undefined);
        this.filters.set({});
        this.weaponService.clearFilters();
        this.clearFilters.emit();
    }

    /** Toggle column visibility */
    onColumnToggle(columnId: string): void {
        const current = this.weaponService.visibleColumnsSig();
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
        this.weaponService.setColumnVisibility(updated);
    }

    /** Check if a column is visible */
    isColumnVisible(columnKey: string): boolean {
        const col = this.visibleColumns().find((c) => c.columnId === columnKey);
        return col ? col.visible : true;
    }

    /** Check if column toggle should be disabled (last column protection) */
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

    /** Refresh weapons from game directory */
    async onRefresh(): Promise<void> {
        const roots = this.directoryService.getCombinedScanRoots();

        if (roots.length === 0) {
            const errorMsg = this.transloco.translate(
                'weapons.errors.noGamePath',
            );
            this.weaponService['error'].set(errorMsg);
            return;
        }

        await this.weaponService.batchScanWeapons(roots);
        this.refreshComplete.emit();
    }
}
