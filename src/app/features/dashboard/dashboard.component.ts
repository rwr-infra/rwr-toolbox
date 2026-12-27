import {
    Component,
    computed,
    inject,
    OnInit,
    OnDestroy,
    ChangeDetectionStrategy,
    signal,
} from '@angular/core';
import { CommonModule } from '@angular/common';
import { invoke } from '@tauri-apps/api/core';
import { LucideDynamicIcon } from '@lucide/angular';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoPipe } from '@jsverse/transloco';
import {
    EmptyStateComponent,
    MapPreviewModalComponent,
    PageHeaderComponent,
    PingCellComponent,
    StatCardComponent,
} from '../../shared/components';
import type { MapPreviewTarget } from '../../shared/services/map-preview.service';
import { DashboardService, Activity } from './services/dashboard.service';
import { SettingsService } from '../../core/services/settings.service';
import { buildSteamLaunchArgsText } from '../settings/services/steam-launch.constants';
import {
    getCapacityBadgeClass,
    getCapacityTitle,
} from '../servers/server-capacity';
import type { Server } from '../../shared/models/server.models';

@Component({
    selector: 'app-dashboard',
    imports: [
        CommonModule,
        LucideDynamicIcon,
        RouterLink,
        TranslocoDirective,
        TranslocoPipe,
        EmptyStateComponent,
        MapPreviewModalComponent,
        PageHeaderComponent,
        PingCellComponent,
        StatCardComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './dashboard.component.html',
})
export class DashboardComponent implements OnInit, OnDestroy {
    private dashboardService = inject(DashboardService);
    private settingsService = inject(SettingsService);

    stats = this.dashboardService.stats;
    activities = this.dashboardService.activities;
    gamePathWarning = this.dashboardService.gamePathWarning;
    gamePathValidation = this.dashboardService.gamePathValidation;
    favoriteServers = this.dashboardService.favoriteServers;
    apiEndpointHost = this.dashboardService.apiEndpointHost;
    pingingFavorites = this.dashboardService.pingingFavoritesSig;
    pingingFavoriteIds = this.dashboardService.pingingFavoriteIdsSig;
    gameLogErrorKey = this.dashboardService.gameLogErrorKeySig;
    revealingGameLog = this.dashboardService.revealingGameLogSig;
    rextUpdates = this.dashboardService.rextUpdates;
    rextUpdateCount = this.dashboardService.rextUpdateCount;
    rextUpdatePreview = computed(() =>
        this.rextUpdates()
            .slice(0, 3)
            .map((pkg) => `${pkg.name} v${pkg.version}`)
            .join(', '),
    );
    rextUpdateOverflow = computed(() =>
        Math.max(0, this.rextUpdateCount() - 3),
    );

    /** Server id currently launching a one-click join, for row spinners. */
    joiningServerId = signal<string | null>(null);
    /** i18n key of the last one-click join failure, mirroring the Servers page. */
    joinErrorKey = signal<string | null>(null);
    readonly mapPreviewTarget = signal<MapPreviewTarget | null>(null);
    readonly getCapacityBadgeClass = getCapacityBadgeClass;
    readonly getCapacityTitle = getCapacityTitle;

    ngOnInit(): void {
        this.dashboardService.initialize();
    }

    ngOnDestroy(): void {
        this.dashboardService.stopPingInterval();
    }

    refresh(): void {
        this.dashboardService.refresh();
    }

    onPingFavorites(): void {
        this.dashboardService.pingFavoriteServers(true);
    }

    onPingFavoriteServer(server: Server): void {
        this.dashboardService.pingFavoriteServer(server);
    }

    isFavoritePinging(serverId: string): boolean {
        return this.pingingFavoriteIds().has(serverId);
    }

    onPreviewMap(server: Server): void {
        if (!server.mapId) return;
        this.mapPreviewTarget.set({
            mapName: server.map || server.mapId,
            mapId: server.mapId,
        });
    }

    closeMapPreview(): void {
        this.mapPreviewTarget.set(null);
    }

    async onOpenGameLog(): Promise<void> {
        await this.dashboardService.openGameLog();
    }

    /**
     * One-click join a favorited server via the existing Steam launch
     * command, mirroring the Servers page join behaviour.
     */
    async onJoinFavoriteServer(server: Server): Promise<void> {
        if (this.joiningServerId() !== null) {
            return;
        }
        if (!server.address || !server.port) {
            this.joinErrorKey.set('settings.steamLaunch.errors.launchFailed');
            return;
        }

        const settings = this.settingsService.settings();
        const baseArgs = buildSteamLaunchArgsText({
            boolParams: settings.steamLaunchBoolParams,
            keyValueParams: settings.steamLaunchKeyValueParams,
            customTokens: settings.steamLaunchCustomTokens,
        });
        const argsText = [
            baseArgs,
            `server_address=${server.address} server_port=${server.port}`,
        ]
            .filter(Boolean)
            .join(' ');

        this.joinErrorKey.set(null);
        this.joiningServerId.set(server.id);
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
            this.joiningServerId.set(null);
        }
    }

    trackActivity(_index: number, activity: Activity): string {
        return activity.id;
    }
}
