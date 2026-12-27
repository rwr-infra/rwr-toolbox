import { Injectable, inject, signal } from '@angular/core';
import { Observable, of, throwError } from 'rxjs';
import { tap, catchError, shareReplay, map, concatMap } from 'rxjs/operators';
import { XMLParser } from 'fast-xml-parser';
import { HttpClientService } from '../../../core/services/http-client.service';
import { SettingsService } from '../../../core/services/settings.service';
import { CacheService } from '../../../core/services/cache.service';
import { RWR_API_HOST } from '../../../shared/constants/api.constants';
import {
    Server,
    ServerListResponse,
    ServerFilter,
    ServerSort,
} from '../../../shared/models/server.models';
import { HttpParams } from '@angular/common/http';
import { getServerType } from '../server-type';

/**
 * Service for fetching and managing server data
 */
@Injectable({
    providedIn: 'root',
})
export class ServerService {
    private httpClient = inject(HttpClientService);
    private settingsService = inject(SettingsService);
    private cacheService = inject(CacheService);

    private readonly CACHE_KEY = 'servers_list';
    private readonly BASE_URL = `http://${RWR_API_HOST}/rwr_server_list/get_server_list.php`;
    private readonly PAGE_SIZE = 100;
    private readonly xmlParser = new XMLParser();

    // State management with signals (Principle IX: Signal管状态)
    private serversState = signal<Server[]>([]);
    private loadingState = signal<boolean>(false);
    private errorState = signal<string | null>(null);
    // In-memory session ping cache so route re-entry does not wipe measured pings
    private pingCache = new Map<string, number | null>();
    // Per-server request generation so stale batch results never overwrite newer row pings
    private pingRequestGen = new Map<string, number>();

    /** Readonly signal streams */
    readonly serversSig = this.serversState.asReadonly();
    readonly loadingSig = this.loadingState.asReadonly();
    readonly errorSig = this.errorState.asReadonly();

    /**
     * Fetch all servers from API (loops until all data is retrieved)
     * @param forceRefresh Force refresh from API, ignore cache
     * @returns Observable of server list response
     */
    fetchServers(forceRefresh = false): Observable<ServerListResponse> {
        this.loadingState.set(true);
        this.errorState.set(null);

        const allServers: Server[] = [];
        let start = 0;
        const timestamp = Date.now();

        // Recursive function to fetch all pages
        const fetchPage = (
            currentPageStart: number,
        ): Observable<ServerListResponse> => {
            const params = new HttpParams()
                .set('start', currentPageStart.toString())
                .set('size', this.PAGE_SIZE.toString())
                .set('names', '1')
                .set('_t', timestamp.toString()); // Cache buster

            return this.httpClient
                .get<string>(this.BASE_URL, {
                    timeout: this.settingsService.settings().pingTimeout,
                    params,
                    responseType: 'text',
                })
                .pipe(
                    map((html) => this.parseServerList(html)),
                    tap((response) => {
                        allServers.push(...response.servers);
                    }),
                    // Continue fetching if we got a full page
                    concatMap((response: ServerListResponse) => {
                        if (response.servers.length === this.PAGE_SIZE) {
                            // Fetch next page
                            return fetchPage(currentPageStart + this.PAGE_SIZE);
                        }
                        // All pages fetched, return complete response
                        return of({
                            servers: allServers,
                            timestamp: Date.now(),
                            totalCount: allServers.length,
                            fromCache: false,
                        } as ServerListResponse);
                    }),
                );
        };

        return fetchPage(start).pipe(
            tap((response) => {
                const hydrated = this.hydratePings(response.servers);
                this.serversState.set(hydrated);
                this.loadingState.set(false);

                // Persist raw API rows so offline fallback after restart never
                // surfaces previous-session latencies as current results.
                this.cacheService.set(this.CACHE_KEY, {
                    servers: response.servers,
                    timestamp: Date.now(),
                });
            }),
            catchError((error) => {
                this.loadingState.set(false);
                this.errorState.set(error.message);

                // Try to load from cache
                const cached = this.cacheService.get<{
                    servers: Server[];
                    timestamp: number;
                }>(this.CACHE_KEY);
                if (cached) {
                    console.log('Using cached server data');
                    const hydrated = this.hydratePings(cached.servers);
                    this.serversState.set(hydrated);
                    return of({
                        servers: hydrated,
                        timestamp: cached.timestamp,
                        totalCount: hydrated.length,
                        fromCache: true,
                    });
                }

                return throwError(() => error);
            }),
            shareReplay(1),
        );
    }

    /**
     * Parse HTML/XML response into Server objects using fast-xml-parser
     * @param html HTML/XML string from API
     * @returns Parsed server list response
     */
    private parseServerList(html: string): ServerListResponse {
        const parsed = this.xmlParser.parse(html);
        const servers: Server[] = [];
        const timestamp = Date.now();

        // Navigate to server elements
        // The API returns: <result><server_list><server>...</server></server_list></result>
        // Or: <result><server>...</server></result>
        let serverArray: any[] = [];

        if (parsed.result?.server_list?.server) {
            const serverData = parsed.result.server_list.server;
            serverArray = Array.isArray(serverData) ? serverData : [serverData];
        } else if (parsed.result?.server) {
            const serverData = parsed.result.server;
            serverArray = Array.isArray(serverData) ? serverData : [serverData];
        } else if (parsed.server_list?.server) {
            const serverData = parsed.server_list.server;
            serverArray = Array.isArray(serverData) ? serverData : [serverData];
        } else if (parsed.server) {
            const serverData = parsed.server;
            serverArray = Array.isArray(serverData) ? serverData : [serverData];
        }

        for (const server of serverArray) {
            const mapId = server.map_id?.toString() || '';
            const mapNameFromId = mapId.split('/').pop() || '';
            const mapName =
                (server.map_name?.toString() || '').trim() || mapNameFromId;
            const address = server.address?.toString() || '';
            const port = Number(server.port) || 0;

            const parsedServer: Server = {
                id: `${address}:${port}`,
                name: server.name?.toString() || '',
                address,
                port,
                country: server.country?.toString() || '',
                mapId,
                map: mapName,
                currentPlayers: Number(server.current_players) || 0,
                maxPlayers: Number(server.max_players) || 0,
                mode: server.mode?.toString() || '',
                realm: server.realm?.toString() || '',
                dedicated: Number(server.dedicated) === 1,
                mod: Number(server.mod) === 1,
                botCount: Number(server.bots) || 0,
                version: server.version?.toString() || '',
                lastUpdate: this.formatTimestamp(Number(server.timestamp) || 0),
                lastUpdateSeconds: Number(server.timestamp) || 0,
                steamLink: server.url?.toString() || '',
                playerNames: this.parsePlayerList(server.player),
                comment: server.comment?.toString() || '',
                isReachable: true, // Default to reachable if server is in the list
            };

            servers.push(parsedServer);
        }

        return {
            servers,
            timestamp,
            totalCount: servers.length,
            fromCache: false,
        };
    }

    /**
     * Filter servers based on criteria
     * @param servers Server list to filter
     * @param filter Filter criteria
     * @returns Filtered server list
     */
    filterServers(servers: Server[], filter: ServerFilter): Server[] {
        return servers.filter((server) => {
            // Search filter
            if (filter.search) {
                const search = filter.search.toLowerCase().trim();
                const haystacks: string[] = [
                    server.name,
                    server.address,
                    String(server.port),
                    server.country,
                    server.mode,
                    server.realm,
                    server.map,
                    server.mapId,
                    `${server.currentPlayers}/${server.maxPlayers}`,
                    String(server.currentPlayers),
                    String(server.maxPlayers),
                    String(server.botCount),
                    server.version,
                    server.comment,
                    server.steamLink,
                    server.dedicated ? 'dedicated' : 'not dedicated',
                    server.mod ? 'mod' : 'no mod',
                    ...(server.playerNames || []),
                ].filter(Boolean);

                const matched = haystacks.some((v) =>
                    v.toLowerCase().includes(search),
                );
                if (!matched) {
                    return false;
                }
            }

            // Country filter
            if (filter.country && server.country !== filter.country) {
                return false;
            }

            // Map filter
            if (filter.map && server.map !== filter.map) {
                return false;
            }

            // Server type filter
            if (
                filter.serverType &&
                getServerType(server) !== filter.serverType
            ) {
                return false;
            }

            // Player count filters
            if (
                filter.minPlayers !== undefined &&
                server.currentPlayers < filter.minPlayers
            ) {
                return false;
            }
            if (
                filter.maxPlayers !== undefined &&
                server.currentPlayers > filter.maxPlayers
            ) {
                return false;
            }

            // Available slots filter
            if (
                filter.hasAvailableSlots &&
                server.currentPlayers >= server.maxPlayers
            ) {
                return false;
            }

            // Favorites filter
            if (filter.isFavorite) {
                if (!this.settingsService.isFavorite(server.id, 'server')) {
                    return false;
                }
            }

            return true;
        });
    }

    /**
     * Sort servers
     * @param servers Server list to sort
     * @param sort Sort configuration
     * @returns Sorted server list
     */
    sortServers(servers: Server[], sort: ServerSort): Server[] {
        return [...servers].sort((a, b) => {
            let comparison = 0;

            switch (sort.field) {
                case 'name':
                    comparison = a.name.localeCompare(b.name);
                    break;
                case 'playerCount':
                    // Always compute base comparison in ascending order
                    comparison = a.currentPlayers - b.currentPlayers;
                    break;
                case 'ping': {
                    const aMissing = a.ping === undefined;
                    const bMissing = b.ping === undefined;
                    if (aMissing && bMissing) return 0;
                    if (aMissing) return 1;
                    if (bMissing) return -1;
                    comparison = a.ping! - b.ping!;
                    break;
                }
                case 'lastUpdate':
                    comparison = a.lastUpdateSeconds - b.lastUpdateSeconds;
                    break;
                case 'country':
                    comparison = a.country.localeCompare(b.country);
                    break;
            }

            return sort.direction === 'desc' ? -comparison : comparison;
        });
    }

    /**
     * Clear server cache
     */
    clearCache(): void {
        this.cacheService.delete(this.CACHE_KEY);
    }

    /** Claim the latest ping generation for a set of server IDs. */
    beginPingRequests(serverIds: ReadonlyArray<string>): Map<string, number> {
        const snapshot = new Map<string, number>();
        for (const id of serverIds) {
            const next = (this.pingRequestGen.get(id) ?? 0) + 1;
            this.pingRequestGen.set(id, next);
            snapshot.set(id, next);
        }
        return snapshot;
    }

    /**
     * Update a batch of server ping values in a single signal write and record
     * them in the session cache so re-entering /servers skips already-pinged rows.
     * When `requestGens` is provided, results superseded by a newer request are discarded.
     */
    updateServerPings(
        results: ReadonlyArray<{ address: string; ping: number | null }>,
        requestGens?: ReadonlyMap<string, number>,
    ): void {
        if (results.length === 0) return;

        const updates = new Map<string, number | null>();
        for (const result of results) {
            if (requestGens) {
                const issuedGen = requestGens.get(result.address);
                const latestGen = this.pingRequestGen.get(result.address) ?? 0;
                if (issuedGen !== undefined && issuedGen < latestGen) {
                    continue;
                }
            }
            this.pingCache.set(result.address, result.ping);
            updates.set(result.address, result.ping);
        }
        if (updates.size === 0) return;

        const servers = this.serversState();
        let changed = false;
        const next = servers.map((s) => {
            if (!updates.has(s.id)) return s;
            changed = true;
            const ping = updates.get(s.id) ?? null;
            return {
                ...s,
                ping: ping === null ? undefined : ping,
                pingStatus: (ping === null ? 'timeout' : 'ok') as
                    | 'ok'
                    | 'timeout',
            };
        });
        if (changed) {
            this.serversState.set(next);
        }
    }

    /**
     * Update server ping value (called after ping completes)
     * @param serverId Server ID (address:port)
     * @param ping Ping time in milliseconds, or null on timeout/failure
     */
    updateServerPing(serverId: string, ping: number | null): void {
        this.updateServerPings([{ address: serverId, ping }]);
    }

    /**
     * Whether a server already has a successful ping result in this session.
     * Timeouts/errors remain visible in UI state but stay eligible for retry
     * on the next automatic pass so transient network outages recover.
     */
    hasPingResult(serverId: string): boolean {
        return this.pingCache.get(serverId) != null;
    }

    private hydratePings(servers: Server[]): Server[] {
        if (this.pingCache.size === 0) return servers;
        return servers.map((s) => {
            if (!this.pingCache.has(s.id)) return s;
            const ping = this.pingCache.get(s.id) ?? null;
            return {
                ...s,
                ping: ping === null ? undefined : ping,
                pingStatus: (ping === null ? 'timeout' : 'ok') as
                    | 'ok'
                    | 'timeout',
            };
        });
    }

    // Helper methods

    /**
     * Format timestamp to human-readable string (e.g., "2m", "54s")
     */
    private formatTimestamp(timestamp: number): string {
        if (timestamp < 60) return `${timestamp}s`;
        if (timestamp < 3600) return `${Math.floor(timestamp / 60)}m`;
        if (timestamp < 86400) return `${Math.floor(timestamp / 3600)}h`;
        return `${Math.floor(timestamp / 86400)}d`;
    }

    /**
     * Parse player list from server data
     * Handles: string with comma-separated names, or XML parsed structure
     */
    private parsePlayerList(playerData: any): string[] {
        if (!playerData) return [];

        // If it's already a string, split by comma
        if (typeof playerData === 'string') {
            return playerData
                .split(',')
                .map((n) => n.trim())
                .filter((n) => n);
        }

        // If it's an array from XML parser
        if (Array.isArray(playerData)) {
            return playerData
                .map((p) => p?.toString?.() || p?.toString() || '')
                .filter((n) => n);
        }

        // If it's an object with name property or _text
        if (typeof playerData === 'object') {
            const name =
                playerData.name?.toString() ||
                playerData._text?.toString() ||
                '';
            return name ? [name] : [];
        }

        return [];
    }
}
