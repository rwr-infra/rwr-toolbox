import { Injectable, signal, type Signal } from '@angular/core';

/**
 * Minimal summary of the server row selected on the Servers page.
 * Frozen cross-component contract for the app shell and the Servers feature.
 */
export interface SelectedServerSummary {
    id: string;
    name: string;
    address: string;
    port: number;
    currentPlayers: number;
    maxPlayers: number;
}

/** Connection state of the stats API shown in the shell status bar/drawer. */
export type ApiConnectionState = 'connected' | 'connecting' | 'error' | 'idle';

/**
 * Shared shell-level state. Decouples the app shell from page features
 * (Servers selection, Dashboard telemetry, status drawer, command palette)
 * so they can evolve independently.
 */
@Injectable({
    providedIn: 'root',
})
export class ShellStateService {
    private readonly selectedServerState = signal<SelectedServerSummary | null>(
        null,
    );
    private readonly isServersRouteState = signal(false);
    private readonly apiStatusState = signal<ApiConnectionState>('idle');
    private readonly lastUpdatedAtState = signal<number | null>(null);
    private readonly serverCountState = signal(0);
    private readonly onlinePlayerCountState = signal(0);
    private readonly localModCountState = signal(0);
    private readonly statusDrawerOpenState = signal(false);
    private readonly commandPaletteOpenState = signal(false);
    private readonly joiningServerState = signal(false);

    private joinServerHandler:
        | ((server: SelectedServerSummary) => void | Promise<void>)
        | null = null;

    readonly selectedServer: Signal<SelectedServerSummary | null> =
        this.selectedServerState.asReadonly();
    readonly isServersRoute: Signal<boolean> =
        this.isServersRouteState.asReadonly();
    readonly apiStatus: Signal<ApiConnectionState> =
        this.apiStatusState.asReadonly();
    readonly lastUpdatedAt: Signal<number | null> =
        this.lastUpdatedAtState.asReadonly();
    readonly serverCount: Signal<number> = this.serverCountState.asReadonly();
    readonly onlinePlayerCount: Signal<number> =
        this.onlinePlayerCountState.asReadonly();
    readonly localModCount: Signal<number> =
        this.localModCountState.asReadonly();
    readonly statusDrawerOpen: Signal<boolean> =
        this.statusDrawerOpenState.asReadonly();
    readonly commandPaletteOpen: Signal<boolean> =
        this.commandPaletteOpenState.asReadonly();
    readonly joiningServer: Signal<boolean> =
        this.joiningServerState.asReadonly();

    setJoiningServer(joining: boolean): void {
        this.joiningServerState.set(joining);
    }

    setSelectedServer(server: SelectedServerSummary | null): void {
        this.selectedServerState.set(server);
    }

    setIsServersRoute(active: boolean): void {
        this.isServersRouteState.set(active);
    }

    /**
     * Updates the API connection state. When `updatedAt` is omitted the
     * "last updated" timestamp becomes the current time; pass `null` to clear.
     */
    setApiStatus(status: ApiConnectionState, updatedAt?: number | null): void {
        this.apiStatusState.set(status);
        this.lastUpdatedAtState.set(
            updatedAt === undefined ? Date.now() : updatedAt,
        );
    }

    setTelemetryCounts(partial: {
        serverCount?: number;
        onlinePlayerCount?: number;
        localModCount?: number;
    }): void {
        if (partial.serverCount !== undefined) {
            this.serverCountState.set(partial.serverCount);
        }
        if (partial.onlinePlayerCount !== undefined) {
            this.onlinePlayerCountState.set(partial.onlinePlayerCount);
        }
        if (partial.localModCount !== undefined) {
            this.localModCountState.set(partial.localModCount);
        }
    }

    toggleStatusDrawer(open?: boolean): void {
        this.statusDrawerOpenState.update((current) => open ?? !current);
    }

    toggleCommandPalette(open?: boolean): void {
        this.commandPaletteOpenState.update((current) => open ?? !current);
    }

    registerJoinServerHandler(
        handler:
            | ((server: SelectedServerSummary) => void | Promise<void>)
            | null,
    ): void {
        this.joinServerHandler = handler;
    }

    requestJoinSelectedServer(): void {
        const server = this.selectedServerState();
        const handler = this.joinServerHandler;
        if (!server || !handler) {
            return;
        }
        const result = handler(server);
        if (result instanceof Promise) {
            void result.catch((error: unknown) => {
                console.error('Failed to join selected server:', error);
            });
        }
    }
}
