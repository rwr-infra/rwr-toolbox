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
import { WeaponService } from './services/weapon.service';
import { WeaponIconCacheService } from './services/weapon-icon-cache.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { ScrollingModeService } from '../../shared/services/scrolling-mode.service';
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
        EmptyStateComponent,
        PaginationComponent,
        HighlightPipe,
        WeaponFilterBarComponent,
        WeaponDetailPanelComponent,
    ],
    templateUrl: './weapons.component.html',
    styleUrl: './weapons.component.scss',
    changeDetection: ChangeDetectionStrategy.OnPush,
    providers: [WeaponIconCacheService],
})
export class WeaponsComponent implements AfterViewInit {
    private injector = inject(Injector);
    private weaponService = inject(WeaponService);
    private directoryService = inject(DirectoryService);
    private scrollingModeService = inject(ScrollingModeService);
    private transloco = inject(TranslocoService);
    private weaponIcons = inject(WeaponIconCacheService);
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
    readonly weapons = this.weaponService.filteredWeapons;
    readonly loading = this.weaponService.loadingSig;
    readonly error = this.weaponService.errorSig;
    readonly visibleColumns = this.weaponService.visibleColumnsSig;
    readonly sortState = this.weaponService.sortStateSig;

    // UI state signals
    searchTerm = signal<string>('');
    readonly highlightQuery = computed(() => this.searchTerm().trim());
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
            this.weaponIcons.resetGeneration();
            this.rowObserver?.disconnect();
            this.rowObserver = undefined;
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

            const initialized = this.directoryService.initializedSig();
            const roots = this.directoryService.getCombinedScanRoots();
            const scanState = this.directoryService.scanProgressSig().state;
            const hasAttempted = this.hasAttemptedLoad();
            const hasWeapons = this.weaponService.weaponsSig().length > 0;

            // Only trigger load when:
            // 1. DirectoryService initialization (including Workshop discovery) finished
            // 2. At least one scan root exists (game install dir, extra dirs, or Workshop)
            // 3. Not currently running a multi-directory scan (avoid races/duplicate scans)
            // 4. Haven't attempted loading yet
            // 5. No weapons loaded yet
            if (
                initialized &&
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
            const isLoading = this.weaponService.loadingSig();
            if (isLoading && !this.wasLoading) {
                this.weaponIcons.clearMissing();
            }
            this.wasLoading = isLoading;
        });

        effect(() => {
            this.paginatedWeapons();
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
        this.weaponIcons.resetGeneration();
        const generation = this.weaponIcons.currentGeneration();
        this.rowObserver?.disconnect();
        this.rowObserver = undefined;

        const weapons = this.paginatedWeapons();
        const rows = this.tableRows?.toArray() ?? [];
        if (weapons.length === 0 || rows.length === 0) {
            return;
        }

        if (typeof IntersectionObserver === 'undefined') {
            void this.weaponIcons.loadItems(weapons, generation);
            return;
        }

        const root = this.tableScrollContainer?.nativeElement ?? null;

        this.rowObserver = new IntersectionObserver(
            (entries, observer) => {
                const pairs: Array<{ el: HTMLElement; weapon: Weapon }> = [];
                for (const entry of entries) {
                    if (!entry.isIntersecting) continue;
                    const el = entry.target as HTMLElement;
                    const index = Number(el.dataset['rowIndex']);
                    const weapon = weapons[index];
                    if (!weapon) {
                        observer.unobserve(el);
                        continue;
                    }
                    if (this.weaponIcons.getIconUrl(weapon)) {
                        continue;
                    }
                    pairs.push({ el, weapon });
                }
                if (pairs.length > 0) {
                    void this.weaponIcons
                        .loadItems(
                            pairs.map((p) => p.weapon),
                            generation,
                        )
                        .then(() => {
                            if (
                                generation !==
                                this.weaponIcons.currentGeneration()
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

        if (!this.destroyRef.destroyed) {
            this.scrollTableToTop();
        }
    }

    /** Handle search input */
    onSearch(term: string): void {
        this.searchTerm.set(term || '');
        this.weaponService.setSearchTerm(term || '');
        // T066: Reset pagination to page 1 on search
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
        // Keep the search input visible while typing in full-page mode.
        if (this.isTableOnlyMode()) {
            this.scrollTableToTop();
        }
    }

    isWeaponIconLoading(weapon: Weapon): boolean {
        return this.weaponIcons.isLoading(weapon);
    }

    /** Handle tag filter change from the filter bar */
    onTagFilterChange(): void {
        // T067: Reset pagination to page 1 on filter change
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
        this.weaponService.setSortState(
            getNextSortState(this.sortState(), columnKey),
        );
        // T068: Reset pagination to page 1 on sort change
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
        this.weaponIcons.clearMissing();
        this.scrollTableToTop();
    }

    /** Handle page size dropdown change */
    onPageSizeChange(newSize: number): void {
        this.pagination.update((p) => ({
            ...p,
            pageSize: newSize,
            currentPage: 1, // Reset to page 1
        }));
        localStorage.setItem('weapons-page-size', String(newSize));
        this.scrollTableToTop();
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

    /** T004: Handle image load error by dropping failed URL so re-entry retries. */
    onWeaponImageError(weapon: Weapon): void {
        this.weaponIcons.invalidateIcon(weapon);
    }

    /** T063: Handle page changes */
    onPageChange(page: number): void {
        this.pagination.update((p) => ({ ...p, currentPage: page }));
        this.scrollTableToTop();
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
