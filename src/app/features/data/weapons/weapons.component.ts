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
import { WeaponService } from './services/weapon.service';
import { WeaponIconCacheService } from './services/weapon-icon-cache.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { Weapon } from '../../../shared/models/weapons.models';
import {
    WEAPON_COLUMNS,
    getColumnWidthPx,
    getNextSortState,
    getTableWidthPx,
    getVisibleColumnsForDisplay,
} from './weapon-columns';
import { GameTranslationService } from '../../../shared/services/game-translation.service';
import type { PaginationState } from '../../../shared/models/common.models';
import {
    EmptyStateComponent,
    PaginationComponent,
} from '../../../shared/components';
import { HighlightPipe } from '../../../shared/pipes/highlight.pipe';
import { WeaponFilterBarComponent } from './weapon-filter-bar.component';
import { WeaponDetailPanelComponent } from './weapon-detail-panel.component';

/**
 * Weapons table component with search, filters, and column visibility
 * Feature: 001-weapons-directory-scanner
 * Uses Angular v20 Signals pattern
 */
@Component({
    selector: 'app-weapons',
    imports: [
        TranslocoPipe,
        LucideDynamicIcon,
        ScrollingModule,
        EmptyStateComponent,
        PaginationComponent,
        HighlightPipe,
        WeaponFilterBarComponent,
        WeaponDetailPanelComponent,
    ],
    templateUrl: './weapons.component.html',
    styleUrl: './weapons.component.scss',
    changeDetection: ChangeDetectionStrategy.Eager,
    providers: [WeaponIconCacheService],
})
export class WeaponsComponent implements AfterViewInit {
    private weaponService = inject(WeaponService);
    private directoryService = inject(DirectoryService);
    private transloco = inject(TranslocoService);
    private weaponIcons = inject(WeaponIconCacheService);
    private translationService = inject(GameTranslationService);
    private destroyRef = inject(DestroyRef);

    @ViewChild('weaponsViewport')
    private weaponsViewport?: CdkVirtualScrollViewport;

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

    trackByWeaponId = (_: number, weapon: Weapon) => weapon.id;

    // Readonly signals from service
    readonly weapons = this.weaponService.filteredWeapons;
    readonly loading = this.weaponService.loadingSig;
    readonly error = this.weaponService.errorSig;
    readonly visibleColumns = this.weaponService.visibleColumnsSig;
    readonly sortState = this.weaponService.sortStateSig;

    // UI state signals
    searchTerm = signal<string>('');
    readonly selectedWeapon = signal<Weapon | null>(null);

    // NEW: Detail view side panel state
    readonly isDetailPanelOpen = signal<boolean>(false);

    // T056: Pagination state signal (100 items per page)
    readonly pagination = signal<
        Pick<PaginationState, 'currentPage' | 'pageSize'>
    >({
        currentPage: 1,
        pageSize: 100,
    });

    // Table columns
    readonly columns = WEAPON_COLUMNS;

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

    // T013: Track loading state for icons: weapon.key -> boolean
    readonly loadingIcons = this.weaponIcons.loadingIcons;

    // Bug fix: Track if we've already attempted loading to avoid duplicate load attempts
    private hasAttemptedLoad = signal<boolean>(false);

    // Computed signals
    readonly weaponCount = computed(() => this.weapons().length);
    readonly hasError = computed(() => this.error() !== null);

    // T057: Pagination computed signals
    readonly totalItems = computed(() => this.weapons().length);
    readonly totalPages = computed(
        () => Math.ceil(this.totalItems() / this.pagination().pageSize) || 1,
    );

    // T058: Paginated weapons signal (only render current page)
    readonly paginatedWeapons = computed(() => {
        const filtered = this.weapons();
        const { currentPage, pageSize } = this.pagination();
        const start = (currentPage - 1) * pageSize;
        const end = start + pageSize;
        return filtered.slice(start, end);
    });

    constructor() {
        // Migrate localStorage preferences from 'classTag' to 'tag'
        const saved = this.weaponService.getColumnVisibility();
        const migrated = saved.map((col) => {
            if (col.columnId === 'classTag') {
                return { ...col, columnId: 'tag' };
            }
            return col;
        });
        this.weaponService.setColumnVisibility(migrated);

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
        const savedPageSize = localStorage.getItem('weapons-page-size');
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

        // Bug fix: Auto-load weapons when valid directories become available after initialization
        effect(() => {
            // Ensure DirectoryService initialization is kicked off (it is idempotent).
            void this.directoryService.ensureInitialized();

            const roots = this.directoryService.getCombinedScanRoots();
            const scanState = this.directoryService.scanProgressSig().state;
            const hasAttempted = this.hasAttemptedLoad();
            const hasWeapons = this.weaponService.weaponsSig().length > 0;

            // Only trigger load when:
            // 1. At least one scan root exists (game install dir OR extra scan dirs)
            // 2. Not currently running a multi-directory scan (avoid races/duplicate scans)
            // 3. Haven't attempted loading yet
            // 4. No weapons loaded yet
            if (
                roots.length > 0 &&
                scanState !== 'scanning' &&
                !hasAttempted &&
                !hasWeapons
            ) {
                console.log(
                    '[WeaponsComponent] Auto-loading weapons on component mount...',
                );
                this.hasAttemptedLoad.set(true);
                this.loadWeapons();
            }
        });

        effect(() => {
            this.paginatedWeapons().length;
            this.loading();
            this.scheduleViewportRefresh();
        });
    }

    ngAfterViewInit(): void {
        const viewport = this.weaponsViewport;
        if (!viewport) return;
        const viewportEl = viewport.elementRef.nativeElement as HTMLElement;

        viewport.renderedRangeStream
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe((range) => {
                void this.weaponIcons.loadVisible(
                    this.paginatedWeapons(),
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

        queueMicrotask(() => {
            viewport.checkViewportSize();
            this.syncViewportWidth(viewportEl);
        });
    }

    onViewportScroll(): void {
        const viewportEl = this.weaponsViewport?.elementRef.nativeElement as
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
            this.weaponsViewport?.checkViewportSize();
        });
    }

    private scrollViewportToTop(): void {
        this.weaponsViewport?.scrollToIndex(0);
    }

    /** Load weapons from game directory */
    async loadWeapons(): Promise<void> {
        // Bug fix: Skip loading if weapons are already loaded
        // Only load on first visit or when directories change
        if (this.weapons().length > 0) {
            console.log(
                '[WeaponsComponent] Weapons already loaded, skipping...',
            );
            return;
        }

        const roots = this.directoryService.getCombinedScanRoots();

        if (roots.length === 0) {
            // Bug fix: Don't set error if directories are still being validated or if service is not initialized yet
            const isAnyValidating = this.directoryService.isAnyValidatingSig();
            const initialized = this.directoryService.initializedSig();
            if (isAnyValidating || !initialized) {
                console.log(
                    '[WeaponsComponent] Waiting for valid directories to become available...',
                );
                return;
            }
            const errorMsg = this.transloco.translate(
                'weapons.errors.noGamePath',
            );
            this.weaponService['error'].set(errorMsg);
            return;
        }

        await this.weaponService.batchScanWeapons(roots);

        this.scrollViewportToTop();
        this.scheduleViewportRefresh();
    }

    /** Handle search input */
    onSearch(term: string): void {
        this.searchTerm.set(term || '');
        this.weaponService.setSearchTerm(term || '');
        // T066: Reset pagination to page 1 on search
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        this.scrollViewportToTop();
        this.scheduleViewportRefresh();
    }

    /** Handle tag filter change from the filter bar */
    onTagFilterChange(): void {
        // T067: Reset pagination to page 1 on filter change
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
        this.weaponService.setSortState(
            getNextSortState(this.sortState(), columnKey),
        );
        // T068: Reset pagination to page 1 on sort change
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
        localStorage.setItem('weapons-page-size', String(newSize));
        this.scrollViewportToTop();
        this.weaponsViewport?.checkViewportSize();
    }

    /** NEW: Select weapon and show side panel */
    selectWeapon(weapon: Weapon): void {
        this.selectedWeapon.set(weapon);
        this.isDetailPanelOpen.set(true);
    }

    /** NEW: Close detail side panel */
    closeDetailPanel(): void {
        this.isDetailPanelOpen.set(false);
        this.selectedWeapon.set(null);
    }

    /** NEW: Select next weapon for keyboard navigation */
    selectNext(): void {
        const current = this.selectedWeapon();
        if (!current) return;

        const weapons = this.paginatedWeapons();
        const index = weapons.findIndex((w) => w.key === current.key);
        const next = weapons[index + 1];
        if (next) {
            this.selectWeapon(next);
        }
    }

    /** NEW: Select previous weapon for keyboard navigation */
    selectPrevious(): void {
        const current = this.selectedWeapon();
        if (!current) return;

        const weapons = this.paginatedWeapons();
        const index = weapons.findIndex((w) => w.key === current.key);
        if (index <= 0) return;
        const previous = weapons[index - 1];
        if (previous) {
            this.selectWeapon(previous);
        }
    }

    /** Open weapon file in default editor */
    async onOpenInEditor(weapon: Weapon): Promise<void> {
        try {
            await invoke('open_file_in_editor', {
                filePath: weapon.sourceFile,
            });
        } catch (error) {
            console.error('Failed to open file:', error);
            const errorMsg = this.transloco.translate(
                'weapons.errors.openFileFailed',
                {
                    file: weapon.filePath,
                },
            );
            this.weaponService['error'].set(errorMsg);
        }
    }

    /** Copy file path to clipboard */
    async onCopyPath(weapon: Weapon): Promise<void> {
        try {
            await navigator.clipboard.writeText(weapon.sourceFile);
        } catch (error) {
            console.error('Failed to copy path:', error);
            const errorMsg = this.transloco.translate(
                'weapons.errors.copyPathFailed',
                {
                    file: weapon.filePath,
                },
            );
            this.weaponService['error'].set(errorMsg);
        }
    }

    /** T004: Get cached icon URL for a weapon */
    getWeaponIconUrl(weapon: Weapon): string {
        return this.weaponIcons.getIconUrl(weapon);
    }

    /** T004: Handle image load error */
    onWeaponImageError(): void {
        // Image loading failed - silently ignore
    }

    /** T063: Handle page changes */
    onPageChange(page: number): void {
        this.pagination.update((p) => ({ ...p, currentPage: page }));
        this.scrollViewportToTop();
        this.weaponsViewport?.checkViewportSize();
    }

    /** T065: Get display range for pagination stats */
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
