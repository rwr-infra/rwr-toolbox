import {
    Component,
    inject,
    OnInit,
    OnDestroy,
    computed,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';
import { finalize } from 'rxjs/operators';
import type { Subscription } from 'rxjs';

import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective, TranslocoPipe } from '@jsverse/transloco';
import {
    Server,
    ServerFilter,
    ServerSort,
    ServerSortField,
    ServerColumnKey,
    ServerType,
} from '../../shared/models/server.models';
import { PaginationState } from '../../shared/models/common.models';
import { ServerService } from './services/server.service';
import {
    ShellStateService,
    SelectedServerSummary,
} from '../../core/services/shell-state.service';
import { PingService } from '../../core/services/ping.service';
import { SettingsService } from '../../core/services/settings.service';
import { SERVER_COLUMNS } from './server-columns';
import { getCapacityBadgeClass, getCapacityTitle } from './server-capacity';
import { getServerType } from './server-type';
import { ScrollingModeService } from '../shared/services/scrolling-mode.service';
import { buildSteamLaunchArgsText } from '../settings/services/steam-launch.constants';
import {
    EmptyStateComponent,
    MapPreviewModalComponent,
    PageHeaderComponent,
    PaginationComponent,
    PingCellComponent,
} from '../../shared/components';
import type { MapPreviewTarget } from '../../shared/services/map-preview.service';
import { HighlightPipe } from '../../shared/pipes/highlight.pipe';

/**
 * Servers list component with filtering, sorting, pagination, and ping functionality
 */
@Component({
    selector: 'app-servers',
    standalone: true,
    imports: [
        LucideDynamicIcon,
        TranslocoDirective,
        TranslocoPipe,
        EmptyStateComponent,
        MapPreviewModalComponent,
        PageHeaderComponent,
        PaginationComponent,
        PingCellComponent,
        HighlightPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './servers.component.html',
})
export class ServersComponent implements OnInit, OnDestroy {
    private serverService = inject(ServerService);
    private pingService = inject(PingService);
    private settingsService = inject(SettingsService);
    private scrollingModeService = inject(ScrollingModeService);
    private shellState = inject(ShellStateService);

    // Use signals directly from services (refactored to Signal pattern)
    readonly servers = this.serverService.serversSig;
    readonly loading = this.serverService.loadingSig;
    readonly error = this.serverService.errorSig;
    // Use signal directly from PingService (refactored to Signal pattern)
    readonly pinging = this.pingService.pingingSig;

    // Local component state with signals
    filter = signal<ServerFilter>({});
    sort = signal<ServerSort>({ field: 'playerCount', direction: 'desc' });
    pagination = signal<Pick<PaginationState, 'currentPage' | 'pageSize'>>({
        currentPage: 1,
        pageSize: 100,
    });
    joinLaunchingServerId = signal<string | null>(null);
    joinErrorKey = signal<string | null>(null);
    selectedServerId = signal<string | null>(null);
    pingingServerIds = signal<Set<string>>(new Set());
    private batchPingingIds = signal<Set<string>>(new Set());
    readonly mapPreviewTarget = signal<MapPreviewTarget | null>(null);

    /** In-flight server list request; replaced on refresh, stopped on destroy. */
    private fetchSubscription: Subscription | null = null;
    private autoPingSubscription: Subscription | null = null;
    private batchPingGen = 0;
    private rowPingSubscriptions = new Map<string, Subscription>();

    // Column configuration
    columns = SERVER_COLUMNS;

    // Computed state
    filteredServers = computed(() => {
        const allServers = this.servers();
        const currentFilter = this.filter();
        const currentSort = this.sort();

        let filtered = this.serverService.filterServers(
            allServers,
            currentFilter,
        );
        filtered = this.serverService.sortServers(filtered, currentSort);

        return filtered;
    });

    // Computed pagination totals (derived from filtered servers)
    readonly isTableOnlyMode = computed(() =>
        this.scrollingModeService.isTableOnlyMode(),
    );

    totalItems = computed(() => this.filteredServers().length);
    totalPages = computed(
        () => Math.ceil(this.totalItems() / this.pagination().pageSize) || 1,
    );

    paginatedServers = computed(() => {
        const filtered = this.filteredServers();
        const { currentPage, pageSize } = this.pagination();

        const start = (currentPage - 1) * pageSize;
        const end = start + pageSize;

        return filtered.slice(start, end);
    });

    // Available options for filters
    countries = computed(() => {
        const servers = this.servers();
        return [...new Set(servers.map((s) => s.country))].sort();
    });

    maps = computed(() => {
        const servers = this.servers();
        return [...new Set(servers.map((s) => s.map))].sort();
    });

    ngOnInit() {
        // Register the shell contract before the first fetch so the top-left
        // primary CTA can join the selected server from any moment on.
        this.shellState.setIsServersRoute(true);
        this.shellState.registerJoinServerHandler(async (summary) => {
            await this.joinServer(summary.id, summary.address, summary.port);
        });
        this.loadData();
    }

    ngOnDestroy() {
        this.shellState.setIsServersRoute(false);
        this.shellState.setSelectedServer(null);
        this.shellState.setJoiningServer(false);
        this.shellState.registerJoinServerHandler(null);
        this.fetchSubscription?.unsubscribe();
        this.autoPingSubscription?.unsubscribe();
        this.rowPingSubscriptions.forEach((sub) => sub.unsubscribe());
        this.rowPingSubscriptions.clear();
    }

    toggleScrollingMode(): void {
        const newMode = this.isTableOnlyMode() ? 'full-page' : 'table-only';
        this.scrollingModeService.setMode(newMode);
    }

    /**
     * Load servers from API
     */
    loadData() {
        this.fetchSubscription?.unsubscribe();
        this.autoPingSubscription?.unsubscribe();
        this.shellState.setApiStatus('connecting');
        this.fetchSubscription = this.serverService.fetchServers().subscribe({
            next: (response) => {
                // A cached fallback response means the API is unreachable;
                // only a fresh fetch counts as "connected".
                this.shellState.setApiStatus(
                    response.fromCache ? 'error' : 'connected',
                    response.timestamp,
                );
                this.shellState.setTelemetryCounts({
                    serverCount: response.servers.length,
                    onlinePlayerCount: response.servers.reduce(
                        (sum, s) => sum + s.currentPlayers,
                        0,
                    ),
                });
                if (this.settingsService.settings().enablePing) {
                    this.onPingServers(false);
                }
            },
            error: (err) => {
                this.shellState.setApiStatus(
                    'error',
                    this.shellState.lastUpdatedAt(),
                );
                console.error('Failed to load servers:', err);
            },
        });
    }

    /**
     * Select (or deselect, when already selected) a server row and mirror
     * the selection to the app shell.
     */
    onSelectServer(server: Server): void {
        if (this.isSelected(server.id)) {
            this.selectedServerId.set(null);
            this.shellState.setSelectedServer(null);
            return;
        }
        this.selectedServerId.set(server.id);
        this.shellState.setSelectedServer({
            id: server.id,
            name: server.name,
            address: server.address,
            port: server.port,
            currentPlayers: server.currentPlayers,
            maxPlayers: server.maxPlayers,
        });
    }

    isSelected(serverId: string): boolean {
        return this.selectedServerId() === serverId;
    }

    onPreviewMap(server: Server, event?: Event): void {
        event?.stopPropagation();
        if (!server.mapId) return;
        this.mapPreviewTarget.set({
            mapName: server.map || server.mapId,
            mapId: server.mapId,
        });
    }

    closeMapPreview(): void {
        this.mapPreviewTarget.set(null);
    }

    /**
     * Handle filter changes
     */
    onFilterChange(newFilter: Partial<ServerFilter>) {
        this.filter.update((f) => ({ ...f, ...newFilter }));
        this.pagination.update((p) => ({ ...p, currentPage: 1 }));
    }

    /**
     * Handle country filter change
     */
    onCountryChange(event: Event) {
        const value = (event.target as HTMLSelectElement).value;
        this.onFilterChange({ country: value || undefined });
    }

    /**
     * Handle map filter change
     */
    onMapChange(event: Event) {
        const value = (event.target as HTMLSelectElement).value;
        this.onFilterChange({ map: value || undefined });
    }

    /**
     * Handle server type filter change
     */
    onServerTypeChange(event: Event) {
        const value = (event.target as HTMLSelectElement).value;
        this.onFilterChange({
            serverType: (value || undefined) as ServerFilter['serverType'],
        });
    }

    /**
     * Handle search input change
     */
    onSearchChange(event: Event) {
        const value = (event.target as HTMLInputElement).value;
        this.onFilterChange({ search: value || undefined });
    }

    /**
     * Handle favorites toggle change
     */
    onFavoritesToggleChange(event: Event) {
        const checked = (event.target as HTMLInputElement).checked;
        this.onFilterChange({ isFavorite: checked || undefined });
    }

    /**
     * Handle sort changes
     */
    onSortChange(field: ServerSortField) {
        this.sort.update((s) => {
            if (s.field === field) {
                return {
                    field,
                    direction: s.direction === 'asc' ? 'desc' : 'asc',
                };
            }
            return { field, direction: field === 'ping' ? 'asc' : 'desc' };
        });
    }

    /**
     * Handle page changes
     */
    onPageChange(page: number) {
        this.pagination.update((p) => ({ ...p, currentPage: page }));
        if (this.settingsService.settings().enablePing) {
            this.onPingServers(false);
        }
    }

    /**
     * Ping visible servers. Auto-ping passes `force = false` so rows already
     * measured in this session are skipped on route re-entry or page revisit;
     * the manual "Ping All" button passes `force = true`.
     */
    onPingServers(force = true) {
        // Cancel any previous page batch even when the new page needs 0 pings.
        this.autoPingSubscription?.unsubscribe();
        this.autoPingSubscription = null;

        const seen = new Set<string>();
        const serversToPing = this.paginatedServers()
            .filter((s) => Boolean(s.address && s.port))
            .filter((s) => {
                if (seen.has(s.id)) return false;
                seen.add(s.id);
                if (
                    !force &&
                    (this.serverService.hasPingResult(s.id) ||
                        this.isServerPinging(s.id))
                ) {
                    return false;
                }
                return true;
            })
            .map((s) => ({
                address: s.address,
                port: s.port,
            }));
        if (serversToPing.length === 0) {
            return;
        }

        const batchIds = serversToPing.map((s) => `${s.address}:${s.port}`);
        const requestGens = this.serverService.beginPingRequests(batchIds);
        const myBatchGen = ++this.batchPingGen;
        this.batchPingingIds.set(new Set(batchIds));
        this.autoPingSubscription = this.pingService
            .pingServersStream(serversToPing)
            .pipe(
                finalize(() => {
                    if (this.batchPingGen === myBatchGen) {
                        this.batchPingingIds.set(new Set());
                        this.autoPingSubscription = null;
                    }
                }),
            )
            .subscribe((result) => {
                if (this.batchPingGen === myBatchGen) {
                    this.batchPingingIds.update((prev) => {
                        if (!prev.has(result.address)) return prev;
                        const next = new Set(prev);
                        next.delete(result.address);
                        return next;
                    });
                }
                this.serverService.updateServerPings([result], requestGens);
            });
    }

    /**
     * Check whether a single server ping request is currently running
     */
    isServerPinging(serverId: string): boolean {
        return (
            this.pingingServerIds().has(serverId) ||
            this.batchPingingIds().has(serverId)
        );
    }

    /**
     * Ping a single server row
     */
    onPingServer(server: Server, event?: Event): void {
        event?.stopPropagation();
        if (
            !server.address ||
            !server.port ||
            this.isServerPinging(server.id)
        ) {
            return;
        }

        this.pingingServerIds.update((prev) => {
            const next = new Set(prev);
            next.add(server.id);
            return next;
        });

        const requestGens = this.serverService.beginPingRequests([server.id]);
        const sub = this.pingService
            .pingServer(server.address, server.port)
            .pipe(
                finalize(() => {
                    this.pingingServerIds.update((prev) => {
                        const next = new Set(prev);
                        next.delete(server.id);
                        return next;
                    });
                    this.rowPingSubscriptions.delete(server.id);
                }),
            )
            .subscribe((result) => {
                this.serverService.updateServerPings([result], requestGens);
            });
        this.rowPingSubscriptions.set(server.id, sub);
    }

    /**
     * Toggle favorite status
     */
    async onToggleFavorite(server: Server, event?: Event) {
        event?.stopPropagation();
        await this.settingsService.toggleFavorite(server.id, 'server');
    }

    /**
     * Check if server is favorited
     */
    isFavorite(serverId: string): boolean {
        return this.settingsService.isFavorite(serverId, 'server');
    }

    /**
     * Refresh server list
     */
    onRefresh() {
        this.serverService.clearCache();
        this.loadData();
    }

    /**
     * Open server URL in the system browser
     */
    async onOpenServerUrl(server: Server, event?: Event): Promise<void> {
        event?.stopPropagation();
        if (!server.steamLink) {
            return;
        }
        try {
            await openUrl(server.steamLink);
        } catch (error) {
            console.error('Failed to open server URL:', error);
        }
    }

    async onJoinServer(server: Server, event?: Event): Promise<void> {
        event?.stopPropagation();
        await this.joinServer(server.id, server.address, server.port);
    }

    /**
     * Launch the game and join the server. `serverId` keys the per-row
     * launching spinner; it equals `address:port` for list rows.
     */
    private async joinServer(
        serverId: string,
        address: string,
        port: number,
    ): Promise<void> {
        if (this.joinLaunchingServerId() !== null) {
            return;
        }
        const argsText = this.buildJoinArgs(address, port);
        if (!argsText) {
            this.joinErrorKey.set('settings.steamLaunch.errors.launchFailed');
            return;
        }

        this.joinErrorKey.set(null);
        this.joinLaunchingServerId.set(serverId);
        this.shellState.setJoiningServer(true);

        try {
            await invoke('steam_launch_rwr', { argsText });
        } catch (error) {
            const code = typeof error === 'string' ? error : 'unknown';
            if (code === 'steam_unavailable') {
                this.joinErrorKey.set(
                    'settings.steamLaunch.errors.steamUnavailable',
                );
            } else if (code === 'game_unavailable') {
                this.joinErrorKey.set(
                    'settings.steamLaunch.errors.gameUnavailable',
                );
            } else {
                this.joinErrorKey.set(
                    'settings.steamLaunch.errors.launchFailed',
                );
            }
            console.error('Failed to launch server join URL:', error);
        } finally {
            this.joinLaunchingServerId.set(null);
            this.shellState.setJoiningServer(false);
        }
    }

    /**
     * Check if a column is visible
     */
    isColumnVisible(key: ServerColumnKey): boolean {
        return this.settingsService.isServerColumnVisible(key);
    }

    /**
     * Toggle column visibility
     */
    toggleColumn(key: ServerColumnKey): void {
        // fire-and-forget (template doesn't await)
        void this.settingsService.toggleServerColumn(key);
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
    isColumnSortable(key: ServerColumnKey): boolean {
        const sortable: ServerSortField[] = [
            'name',
            'playerCount',
            'ping',
            'country',
        ];
        return sortable.includes(key as ServerSortField);
    }

    /**
     * Handle column sort change (safe wrapper for template)
     */
    onColumnSort(key: ServerColumnKey): void {
        if (this.isColumnSortable(key)) {
            this.onSortChange(key as ServerSortField);
        }
    }

    readonly getCapacityBadgeClass = getCapacityBadgeClass;
    readonly getCapacityTitle = getCapacityTitle;

    resolveServerType(server: Server): ServerType {
        return getServerType(server);
    }

    /**
     * Get display range for pagination stats
     */
    getDisplayRange(): { start: number; end: number } {
        const { currentPage, pageSize } = this.pagination();
        const totalItems = this.totalItems();
        const start = (currentPage - 1) * pageSize + 1;
        const end = Math.min(currentPage * pageSize, totalItems);
        return { start, end };
    }

    private buildJoinArgs(address: string, port: number): string {
        if (!address || !port) {
            return '';
        }

        const baseArgs = buildSteamLaunchArgsText({
            boolParams: this.settingsService.settings().steamLaunchBoolParams,
            keyValueParams:
                this.settingsService.settings().steamLaunchKeyValueParams,
            customTokens:
                this.settingsService.settings().steamLaunchCustomTokens,
        });
        const joinArgs = `server_address=${address} server_port=${port}`;

        return [baseArgs, joinArgs].filter(Boolean).join(' ');
    }
}
