import { Injectable, computed, effect, inject, signal } from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { TranslocoService } from '@jsverse/transloco';
import { finalize } from 'rxjs/operators';
import type { Subscription } from 'rxjs';
import { ServerService } from '../../servers/services/server.service';
import { SettingsService } from '../../../core/services/settings.service';
import { PingService } from '../../../core/services/ping.service';
import { DirectoryService } from '../../settings/services/directory.service';
import { RextService } from '../../rext/services/rext.service';
import {
    ApiConnectionState,
    ShellStateService,
} from '../../../core/services/shell-state.service';
import { RWR_API_HOST } from '../../../shared/constants/api.constants';
import type { ValidationResult } from '../../../shared/models/directory.models';
import type { Server } from '../../../shared/models/server.models';

// Derived from SettingsService.settings()
const isTruthy = (v: unknown) => Boolean(v);

/**
 * Dashboard statistics
 */
export interface DashboardStats {
    serverCount: number;
    playerCount: number;
    modCount: number;
    apiStatus: 'online' | 'offline' | 'loading';
    apiPing: number | null;
    lastUpdate: number;
}

/**
 * Activity log entry
 */
export interface Activity {
    id: string;
    type: 'server' | 'player' | 'mod' | 'system';
    title: string;
    description: string;
    timestamp: number;
    dateLabel?: string;
    icon: string;
}

/**
 * Service for aggregating dashboard data from multiple sources
 */
@Injectable({
    providedIn: 'root',
})
export class DashboardService {
    private serverService = inject(ServerService);
    private settingsService = inject(SettingsService);
    private pingService = inject(PingService);
    private directoryService = inject(DirectoryService);
    private rextService = inject(RextService);
    private shellState = inject(ShellStateService);

    private gameDirConfiguredSig = computed(() =>
        isTruthy(this.settingsService.settings().gameInstallDirectory),
    );

    private transloco = inject(TranslocoService);

    // State management with signals (Principle IV)
    private activitiesState = signal<Activity[]>([]);
    private apiStatusState = signal<'online' | 'offline' | 'loading'>(
        'loading',
    );
    private apiPingState = signal<number | null>(null);
    private lastApiUpdatedAtState = signal<number | null>(null);
    private pingingFavoritesState = signal<boolean>(false);
    private manualPingingFavoriteIdsState = signal<Set<string>>(new Set());
    private batchPingingFavoriteIdsState = signal<Set<string>>(new Set());
    private pingingFavoriteIdsState = computed(() => {
        const manual = this.manualPingingFavoriteIdsState();
        const batch = this.batchPingingFavoriteIdsState();
        if (batch.size === 0) return manual;
        if (manual.size === 0) return batch;
        const merged = new Set(manual);
        batch.forEach((id) => merged.add(id));
        return merged;
    });
    private gameLogErrorKeyState = signal<string | null>(null);
    private revealingGameLogState = signal<boolean>(false);
    /** True while the dashboard is mounted; gates shell API-status writes. */
    private dashboardActive = false;
    /** Bumped on teardown so late async callbacks never leak across visits. */
    private visitGen = 0;
    private favoritePingBatchGen = 0;

    readonly activitiesSig = this.activitiesState.asReadonly();
    readonly apiStatusSig = this.apiStatusState.asReadonly();
    readonly apiPingSig = this.apiPingState.asReadonly();
    readonly pingingFavoritesSig = this.pingingFavoritesState.asReadonly();
    readonly pingingFavoriteIdsSig = this.pingingFavoriteIdsState;
    readonly gameLogErrorKeySig = this.gameLogErrorKeyState.asReadonly();
    readonly revealingGameLogSig = this.revealingGameLogState.asReadonly();
    readonly apiEndpointHost = computed(() => RWR_API_HOST);
    readonly rextUpdates = computed(() =>
        this.gamePathWarning() !== null
            ? []
            : this.rextService.updatablePackagesSig(),
    );
    readonly rextUpdateCount = computed(() => this.rextUpdates().length);

    /**
     * Aggregated dashboard statistics.
     *
     * Every input is already a signal, so this composes them directly rather
     * than routing them through combineLatest for the component to convert
     * back — that round trip was two sources of truth for one value.
     */
    readonly stats = computed<DashboardStats>(() => {
        const servers = this.serverService.serversSig();
        const directories = this.directoryService.directoriesSig();

        return {
            serverCount: servers.length,
            playerCount: servers.reduce(
                (sum, server) => sum + server.currentPlayers,
                0,
            ),
            modCount: directories.reduce(
                (sum, dir) => sum + (dir.packageCount || 0),
                0,
            ),
            apiStatus: this.apiStatusSig(),
            apiPing: this.apiPingSig(),
            lastUpdate: this.lastApiUpdatedAtState() ?? 0,
        };
    });

    /**
     * Recent activities, newest first
     */
    readonly activities = this.activitiesSig;

    /**
     * Game install directory validation result, refreshed alongside the
     * dashboard data. `null` means "not validated yet" or "no directory set".
     */
    private gamePathValidationState = signal<ValidationResult | null>(null);
    readonly gamePathValidation = this.gamePathValidationState.asReadonly();

    /**
     * Warning state for the game-path banner: no directory configured
     * ("missing") or the configured directory failed validation ("invalid").
     */
    readonly gamePathWarning = computed<'missing' | 'invalid' | null>(() => {
        if (!this.gameDirConfiguredSig()) {
            return 'missing';
        }
        const validation = this.gamePathValidationState();
        return validation !== null && !validation.valid ? 'invalid' : null;
    });

    /**
     * Favorited servers resolved against the live server list, in list order.
     */
    readonly favoriteServers = computed<Server[]>(() => {
        const favoriteIds = new Set(
            this.settingsService.getFavorites('server'),
        );
        return this.serverService
            .serversSig()
            .filter((server) => favoriteIds.has(server.id));
    });

    /**
     * Mirror dashboard telemetry into the app shell so the status drawer and
     * bottom bar stay in sync with the real stats sources.
     */
    private readonly shellTelemetrySync = effect(() => {
        const stats = this.stats();
        this.shellState.setTelemetryCounts({
            serverCount: stats.serverCount,
            onlinePlayerCount: stats.playerCount,
            localModCount: stats.modCount,
        });
    });

    private static toShellApiStatus(
        status: DashboardStats['apiStatus'],
    ): ApiConnectionState {
        switch (status) {
            case 'online':
                return 'connected';
            case 'loading':
                return 'connecting';
            default:
                return 'error';
        }
    }

    /**
     * Update the dashboard ping state and, while the dashboard is mounted,
     * mirror it to the app shell. After navigating away the shell status
     * belongs to the destination page (e.g. Servers), so late dashboard
     * responses must not overwrite it or its timestamp.
     */
    private updateApiStatus(
        status: DashboardStats['apiStatus'],
        updatedAt?: number | null,
    ): void {
        this.apiStatusState.set(status);
        const effectiveUpdatedAt =
            updatedAt === null ? null : (updatedAt ?? Date.now());
        if (effectiveUpdatedAt !== null) {
            this.lastApiUpdatedAtState.set(effectiveUpdatedAt);
        }
        if (this.dashboardActive) {
            this.shellState.setApiStatus(
                DashboardService.toShellApiStatus(status),
                updatedAt,
            );
        }
    }

    /**
     * Validate the configured game install directory (best effort).
     */
    async validateGamePath(): Promise<void> {
        const visit = this.visitGen;
        const directory =
            this.settingsService.getGameInstallDirectory()?.trim() ?? '';
        if (!directory) {
            this.gamePathValidationState.set(null);
            return;
        }
        const validation =
            await this.settingsService.validateGameInstallDirectory(directory);
        if (
            visit !== this.visitGen ||
            (this.settingsService.getGameInstallDirectory()?.trim() ?? '') !==
                directory
        ) {
            return;
        }
        this.gamePathValidationState.set(validation);
        if (
            validation.valid &&
            this.dashboardActive &&
            this.settingsService.getWorkshopScanEnabled() &&
            !this.rextService.loadingSig()
        ) {
            this.rextScanSubscription?.unsubscribe();
            this.rextScanSubscription = this.rextService
                .scan({ preserveOnError: true, silent: true })
                .subscribe();
        }
    }

    /**
     * Add an activity to the log
     */
    addActivity(activity: Omit<Activity, 'id' | 'timestamp'>): void {
        const newActivity: Activity = {
            ...activity,
            id: `activity-${Date.now()}-${Math.random()}`,
            timestamp: Date.now(),
        };

        const currentActivities = this.activitiesState();
        this.activitiesState.set(
            [newActivity, ...currentActivities].slice(0, 10),
        );
    }

    private pingInterval: ReturnType<typeof setInterval> | null = null;
    private fetchServersSubscription: Subscription | null = null;
    private rextScanSubscription: Subscription | null = null;
    private favoritePingSubscription: Subscription | null = null;
    private rowFavoritePingSubscriptions = new Map<string, Subscription>();

    /**
     * Start periodic ping to RWR API
     */
    private startPingInterval(): void {
        if (this.pingInterval) return;
        this.dashboardActive = true;

        const performPing = () => {
            // Ping the active RWR API host to check latency
            this.pingService.pingServer(RWR_API_HOST, 80).subscribe({
                next: (result) => {
                    this.apiPingState.set(result.ping);
                    this.updateApiStatus(
                        result.ping !== null ? 'online' : 'offline',
                    );
                },
                error: () => {
                    this.apiPingState.set(null);
                    this.updateApiStatus('offline');
                },
            });
        };

        // Immediate ping
        performPing();

        // 10s interval
        this.pingInterval = setInterval(performPing, 10000);
    }

    /**
     * Stop ping interval
     */
    stopPingInterval(): void {
        this.dashboardActive = false;
        this.visitGen += 1;
        if (this.pingInterval) {
            clearInterval(this.pingInterval);
            this.pingInterval = null;
        }
        this.fetchServersSubscription?.unsubscribe();
        this.fetchServersSubscription = null;
        this.rextScanSubscription?.unsubscribe();
        this.rextScanSubscription = null;
        this.favoritePingSubscription?.unsubscribe();
        this.favoritePingSubscription = null;
        this.rowFavoritePingSubscriptions.forEach((sub) => sub.unsubscribe());
        this.rowFavoritePingSubscriptions.clear();
        this.pingingFavoritesState.set(false);
        this.favoritePingBatchGen += 1;
        this.batchPingingFavoriteIdsState.set(new Set());
        this.manualPingingFavoriteIdsState.set(new Set());
    }

    /**
     * Ping favorited servers once and update their latencies in ServerService.
     */
    pingFavoriteServers(force = false): void {
        if (!force && !this.settingsService.settings().enablePing) {
            return;
        }
        const seen = new Set<string>();
        const targetServers = this.favoriteServers()
            .filter((s) => Boolean(s.address && s.port))
            .filter((s) => {
                if (seen.has(s.id)) return false;
                seen.add(s.id);
                return true;
            });
        if (targetServers.length === 0) {
            return;
        }
        const targetIds = targetServers.map((s) => s.id);
        const targets = targetServers.map((s) => ({
            address: s.address,
            port: s.port,
        }));
        const requestGens = this.serverService.beginPingRequests(targetIds);
        this.favoritePingSubscription?.unsubscribe();
        const myBatchGen = ++this.favoritePingBatchGen;
        this.pingingFavoritesState.set(true);
        this.batchPingingFavoriteIdsState.set(new Set(targetIds));
        this.favoritePingSubscription = this.pingService
            .pingServersStream(targets)
            .pipe(
                finalize(() => {
                    if (this.favoritePingBatchGen !== myBatchGen) {
                        return;
                    }
                    this.pingingFavoritesState.set(false);
                    this.batchPingingFavoriteIdsState.set(new Set());
                    this.favoritePingSubscription = null;
                }),
            )
            .subscribe((result) => {
                if (this.favoritePingBatchGen === myBatchGen) {
                    this.batchPingingFavoriteIdsState.update((prev) => {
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
     * Ping a single favorited server row and update its latency state.
     */
    pingFavoriteServer(server: Server): void {
        if (
            !server.address ||
            !server.port ||
            this.pingingFavoriteIdsState().has(server.id)
        ) {
            return;
        }
        const requestGens = this.serverService.beginPingRequests([server.id]);
        this.manualPingingFavoriteIdsState.update((prev) => {
            const next = new Set(prev);
            next.add(server.id);
            return next;
        });
        const sub = this.pingService
            .pingServer(server.address, server.port)
            .pipe(
                finalize(() => {
                    this.manualPingingFavoriteIdsState.update((prev) => {
                        const next = new Set(prev);
                        next.delete(server.id);
                        return next;
                    });
                    this.rowFavoritePingSubscriptions.delete(server.id);
                }),
            )
            .subscribe((result) => {
                this.serverService.updateServerPings([result], requestGens);
            });
        this.rowFavoritePingSubscriptions.set(server.id, sub);
    }

    /**
     * Reveal rwr_game.log in the OS file manager, recording localized errors.
     */
    async openGameLog(): Promise<void> {
        if (this.revealingGameLogState()) {
            return;
        }
        this.revealingGameLogState.set(true);
        this.gameLogErrorKeyState.set(null);
        try {
            const res = await invoke<{
                kind: string;
                expectedPath?: string;
                message?: string;
            }>('reveal_rwr_game_log');
            if (res.kind === 'notFound') {
                this.gameLogErrorKeyState.set('settings.gameLog.notFound');
            } else if (res.kind === 'failed') {
                console.error(
                    '[Dashboard] reveal rwr_game.log failed:',
                    res.message,
                );
                this.gameLogErrorKeyState.set('settings.gameLog.error');
            }
        } catch (error) {
            console.error(
                '[Dashboard] reveal_rwr_game_log invoke failed:',
                error,
            );
            this.gameLogErrorKeyState.set('settings.gameLog.error');
        } finally {
            this.revealingGameLogState.set(false);
        }
    }

    /**
     * Refresh dashboard data
     */
    refresh(): void {
        const visit = this.visitGen;
        void this.validateGamePath();
        this.fetchServersSubscription?.unsubscribe();
        this.fetchServersSubscription = this.serverService
            .fetchServers(true)
            .subscribe({
                next: (response) => {
                    if (!this.dashboardActive || visit !== this.visitGen) {
                        return;
                    }
                    this.updateApiStatus(
                        response.fromCache ? 'offline' : 'online',
                        response.timestamp,
                    );
                    this.pingFavoriteServers();
                },
                error: () => {
                    if (!this.dashboardActive || visit !== this.visitGen) {
                        return;
                    }
                    this.updateApiStatus('offline');
                },
            });
        void this.syncChangelog();
    }

    /**
     * Sync the latest entry from CHANGELOG.md to the activity log
     */
    async syncChangelog(): Promise<void> {
        try {
            const content = await invoke<string>('get_changelog');
            // Regex to extract the first version block (e.g. ## [0.1.0] - 2026-01-21)
            const versionMatch = content.match(
                /##\s*\[(.*?)\]\s*-\s*(.*?)\r?\n([\s\S]*?)(?=\r?\n##|$)/,
            );

            if (versionMatch) {
                const version = versionMatch[1];
                const date = versionMatch[2];
                const body = versionMatch[3];
                if (
                    version === undefined ||
                    date === undefined ||
                    body === undefined
                ) {
                    return;
                }
                const firstItem = body
                    .split(/\r?\n/)
                    .map((line) => line.trim())
                    .find((line) => line.length > 0 && !line.startsWith('#'));
                const cleanDesc = (firstItem ?? '')
                    .replace(/^[-*+]\s+/, '')
                    .replace(/\*\*(.*?)\*\*/g, '$1')
                    .replace(/`([^`]*)`/g, '$1')
                    .replace(/\s+/g, ' ')
                    .trim();

                // Check if this version is already in activities to avoid duplicates
                const exists = this.activitiesState().some((a) =>
                    a.title.includes(version),
                );
                if (!exists) {
                    this.addActivity({
                        type: 'system',
                        title: this.transloco.translate(
                            'dashboard.activities.latest_update',
                            { version },
                        ),
                        description:
                            cleanDesc ||
                            this.transloco.translate(
                                'dashboard.activities.view_details',
                            ),
                        dateLabel: date.trim(),
                        icon: 'refresh-cw',
                    });
                }
            }
        } catch (error) {
            console.error('Failed to sync changelog:', error);
        }
    }

    /**
     * Initialize dashboard with default activities
     */
    initialize(): void {
        this.dashboardActive = true;
        this.activitiesState.set([]);

        // Initial refresh (which also syncs changelog)
        this.refresh();
        this.startPingInterval();
    }
}
