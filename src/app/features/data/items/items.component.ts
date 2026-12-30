import {
    Component,
    inject,
    Injector,
    afterNextRender,
    computed,
    signal,
    effect,
    AfterViewInit,
    ViewChild,
    ViewChildren,
    QueryList,
    ElementRef,
    DestroyRef,
    ChangeDetectionStrategy,
} from '@angular/core';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { invoke } from '@tauri-apps/api/core';
import { LucideDynamicIcon } from '@lucide/angular';
import { ItemService } from './services/item.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { ScrollingModeService } from '../../shared/services/scrolling-mode.service';
import { GenericItem } from '../../../shared/models/items.models';
import {
    ITEM_COLUMNS,
    getColumnWidthPx,
    getNextSortState,
    getTableWidthPx,
    getVisibleColumnsForDisplay,
} from './item-columns';
import { ItemIconCacheService } from './services/item-icon-cache.service';
import { GameTranslationService } from '../../../shared/services/game-translation.service';
import type { PaginationState } from '../../../shared/models/common.models';
import {
    EmptyStateComponent,
    PaginationComponent,
} from '../../../shared/components';
import { HighlightPipe } from '../../../shared/pipes/highlight.pipe';
import { ItemFilterBarComponent } from './item-filter-bar.component';
import { ItemDetailPanelComponent } from './item-detail-panel.component';
import {
    getBooleanBadge,
    getColumnValue,
    getExtendedValue,
} from './item-display.utils';

/**
 * Items table component with search, filters, column visibility, and sorting
 * Feature: 002-table-enhancements
 * Uses Angular v20 Signals pattern
 * Mirrors WeaponsComponent structure for consistency
 */
@Component({
    selector: 'app-items',
    imports: [
        TranslocoPipe,
        LucideDynamicIcon,
        EmptyStateComponent,
        PaginationComponent,
        HighlightPipe,
        ItemFilterBarComponent,
        ItemDetailPanelComponent,
    ],
    templateUrl: './items.component.html',
    styleUrl: './items.component.scss',
    changeDetection: ChangeDetectionStrategy.OnPush,
    providers: [ItemIconCacheService],
})
export class ItemsComponent implements AfterViewInit {
    private injector = inject(Injector);
    private itemService = inject(ItemService);
    private directoryService = inject(DirectoryService);
    private scrollingModeService = inject(ScrollingModeService);
    private transloco = inject(TranslocoService);
    private itemIcons = inject(ItemIconCacheService);
    private translationService = inject(GameTranslationService);
    private destroyRef = inject(DestroyRef);

    @ViewChild('tableScrollContainer')
    private tableScrollContainer?: ElementRef<HTMLElement>;

    @ViewChildren('tableRow')
    private tableRows?: QueryList<ElementRef<HTMLTableRowElement>>;

    private rowObserver?: IntersectionObserver;
    private observeScheduled = false;
    private viewInitialized = false;
    private wasLoading = false;

    readonly isTableOnlyMode = computed(() =>
        this.scrollingModeService.isTableOnlyMode(),
    );

    // Readonly signals from service
    readonly items = this.itemService.filteredItems;
    readonly loading = this.itemService.loadingSig;
    readonly error = this.itemService.errorSig;
    readonly visibleColumns = this.itemService.visibleColumnsSig;
    readonly sortState = this.itemService.sortStateSig;

    // UI state signals
    readonly searchTerm = signal<string>('');
    readonly highlightQuery = computed(() => this.searchTerm().trim());
    readonly selectedItem = signal<GenericItem | null>(null);

    // NEW: Detail view side panel state
    readonly isDetailPanelOpen = signal<boolean>(false);

    // T071: Pagination state signal (100 items per page)
    readonly pagination = signal<
        Pick<PaginationState, 'currentPage' | 'pageSize'>
    >({
        currentPage: 1,
        pageSize: 100,
    });

    // Table columns
    readonly columns = ITEM_COLUMNS;

    readonly visibleColumnsForDisplay = computed(() =>
        getVisibleColumnsForDisplay(this.columns, this.visibleColumns()),
    );

    readonly tableWidthPx = computed(() =>
        getTableWidthPx(this.visibleColumnsForDisplay()),
    );

    readonly getColumnWidthPx = getColumnWidthPx;

    // Page size options
    readonly pageSizeOptions = [25, 50, 100, 200];

    // T014: Track loading state for icons: item.key -> boolean
    readonly loadingIcons = this.itemIcons.loadingIcons;

    // Bug fix: Track if we've already attempted loading to avoid duplicate load attempts
    private hasAttemptedLoad = signal<boolean>(false);

    // Computed signals
    readonly itemCount = computed(() => this.items().length);
    readonly hasError = computed(() => this.error() !== null);

    // T072: Pagination computed signals
    readonly totalItems = computed(() => this.items().length);
    readonly totalPages = computed(
        () => Math.ceil(this.totalItems() / this.pagination().pageSize) || 1,
    );

    // T073: Paginated items signal (only render current page)
    readonly paginatedItems = computed(() => {
        const filtered = this.items();
        const { currentPage, pageSize } = this.pagination();
        const start = (currentPage - 1) * pageSize;
        const end = start + pageSize;
        return filtered.slice(start, end);
    });

    constructor() {
        // Load column visibility from localStorage on init
        this.itemService.setColumnVisibility(
            this.itemService.getColumnVisibility(),
        );

        this.destroyRef.onDestroy(() => {
            this.itemIcons.resetGeneration();
            this.rowObserver?.disconnect();
            this.rowObserver = undefined;
        });

        // Load page size from localStorage
        const savedPageSize = localStorage.getItem('items-page-size');
        if (savedPageSize) {
            const parsedSize = parseInt(savedPageSize, 10);
            if (
                !isNaN(parsedSize) &&
                this.pageSizeOptions.includes(parsedSize)
            ) {
                this.pagination.set({
                    currentPage: 1,
                    pageSize: parsedSize,
                });
            }
        }

        // NOTE: Icon loading is driven by the virtual-scroll viewport so we only
        // request icons for visible rows (plus a small buffer).

        // Bug fix: Auto-load items when valid directories become available after initialization
        effect(() => {
            // Ensure DirectoryService initialization is kicked off (it is idempotent).
            void this.directoryService.ensureInitialized();

            const initialized = this.directoryService.initializedSig();
            const roots = this.directoryService.getCombinedScanRoots();
            const scanState = this.directoryService.scanProgressSig().state;
            const hasAttempted = this.hasAttemptedLoad();
            const hasItems = this.itemService.itemsSig().length > 0;

            // Only trigger load when:
            // 1. DirectoryService initialization (including Workshop discovery) finished
            // 2. At least one scan root exists (game install dir, extra dirs, or Workshop)
            // 3. Not currently running a multi-directory scan (avoid races/duplicate scans)
            // 4. Haven't attempted loading yet
            // 5. No items loaded yet
            if (
                initialized &&
                roots.length > 0 &&
                scanState !== 'scanning' &&
                !hasAttempted &&
                !hasItems
            ) {
                console.log(
                    '[ItemsComponent] Auto-loading items on component mount...',
                );
                this.hasAttemptedLoad.set(true);
                this.loadItems();
            }
        });

        effect(() => {
            const isLoading = this.itemService.loadingSig();
            if (isLoading && !this.wasLoading) {
                this.itemIcons.clearMissing();
            }
            this.wasLoading = isLoading;
        });

        effect(() => {
            this.paginatedItems();
            this.isTableOnlyMode();
            if (this.viewInitialized) {
                this.scheduleObserveRows();
            }
        });
    }

    ngAfterViewInit(): void {
        this.viewInitialized = true;
        this.scheduleObserveRows();
    }

    private scheduleObserveRows(): void {
        if (this.observeScheduled) return;
        this.observeScheduled = true;
        queueMicrotask(() => {
            this.observeScheduled = false;
            this.observeVisibleRows();
        });
    }

    private observeVisibleRows(): void {
        this.itemIcons.resetGeneration();
        const generation = this.itemIcons.currentGeneration();
        this.rowObserver?.disconnect();
        this.rowObserver = undefined;

        const items = this.paginatedItems();
        const rows = this.tableRows?.toArray() ?? [];
        if (items.length === 0 || rows.length === 0) {
            return;
        }

        if (typeof IntersectionObserver === 'undefined') {
            void this.itemIcons.loadItems(items, generation);
            return;
        }

        const root = this.tableScrollContainer?.nativeElement ?? null;

        this.rowObserver = new IntersectionObserver(
            (entries, observer) => {
                const pairs: Array<{ el: HTMLElement; item: GenericItem }> = [];
                for (const entry of entries) {
                    if (!entry.isIntersecting) continue;
                    const el = entry.target as HTMLElement;
                    const index = Number(el.dataset['rowIndex']);
                    const item = items[index];
                    if (!item) {
                        observer.unobserve(el);
                        continue;
                    }
                    if (this.itemIcons.getIconUrl(item)) {
                        continue;
                    }
                    pairs.push({ el, item });
                }
                if (pairs.length > 0) {
                    void this.itemIcons
                        .loadItems(
                            pairs.map((p) => p.item),
                            generation,
                        )
                        .then(() => {
                            if (
                                generation !==
                                this.itemIcons.currentGeneration()
                            ) {
                                return;
                            }
                            // Keep rows observed until the browser confirms load;
                            // invalidation on error clears the URL so scrolling away
                            // and back retries cleanly without an immediate retry loop.
                            void pairs;
                        });
                }
            },
            { root, rootMargin: '200px 0px' },
        );

        for (const rowRef of rows) {
            this.rowObserver.observe(rowRef.nativeElement);
        }
    }

    private scrollTableToTop(): void {
        afterNextRender(
            () => {
                if (this.destroyRef.destroyed) return;
                const el = this.tableScrollContainer?.nativeElement;
                if (!el || !el.isConnected) return;
                el.scrollTop = 0;
                if (this.isTableOnlyMode()) {
                    return;
                }
                const mainScroll =
                    document.querySelector<HTMLElement>('[data-main-scroll]');
                if (mainScroll) {
                    const delta =
                        el.getBoundingClientRect().top -
                        mainScroll.getBoundingClientRect().top;
                    mainScroll.scrollTop = Math.max(
                        0,
                        mainScroll.scrollTop + delta - 16,
                    );
                }
            },
            { injector: this.injector },
        );
    }

    /** Load items from game directory */
    async loadItems(): Promise<void> {
        // Bug fix: Skip loading if items are already loaded
        // Only load on first visit or when directories change
        if (this.items().length > 0) {
            console.log('[ItemsComponent] Items already loaded, skipping...');
            return;
        }

        const roots = this.directoryService.getCombinedScanRoots();

        if (roots.length === 0) {
            // Bug fix: Don't set error if directories are still being validated or if service is not initialized yet
            const isAnyValidating = this.directoryService.isAnyValidatingSig();
            const initialized = this.directoryService.initializedSig();
            if (isAnyValidating || !initialized) {
                console.log(
                    '[ItemsComponent] Waiting for valid directories to become available...',
                );
                return;
            }
            const errorMsg = this.transloco.translate(
                'items.errors.noGamePath',
            );
            this.itemService['error'].set(errorMsg);
            return;
        }

        await this.itemService.batchScanItems(roots);
        if (!this.destroyRef.destroyed) {
            this.scrollTableToTop();
        }
    }

    /** Handle search input */
    onSearch(term: string): void {
        this.searchTerm.set(term);
        this.itemService.setSearchTerm(term);
        // T077: Reset pagination to page 1 on search
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        // Keep the search input visible while typing in full-page mode.
        if (this.isTableOnlyMode()) {
            this.scrollTableToTop();
        }
    }

    isItemIconLoading(item: GenericItem): boolean {
        return this.itemIcons.isLoading(item);
    }

    /** Handle itemType filter change from the filter bar */
    onItemTypeFilterChange(): void {
        // T077: Reset pagination to page 1 on filter change
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        this.scrollTableToTop();
    }

    /** Handle package multi-select change without scrolling the open dropdown away. */
    onPackageFilterChange(): void {
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        if (this.isTableOnlyMode()) {
            this.scrollTableToTop();
        }
    }

    /** Clear all filters */
    onClearFilters(): void {
        this.searchTerm.set('');
        this.scrollTableToTop();
    }

    /** Handle column header click - cycle through sort states */
    onColumnClick(columnKey: string): void {
        this.itemService.setSortState(
            getNextSortState(this.sortState(), columnKey),
        );
        // T078: Reset pagination to page 1 on sort change
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        this.scrollTableToTop();
    }

    /** Get sort direction for a column */
    getColumnSortDirection(columnKey: string): 'asc' | 'desc' | null {
        const current = this.sortState();
        return current.columnKey === columnKey ? current.direction : null;
    }

    /** Scroll to top after a refresh from the filter bar */
    onRefreshComplete(): void {
        this.itemIcons.clearMissing();
        this.scrollTableToTop();
    }

    /** Handle page size dropdown change */
    onPageSizeChange(newSize: number): void {
        this.pagination.update((p) => ({
            ...p,
            pageSize: newSize,
            currentPage: 1, // Reset to page 1
        }));
        localStorage.setItem('items-page-size', String(newSize));
        this.scrollTableToTop();
    }

    /** Get cached icon URL for an item */
    getItemIconUrl(item: GenericItem): string {
        return this.itemIcons.getIconUrl(item);
    }

    /** Drop a failed cached URL so scrolling back into view retries. */
    onItemImageError(item: GenericItem): void {
        this.itemIcons.invalidateIcon(item);
    }

    /** Get column value safely for display */
    readonly getColumnValue = getColumnValue;

    /** Helper to get nested property value safely */
    readonly getExtendedValue = getExtendedValue;

    /** Helper to get boolean value for badge display */
    readonly getBooleanBadge = getBooleanBadge;

    /** NEW: Select item and show side panel */
    selectItem(item: GenericItem): void {
        this.selectedItem.set(item);
        this.isDetailPanelOpen.set(true);
    }

    /** NEW: Close detail side panel */
    closeDetailPanel(): void {
        this.isDetailPanelOpen.set(false);
        this.selectedItem.set(null);
    }

    /** NEW: Select next item for keyboard navigation */
    selectNext(): void {
        const current = this.selectedItem();
        if (!current) return;

        const items = this.paginatedItems();
        const index = items.findIndex((i) => i.key === current.key);
        const next = items[index + 1];
        if (next) {
            this.selectItem(next);
        }
    }

    /** NEW: Select previous item for keyboard navigation */
    selectPrevious(): void {
        const current = this.selectedItem();
        if (!current) return;

        const items = this.paginatedItems();
        const index = items.findIndex((i) => i.key === current.key);
        if (index <= 0) return;
        const previous = items[index - 1];
        if (previous) {
            this.selectItem(previous);
        }
    }

    /** Open item file in default editor */
    async onOpenInEditor(item: GenericItem): Promise<void> {
        try {
            await invoke('open_file_in_editor', {
                filePath: item.sourceFile,
            });
        } catch (error) {
            console.error('Failed to open file:', error);
            const errorMsg = this.transloco.translate(
                'items.errors.openFileFailed',
                {
                    file: item.filePath,
                },
            );
            this.itemService['error'].set(errorMsg);
        }
    }

    /** Copy file path to clipboard */
    async onCopyPath(item: GenericItem): Promise<void> {
        try {
            await navigator.clipboard.writeText(item.sourceFile);
        } catch (error) {
            console.error('Failed to copy path:', error);
        }
    }

    /** T079: Handle page changes */
    onPageChange(page: number): void {
        this.pagination.update((p) => ({ ...p, currentPage: page }));
        this.scrollTableToTop();
    }

    /** T079: Get display range for pagination stats */
    getDisplayRange(): { start: number; end: number } {
        const { currentPage, pageSize } = this.pagination();
        const totalItems = this.totalItems();
        const start = (currentPage - 1) * pageSize + 1;
        const end = Math.min(currentPage * pageSize, totalItems);
        return { start, end };
    }

    /**
     * Localized (translated) name for an English in-game name, or null when
     * there is no translation or it equals the original name.
     */
    localizedName(name: string | null | undefined): string | null {
        if (!name) return null;
        const localized = this.translationService.translate(name);
        return localized && localized !== name ? localized : null;
    }
}
