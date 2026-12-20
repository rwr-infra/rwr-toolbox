import {
    Component,
    inject,
    OnInit,
    computed,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { openUrl } from '@tauri-apps/plugin-opener';

import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective, TranslocoPipe } from '@jsverse/transloco';
import {
    Server,
    ServerFilter,
    ServerSort,
    ServerSortField,
    ServerColumnKey,
} from '../../shared/models/server.models';
import { PaginationState } from '../../shared/models/common.models';
import { ServerService } from './services/server.service';
import { PingService } from '../../core/services/ping.service';
import { SettingsService } from '../../core/services/settings.service';
import { SERVER_COLUMNS } from './server-columns';
import { ScrollingModeService } from '../shared/services/scrolling-mode.service';
import { buildSteamLaunchArgsText } from '../settings/services/steam-launch.constants';
import {
    EmptyStateComponent,
    FilterToolbarComponent,
    PageHeaderComponent,
    PaginationComponent,
} from '../../shared/components';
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
        FilterToolbarComponent,
        PageHeaderComponent,
        PaginationComponent,
        HighlightPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './servers.component.html',
})
export class ServersComponent implements OnInit {
    private serverService = inject(ServerService);
    private pingService = inject(PingService);
    private settingsService = inject(SettingsService);
    private scrollingModeService = inject(ScrollingModeService);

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
        this.loadData();
    }

    toggleScrollingMode(): void {
        const newMode = this.isTableOnlyMode() ? 'full-page' : 'table-only';
        this.scrollingModeService.setMode(newMode);
    }

    /**
     * Load servers from API
     */
    loadData() {
        this.serverService.fetchServers().subscribe({
            error: (err) => console.error('Failed to load servers:', err),
        });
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
            return { field, direction: 'desc' };
        });
    }

    /**
     * Handle page changes
     */
    onPageChange(page: number) {
        this.pagination.update((p) => ({ ...p, currentPage: page }));
    }

    /**
     * Ping all visible servers
     */
    onPingServers() {
        const serversToPing = this.paginatedServers().map((s) => ({
            address: s.address,
            port: s.port,
        }));

        this.pingService.pingServers(serversToPing).subscribe((results) => {
            results.forEach((result) => {
                if (result.ping !== null) {
                    // Update server ping in the list via service method
                    this.serverService.updateServerPing(
                        result.address,
                        result.ping,
                    );
                }
            });
        });
    }

    /**
     * Toggle favorite status
     */
    async onToggleFavorite(server: Server) {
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
    async onOpenServerUrl(server: Server): Promise<void> {
        if (!server.steamLink) {
            return;
        }
        try {
            await openUrl(server.steamLink);
        } catch (error) {
            console.error('Failed to open server URL:', error);
        }
    }

    async onJoinServer(server: Server): Promise<void> {
        const argsText = this.buildJoinArgs(server);
        if (!argsText) {
            this.joinErrorKey.set('settings.steamLaunch.errors.launchFailed');
            return;
        }

        this.joinErrorKey.set(null);
        this.joinLaunchingServerId.set(server.id);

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

    /**
     * Capacity badge classes (colored by occupancy).
     */
    getCapacityBadgeClass(server: Server): string {
        const { currentPlayers, maxPlayers } = server;
        const occupancy = maxPlayers > 0 ? currentPlayers / maxPlayers : 0;

        if (currentPlayers === 0) return 'badge-ghost';
        if (occupancy >= 1.0 || currentPlayers >= maxPlayers)
            return 'badge-soft badge-error';
        if (occupancy >= 0.8) return 'badge-soft badge-warning';
        if (occupancy >= 0.6) return 'badge-soft badge-secondary';
        return 'badge-soft badge-success';
    }

    getCapacityTitle(server: Server): string {
        const { currentPlayers, maxPlayers } = server;
        const occupancy = maxPlayers > 0 ? currentPlayers / maxPlayers : 0;
        if (currentPlayers === 0) return 'Empty server';
        if (occupancy >= 1.0 || currentPlayers >= maxPlayers)
            return 'Full server';
        return `${Math.round(occupancy * 100)}% full`;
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

    private buildJoinArgs(server: Server): string {
        if (!server.address || !server.port) {
            return '';
        }

        const baseArgs = buildSteamLaunchArgsText({
            boolParams: this.settingsService.settings().steamLaunchBoolParams,
            keyValueParams:
                this.settingsService.settings().steamLaunchKeyValueParams,
            customTokens:
                this.settingsService.settings().steamLaunchCustomTokens,
        });
        const joinArgs = `server_address=${server.address} server_port=${server.port}`;

        return [baseArgs, joinArgs].filter(Boolean).join(' ');
    }
}
