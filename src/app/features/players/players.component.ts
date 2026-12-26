import {
    Component,
    inject,
    OnInit,
    computed,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';

import { LucideDynamicIcon } from '@lucide/angular';
import {
    TranslocoDirective,
    TranslocoPipe,
    TranslocoService,
} from '@jsverse/transloco';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import {
    Player,
    PlayerFilter,
    PlayerSortField,
    PlayerDatabase,
    PlayerColumnKey,
} from '../../shared/models/player.models';
import { PlayerService, PlayerServiceError } from './services/player.service';
import { SettingsService } from '../../core/services/settings.service';
import { PLAYER_COLUMNS } from './player-columns';
import { ScrollingModeService } from '../shared/services/scrolling-mode.service';
import {
    EmptyStateComponent,
    PageHeaderComponent,
} from '../../shared/components';
import { HighlightPipe } from '../../shared/pipes/highlight.pipe';

/**
 * Players list component with filtering, sorting, and database switching
 */
@Component({
    selector: 'app-players',
    standalone: true,
    imports: [
        LucideDynamicIcon,
        TranslocoDirective,
        TranslocoPipe,
        EmptyStateComponent,
        PageHeaderComponent,
        HighlightPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './players.component.html',
})
export class PlayersComponent implements OnInit {
    private playerService = inject(PlayerService);
    private settingsService = inject(SettingsService);
    private translocoService = inject(TranslocoService);
    private scrollingModeService = inject(ScrollingModeService);

    // Use signals directly from service (refactored to Signal pattern)
    readonly players = this.playerService.playersSig;
    readonly loading = this.playerService.loadingSig;
    readonly error = this.playerService.errorSig;
    readonly currentPage = this.playerService.currentPageSig;
    readonly hasNextPage = this.playerService.hasNextPageSig;
    readonly hasPreviousPage = this.playerService.hasPreviousPageSig;

    // Available databases — single-database model only (upstream rwr_stats
    // serves one database per query; there is no "all databases" endpoint)
    databases: PlayerDatabase[] = ['invasion', 'pacific', 'prereset_invasion'];

    // Page size options
    pageSizeOptions = [20, 50, 100];

    // Column configuration
    columns = PLAYER_COLUMNS;

    // Local component state with signals
    selectedDatabase = signal<PlayerDatabase>('invasion');
    filter = signal<PlayerFilter>({});
    searchInput = signal<string>(''); // input value only — no live requests
    sortField = signal<PlayerSortField>('score');
    pageSize = signal<number>(20);
    // SID proximity mode: anchored on a player, pages slide a window over the
    // full ranked list instead of jumping to page numbers
    sidAnchor = signal<string | null>(null);
    private sidWindowStart = signal<number>(0);
    // Clipboard feedback for the share card button
    shareState = signal<'idle' | 'busy' | 'copied' | 'failed'>('idle');
    // Frontend-only inspector selection (derives from the loaded slice)
    selectedPlayerId = signal<string | null>(null);

    // Computed state
    readonly isTableOnlyMode = computed(() =>
        this.scrollingModeService.isTableOnlyMode(),
    );

    readonly hasError = computed(() => this.error() !== null);

    readonly errorKey = computed(
        () => `players.errors.${this.error()?.code ?? 'unknown'}`,
    );

    readonly errorFromCache = computed(() => this.error()?.fromCache === true);

    readonly errorDetail = computed(() => this.error()?.message ?? '');

    readonly isInSidMode = computed(() => this.sidAnchor() !== null);

    /**
     * Number of table columns currently rendered — the sticky pair plus the
     * action column and every visible middle column; used for the SID
     * banner row's colspan
     */
    readonly sidColspan = computed(() => {
        const visibleMiddle = this.columns.filter(
            (c) =>
                c.key !== 'rowNumber' &&
                c.key !== 'username' &&
                c.key !== 'action' &&
                this.isColumnVisible(c.key),
        ).length;
        return visibleMiddle + 3;
    });

    /** Player shown in the share-card modal (null = closed) */
    shareTarget = signal<Player | null>(null);

    readonly hasActiveSearch = computed(() => !!this.filter().search);

    readonly isFavoritesOnly = computed(() => !!this.filter().isFavorite);

    filteredPlayers = computed(() => {
        const allPlayers = this.players();
        const currentFilter = this.filter();
        const currentSortField = this.sortField();

        // Inline filtering
        let filtered = allPlayers;
        if (currentFilter.search) {
            const search = currentFilter.search.toLowerCase();
            filtered = filtered.filter((p) =>
                p.username.toLowerCase().includes(search),
            );
        }
        if (currentFilter.isFavorite) {
            filtered = filtered.filter((p) =>
                this.settingsService.isFavorite(p.id, 'player'),
            );
        }

        // Inline sorting (descending only — the upstream rwr_stats table
        // carries no ascending direction; re-clicking the active field
        // resets to score instead of flipping direction)
        const sorted = [...filtered].sort((a, b) => {
            switch (currentSortField) {
                case 'username':
                    return b.username.localeCompare(a.username);
                case 'kills':
                    return b.kills - a.kills;
                case 'deaths':
                    return b.deaths - a.deaths;
                case 'kd':
                    return b.kd - a.kd;
                case 'timePlayed':
                    return b.timePlayed - a.timePlayed;
                case 'score':
                    return b.score - a.score;
                default:
                    return 0;
            }
        });

        return sorted;
    });

    ngOnInit() {
        this.searchInput.set(this.filter().search ?? '');
        this.loadData();
    }

    toggleScrollingMode(): void {
        const newMode = this.isTableOnlyMode() ? 'full-page' : 'table-only';
        this.scrollingModeService.setMode(newMode);
    }

    /**
     * Load players from API
     */
    loadData(page: number = 1) {
        this.playerService
            .fetchPlayers(
                this.selectedDatabase(),
                page,
                this.pageSize(),
                this.sortField(),
                this.filter().search || '',
            )
            .subscribe({
                error: (err) => console.error('Failed to load players:', err),
            });
    }

    /**
     * Handle database change — resets search, SID window and paging
     */
    onDatabaseChange(event: Event) {
        const value = (event.target as HTMLSelectElement).value;
        this.selectedDatabase.set(value as PlayerDatabase);
        this.sidAnchor.set(null);
        this.sidWindowStart.set(0);
        this.selectedPlayerId.set(null);
        this.filter.update((f) => ({ ...f, search: undefined }));
        this.searchInput.set('');
        this.loadData(1);
    }

    /**
     * Search fires on Enter or button click only (upstream rwr_stats is a
     * page-level HTML query; the input event never triggers a request)
     */
    onSearchKeydown(event: KeyboardEvent) {
        if (event.key === 'Enter') {
            event.preventDefault();
            this.applySearch();
        }
    }

    /**
     * Handle search button click
     */
    onSearchClick() {
        this.applySearch();
    }

    /**
     * Mirror the input value into the signal for the clear button and
     * placeholder styling — this never issues a request
     */
    onSearchInput(event: Event): void {
        this.searchInput.set((event.target as HTMLInputElement).value);
    }

    /**
     * Clear the search box and re-query the unfiltered list
     */
    clearSearch() {
        this.searchInput.set('');
        this.filter.update((f) => ({ ...f, search: undefined }));
        this.sidAnchor.set(null);
        this.loadData(1);
    }

    private applySearch(): void {
        const search = this.searchInput().trim();
        this.filter.update((f) => ({
            ...f,
            search: search || undefined,
        }));
        this.sidAnchor.set(null);
        this.loadData(1);
    }

    /**
     * Enter SID proximity mode anchored on a player from the current list
     */
    enterSidMode(username: string): void {
        this.sidAnchor.set(username);
        this.sidWindowStart.set(0);
        this.loadData(1);
    }

    /**
     * Open the share-card modal for a player
     */
    openShareCard(player: Player): void {
        this.shareTarget.set(player);
        this.shareState.set('idle');
    }

    closeShareCard(): void {
        this.shareTarget.set(null);
    }

    exitSidMode(): void {
        this.sidAnchor.set(null);
        this.sidWindowStart.set(0);
        this.loadData(1);
    }

    /**
     * Favorites toggle — client-side over the loaded page(s)
     */
    onFavoritesToggleChange(event: Event) {
        const checked = (event.target as HTMLInputElement).checked;
        this.filter.update((f) => ({ ...f, isFavorite: checked || undefined }));
    }

    /**
     * Sort clicks stay on descending semantics: re-clicking the active field
     * resets to score (no ascending direction exists upstream)
     */
    onSortChange(field: PlayerSortField) {
        this.sortField.update((currentField) =>
            currentField === field ? 'score' : field,
        );
        this.sidAnchor.set(null);
        this.loadData(1);
    }

    /**
     * Handle page size change
     */
    onPageSizeChange(event: Event) {
        const value = (event.target as HTMLSelectElement).value;
        this.pageSize.set(parseInt(value, 10));
        this.sidWindowStart.set(0);
        this.loadData(1);
    }

    /**
     * Toggle favorite status
     */
    async onToggleFavorite(player: Player) {
        await this.settingsService.toggleFavorite(player.id, 'player');
    }

    /**
     * Check if player is favorited
     */
    isFavorite(playerId: string): boolean {
        return this.settingsService.isFavorite(playerId, 'player');
    }

    /**
     * Refresh player list (bypasses the local cache)
     */
    onRefresh() {
        this.playerService.clearCache(this.selectedDatabase());
        this.loadData(this.currentPage());
    }

    /**
     * Navigate to previous page. In SID mode this slides the proximity
     * window over the anchored player's neighborhood.
     */
    onPreviousPage() {
        if (this.sidAnchor() !== null) {
            this.sidWindowStart.update((start) =>
                Math.max(0, start - this.pageSize()),
            );
            return;
        }
        const current = this.currentPage();
        if (current > 1) {
            this.loadData(current - 1);
        }
    }

    /**
     * Navigate to next page (SID mode slides the window forward)
     */
    onNextPage() {
        if (this.sidAnchor() !== null) {
            this.sidWindowStart.update((start) => start + this.pageSize());
            return;
        }
        const current = this.currentPage();
        if (this.hasNextPage()) {
            this.loadData(current + 1);
        }
    }

    /**
     * The page slice on screen: plain cursor pages normally, the SID window
     * (anchored ±pageSize rows) while SID proximity mode is active
     */
    readonly visiblePlayers = computed(() => {
        const anchor = this.sidAnchor();
        if (anchor === null) {
            return this.filteredPlayers();
        }
        const anchorIndex = this.filteredPlayers().findIndex(
            (p) => p.username === anchor,
        );
        if (anchorIndex === -1) {
            return [];
        }
        return this.filteredPlayers().slice(
            this.sidWindowIndex(anchorIndex),
            this.sidWindowIndex(anchorIndex) + this.pageSize(),
        );
    });

    /**
     * First row index of the SID proximity window: defaults to ten rows
     * above the anchor, clamped to the fetched list
     */
    private sidWindowIndex(anchorIndex: number): number {
        const wanted = this.sidWindowStart() || Math.max(0, anchorIndex - 10);
        const max = Math.max(
            0,
            this.filteredPlayers().length - this.pageSize(),
        );
        return Math.max(0, Math.min(wanted, max));
    }

    readonly sidHasPrevious = computed(() => this.sidWindowStart() > 0);

    readonly sidHasNext = computed(() => {
        const anchor = this.sidAnchor();
        if (anchor === null) return false;
        const anchorIndex = this.filteredPlayers().findIndex(
            (p) => p.username === anchor,
        );
        if (anchorIndex === -1) return false;
        return (
            this.sidWindowIndex(anchorIndex) + this.pageSize() <
            this.filteredPlayers().length
        );
    });

    /** First absolute row number shown in the SID window */
    readonly sidWindowFrom = computed(() => {
        const anchor = this.sidAnchor();
        if (anchor === null) return 0;
        const anchorIndex = this.filteredPlayers().findIndex(
            (p) => p.username === anchor,
        );
        if (anchorIndex === -1) return 0;
        return this.sidWindowIndex(anchorIndex) + 1;
    });

    readonly sidWindowTo = computed(
        () => this.sidWindowFrom() + this.visiblePlayers().length - 1,
    );

    readonly sidAnchorMissing = computed(() => {
        const anchor = this.sidAnchor();
        return (
            anchor !== null &&
            this.players().length > 0 &&
            !this.players().some((p) => p.username === anchor)
        );
    });

    /** Player displayed in the right-hand inspector panel (frontend-only) */
    readonly selectedPlayer = computed<Player | null>(() => {
        const list = this.visiblePlayers();
        const id = this.selectedPlayerId();
        return list.find((p) => p.id === id) ?? list[0] ?? null;
    });

    onSelectPlayer(player: Player): void {
        this.selectedPlayerId.set(player.id);
    }

    getKdTagClass(kd: number): string {
        if (kd >= 1.5) return 'tag-ok';
        if (kd >= 1.0) return 'tag-warn';
        return 'tag-err';
    }

    /**
     * Build the share-card text summary for a player
     */
    buildShareText(player: Player): string {
        return this.translocoService.translate('players.share_text', {
            username: player.username,
            db: this.getDatabaseLabel(this.selectedDatabase()),
            kd: player.kd.toFixed(2),
            kills: player.kills,
            deaths: player.deaths,
            xp: player.rankProgression ?? 0,
            time: player.timePlayedFormatted,
        });
    }

    /**
     * Copy the share card to the clipboard, tracking transient state
     */
    async onShareCard(player: Player): Promise<void> {
        if (this.shareState() === 'busy') return;
        this.shareState.set('busy');
        try {
            await writeText(this.buildShareText(player));
            this.shareState.set('copied');
        } catch (error) {
            console.error('Failed to copy share card:', error);
            this.shareState.set('failed');
        }
        setTimeout(() => this.shareState.set('idle'), 2000);
    }

    /**
     * Get database display label
     */
    getDatabaseLabel(db: PlayerDatabase): string {
        const keyMap: Record<PlayerDatabase, string> = {
            invasion: 'players.db_invasion',
            pacific: 'players.db_pacific',
            prereset_invasion: 'players.db_prereset',
        };
        const key = keyMap[db] || db;
        return this.translocoService.translate(key);
    }

    /**
     * Get page size display label
     */
    getPageSizeLabel(size: number): string {
        const keyMap: Record<number, string> = {
            20: 'players.page_size_20',
            50: 'players.page_size_50',
            100: 'players.page_size_100',
        };
        const key = keyMap[size] || `${size}`;
        return this.translocoService.translate(key);
    }

    /**
     * Check if a column is visible
     */
    isColumnVisible(key: PlayerColumnKey): boolean {
        return this.settingsService.isPlayerColumnVisible(key);
    }

    /**
     * Toggle column visibility
     */
    async toggleColumn(key: PlayerColumnKey): Promise<void> {
        await this.settingsService.togglePlayerColumn(key);
    }

    /**
     * Get column alignment class
     */
    getColumnAlignment(alignment: 'left' | 'center' | 'right'): string {
        switch (alignment) {
            case 'center':
                return 'text-center';
            case 'right':
                return 'text-right';
            default:
                return 'text-left';
        }
    }

    /**
     * Check if a column is sortable
     */
    isColumnSortable(key: PlayerColumnKey): boolean {
        const sortableFields: PlayerSortField[] = [
            'username',
            'kills',
            'deaths',
            'kd',
            'timePlayed',
            'score',
        ];
        return sortableFields.includes(key as PlayerSortField);
    }

    /**
     * Handle column sort change (safe wrapper for template)
     */
    onColumnSort(key: PlayerColumnKey): void {
        if (this.isColumnSortable(key)) {
            this.onSortChange(key as PlayerSortField);
        }
    }
}
