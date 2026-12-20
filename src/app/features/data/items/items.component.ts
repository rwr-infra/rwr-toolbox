import {
    Component,
    inject,
    computed,
    signal,
    effect,
    AfterViewInit,
    ViewChild,
    DestroyRef,
    ChangeDetectionStrategy,
} from '@angular/core';
import {
    CdkVirtualScrollViewport,
    ScrollingModule,
} from '@angular/cdk/scrolling';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { invoke } from '@tauri-apps/api/core';
import { LucideDynamicIcon } from '@lucide/angular';
import { ItemService } from './services/item.service';
import { DirectoryService } from '../../settings/services/directory.service';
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
        ScrollingModule,
        EmptyStateComponent,
        PaginationComponent,
        HighlightPipe,
        ItemFilterBarComponent,
        ItemDetailPanelComponent,
    ],
    templateUrl: './items.component.html',
    styleUrl: './items.component.scss',
    changeDetection: ChangeDetectionStrategy.Eager,
    providers: [ItemIconCacheService],
})
export class ItemsComponent implements AfterViewInit {
    private itemService = inject(ItemService);
    private directoryService = inject(DirectoryService);
    private transloco = inject(TranslocoService);
    private itemIcons = inject(ItemIconCacheService);
    private translationService = inject(GameTranslationService);
    private destroyRef = inject(DestroyRef);

    @ViewChild('itemsViewport')
    private itemsViewport?: CdkVirtualScrollViewport;

    // RAF-throttled horizontal scroll state for header transform.
    private readonly horizontalScrollLeft = signal<number>(0);
    private readonly viewportWidthPx = signal<number>(0);
    private pendingHorizontalRaf = 0;
    private pendingViewportCheckRaf = 0;
    private latestHorizontalScrollLeft = 0;
    private viewportResizeObserver?: ResizeObserver;

    readonly headerTransform = computed(
        () => `translate3d(${-this.horizontalScrollLeft()}px, 0, 0)`,
    );

    readonly rowHeight = 44;

    trackByItemId = (_: number, item: GenericItem) => item.id;

    // Readonly signals from service
    readonly items = this.itemService.filteredItems;
    readonly loading = this.itemService.loadingSig;
    readonly error = this.itemService.errorSig;
    readonly visibleColumns = this.itemService.visibleColumnsSig;
    readonly sortState = this.itemService.sortStateSig;

    // UI state signals
    readonly searchTerm = signal<string>('');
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

    readonly renderedTableWidthPx = computed(() =>
        Math.max(this.tableWidthPx(), this.viewportWidthPx()),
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
            if (this.pendingHorizontalRaf) {
                cancelAnimationFrame(this.pendingHorizontalRaf);
                this.pendingHorizontalRaf = 0;
            }

            if (this.pendingViewportCheckRaf) {
                cancelAnimationFrame(this.pendingViewportCheckRaf);
                this.pendingViewportCheckRaf = 0;
            }

            this.viewportResizeObserver?.disconnect();
            this.viewportResizeObserver = undefined;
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

            const roots = this.directoryService.getCombinedScanRoots();
            const scanState = this.directoryService.scanProgressSig().state;
            const hasAttempted = this.hasAttemptedLoad();
            const hasItems = this.itemService.itemsSig().length > 0;

            // Only trigger load when:
            // 1. At least one scan root exists (game install dir OR extra scan dirs)
            // 2. Not currently running a multi-directory scan (avoid races/duplicate scans)
            // 3. Haven't attempted loading yet
            // 4. No items loaded yet
            if (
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
            this.paginatedItems().length;
            this.loading();
            this.scheduleViewportRefresh();
        });
    }

    ngAfterViewInit(): void {
        const viewport = this.itemsViewport;
        if (!viewport) return;
        const viewportEl = viewport.elementRef.nativeElement as HTMLElement;

        viewport.renderedRangeStream
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe((range) => {
                void this.itemIcons.loadVisible(
                    this.paginatedItems(),
                    range.start,
                    range.end,
                );
            });

        if (typeof ResizeObserver !== 'undefined') {
            this.viewportResizeObserver = new ResizeObserver(() => {
                this.syncViewportWidth(viewportEl);
            });
            this.viewportResizeObserver.observe(viewportEl);
        }

        // Ensure the viewport calculates its initial range.
        queueMicrotask(() => {
            viewport.checkViewportSize();
            this.syncViewportWidth(viewportEl);
        });
    }

    onViewportScroll(): void {
        const viewportEl = this.itemsViewport?.elementRef.nativeElement as
            | HTMLElement
            | undefined;
        if (!viewportEl) return;

        this.latestHorizontalScrollLeft = viewportEl.scrollLeft;

        // Avoid hammering signal updates during trackpad scrolling.
        if (this.pendingHorizontalRaf) return;

        this.pendingHorizontalRaf = requestAnimationFrame(() => {
            this.pendingHorizontalRaf = 0;
            this.horizontalScrollLeft.set(this.latestHorizontalScrollLeft);
        });
    }

    private syncViewportWidth(viewportEl: HTMLElement): void {
        const nextWidth = Math.floor(viewportEl.clientWidth);
        if (nextWidth > 0 && nextWidth !== this.viewportWidthPx()) {
            this.viewportWidthPx.set(nextWidth);
        }
    }

    private scheduleViewportRefresh(): void {
        if (this.pendingViewportCheckRaf) {
            cancelAnimationFrame(this.pendingViewportCheckRaf);
        }

        this.pendingViewportCheckRaf = requestAnimationFrame(() => {
            this.pendingViewportCheckRaf = 0;
            this.itemsViewport?.checkViewportSize();
        });
    }

    private scrollViewportToTop(): void {
        this.itemsViewport?.scrollToIndex(0);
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
    }

    /** Handle search input */
    onSearch(term: string): void {
        this.searchTerm.set(term);
        this.itemService.setSearchTerm(term);
        // T077: Reset pagination to page 1 on search
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        this.scrollViewportToTop();
        this.scheduleViewportRefresh();
    }

    /** Handle itemType filter change from the filter bar */
    onItemTypeFilterChange(): void {
        // T077: Reset pagination to page 1 on filter change
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
    }

    /** Clear all filters */
    onClearFilters(): void {
        this.searchTerm.set('');
        this.scrollViewportToTop();
        this.scheduleViewportRefresh();
    }

    /** Handle column header click - cycle through sort states */
    onColumnClick(columnKey: string): void {
        this.itemService.setSortState(
            getNextSortState(this.sortState(), columnKey),
        );
        // T078: Reset pagination to page 1 on sort change
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
    }

    /** Get sort direction for a column */
    getColumnSortDirection(columnKey: string): 'asc' | 'desc' | null {
        const current = this.sortState();
        return current.columnKey === columnKey ? current.direction : null;
    }

    /** Scroll to top after a refresh from the filter bar */
    onRefreshComplete(): void {
        this.scrollViewportToTop();
        this.scheduleViewportRefresh();
    }

    /** Handle page size dropdown change */
    onPageSizeChange(newSize: number): void {
        this.pagination.update((p) => ({
            ...p,
            pageSize: newSize,
            currentPage: 1, // Reset to page 1
        }));
        localStorage.setItem('items-page-size', String(newSize));
        this.scrollViewportToTop();
        this.itemsViewport?.checkViewportSize();
    }

    /** Get cached icon URL for an item */
    getItemIconUrl(item: GenericItem): string {
        return this.itemIcons.getIconUrl(item);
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
        this.scrollViewportToTop();
        this.itemsViewport?.checkViewportSize();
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
