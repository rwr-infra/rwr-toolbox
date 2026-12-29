import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../testing/test-providers';
import { ServersComponent } from './servers.component';
import { ShellStateService } from '../../core/services/shell-state.service';
import { ScrollingModeService } from '../shared/services/scrolling-mode.service';
import { Server } from '../../shared/models/server.models';
import {
    SERVER_COLUMNS,
    DEFAULT_SERVER_COLUMN_VISIBILITY,
} from './server-columns';
import { ServerService } from './services/server.service';

/**
 * The scrolling-mode service talks to the Tauri store; the component only
 * reads `isTableOnlyMode`, so a stub keeps the tests desktop-free.
 */
class ScrollingModeServiceStub {
    readonly mode = (): 'table-only' => 'table-only';
    readonly isTableOnlyMode = (): boolean => true;
    async loadMode(): Promise<void> {}
    async setMode(): Promise<void> {}
}

/**
 * Karma runs in a plain browser, so every server fetch would fail without a
 * Tauri runtime. Install a fake IPC: the component (and the whole fetch/
 * retry stack behind it) calls `invoke('proxy_fetch', …)` through
 * `window.__TAURI_INTERNALS__.invoke`, and the shell CTA join path calls
 * `invoke('steam_launch_rwr', …)` the same way.
 */
type TauriInternals = {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
};

/** Minimal server row matching the fields the component and shell consume. */
function makeServer(overrides: Partial<Server> = {}): Server {
    return {
        id: '1.2.3.4:5000',
        name: 'Test Server',
        address: '1.2.3.4',
        port: 5000,
        country: 'DE',
        mapId: 'maps/mp/coop',
        map: 'coop',
        currentPlayers: 8,
        maxPlayers: 32,
        mode: '',
        realm: '',
        dedicated: true,
        mod: false,
        botCount: 0,
        version: '',
        lastUpdate: '',
        lastUpdateSeconds: 0,
        steamLink: '',
        playerNames: [],
        comment: '',
        isReachable: true,
        ...overrides,
    };
}

/** Wraps plain server objects into the XML payload the list API returns. */
function xmlOf(servers: Server[]): string {
    const rows = servers
        .map(
            (s) => `
            <server>
                <name>${s.name}</name>
                <address>${s.address}</address>
                <port>${s.port}</port>
                <country>${s.country}</country>
                <map_id>${s.mapId}</map_id>
                <map_name>${s.map}</map_name>
                <current_players>${s.currentPlayers}</current_players>
                <max_players>${s.maxPlayers}</max_players>
                <dedicated>1</dedicated>
                <mod>0</mod>
                <bots>0</bots>
                <version>1.0</version>
                <timestamp>0</timestamp>
                <url></url>
                <comment></comment>
            </server>`,
        )
        .join('');
    return `<result><server_list>${rows}</server_list></result>`;
}

describe('ServersComponent', () => {
    let component: ServersComponent;
    let fixture: ComponentFixture<ServersComponent>;
    let shellState: ShellStateService;
    let tauriInvoke: ReturnType<
        typeof vi.fn<
            (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
        >
    >;

    async function flushAsync(ms = 0): Promise<void> {
        if (ms > 0) {
            await vi.advanceTimersByTimeAsync(ms);
        }
        await Promise.resolve();
        await Promise.resolve();
        await Promise.resolve();
        await vi.advanceTimersByTimeAsync(0);
        await Promise.resolve();
    }

    beforeEach(async () => {
        vi.useFakeTimers();
        tauriInvoke = vi.fn(
            (
                cmd: string,
                _args?: Record<string, unknown>,
            ): Promise<unknown> => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve(xmlOf([makeServer()]));
                }
                return Promise.resolve(null);
            },
        );
        // One-line reason: `__TAURI_INTERNALS__` only exists inside the
        // Tauri webview; the test browser window needs the explicit shape.
        const win = window as unknown as {
            __TAURI_INTERNALS__: TauriInternals | undefined;
            isTauri?: boolean;
        };
        win.__TAURI_INTERNALS__ = { invoke: tauriInvoke };
        win.isTauri = true;

        await TestBed.configureTestingModule({
            imports: [ServersComponent],
            providers: [
                ...provideAppTesting(),
                {
                    provide: ScrollingModeService,
                    useClass: ScrollingModeServiceStub,
                },
            ],
        }).compileComponents();

        fixture = TestBed.createComponent(ServersComponent);
        component = fixture.componentInstance;
        shellState = TestBed.inject(ShellStateService);
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });

    it('marks the servers route active and loads servers on init', async () => {
        fixture.detectChanges();
        await flushAsync();

        expect(component.servers().length).toBe(1);
        expect(shellState.isServersRoute()).toBe(true);
    });

    it('selects a row, mirrors it to the shell, and toggles off', async () => {
        fixture.detectChanges();
        await flushAsync();

        const first = component.servers()[0]!;
        component.onSelectServer(first);
        expect(shellState.selectedServer()).toEqual({
            id: '1.2.3.4:5000',
            name: 'Test Server',
            address: '1.2.3.4',
            port: 5000,
            currentPlayers: 8,
            maxPlayers: 32,
        });
        expect(component.isSelected('1.2.3.4:5000')).toBe(true);

        component.onSelectServer(first);
        expect(shellState.selectedServer()).toBeNull();
        expect(component.isSelected('1.2.3.4:5000')).toBe(false);
    });

    it('clears shell route state and selection on destroy', async () => {
        fixture.detectChanges();
        await flushAsync();

        component.onSelectServer(component.servers()[0]!);
        expect(shellState.selectedServer()).not.toBeNull();

        fixture.destroy();

        expect(shellState.isServersRoute()).toBe(false);
        expect(shellState.selectedServer()).toBeNull();
    });

    it('reports connected API status and telemetry after a successful fetch', async () => {
        tauriInvoke.mockImplementation((cmd: string) => {
            if (cmd === 'proxy_fetch') {
                return Promise.resolve(
                    xmlOf([
                        makeServer(),
                        makeServer({
                            id: '5.6.7.8:6000',
                            address: '5.6.7.8',
                            port: 6000,
                            currentPlayers: 4,
                        }),
                    ]),
                );
            }
            return Promise.resolve(null);
        });
        fixture.detectChanges();
        await flushAsync();

        expect(shellState.apiStatus()).toBe('connected');
        expect(shellState.serverCount()).toBe(2);
        expect(shellState.onlinePlayerCount()).toBe(12);
    });

    it('reports API error when every fetch attempt fails', async () => {
        tauriInvoke.mockRejectedValue(new Error('network gone'));
        fixture.detectChanges();
        // proxy_fetch retries twice with a 1s delay between attempts.
        await flushAsync(5000);

        expect(shellState.apiStatus()).toBe('error');
    });

    it('joins the selected server through the shell join handler', async () => {
        fixture.detectChanges();
        await flushAsync();

        component.onSelectServer(component.servers()[0]!);
        shellState.requestJoinSelectedServer();
        await flushAsync();

        expect(
            tauriInvoke.mock.calls.some(
                ([cmd, args]) =>
                    cmd === 'steam_launch_rwr' &&
                    String(args?.['argsText'] ?? '').includes(
                        'server_address=1.2.3.4 server_port=5000',
                    ),
            ),
        ).toBe(true);
    });

    it('orders default visible columns with ping right after playerCount', () => {
        const visibleOrder = SERVER_COLUMNS.filter(
            (col) => DEFAULT_SERVER_COLUMN_VISIBILITY[col.key],
        ).map((col) => col.key);

        expect(visibleOrder).toEqual([
            'name',
            'playerCount',
            'ping',
            'map',
            'playerNames',
            'action',
        ]);
    });

    it('defaults ping sort to ascending and keeps unpinged/timeout rows last in both directions', () => {
        const service = TestBed.inject(ServerService);
        const rows = [
            makeServer({ id: 'a:1', ping: undefined, pingStatus: 'idle' }),
            makeServer({ id: 'b:1', ping: 120, pingStatus: 'ok' }),
            makeServer({ id: 'c:1', ping: undefined, pingStatus: 'timeout' }),
            makeServer({ id: 'd:1', ping: 35, pingStatus: 'ok' }),
        ];

        component.onSortChange('ping');
        expect(component.sort()).toEqual({ field: 'ping', direction: 'asc' });
        expect(
            service.sortServers(rows, component.sort()).map((s) => s.id),
        ).toEqual(['d:1', 'b:1', 'a:1', 'c:1']);

        component.onSortChange('ping');
        expect(component.sort()).toEqual({ field: 'ping', direction: 'desc' });
        expect(
            service.sortServers(rows, component.sort()).map((s) => s.id),
        ).toEqual(['b:1', 'd:1', 'a:1', 'c:1']);
    });

    it('clears stale ping value and marks timeout when updateServerPing receives null', async () => {
        const service = TestBed.inject(ServerService);
        fixture.detectChanges();
        await flushAsync();

        service.updateServerPing('1.2.3.4:5000', 48);
        expect(service.serversSig()[0]?.ping).toBe(48);
        expect(service.serversSig()[0]?.pingStatus).toBe('ok');

        service.updateServerPing('1.2.3.4:5000', null);
        expect(service.serversSig()[0]?.ping).toBeUndefined();
        expect(service.serversSig()[0]?.pingStatus).toBe('timeout');
    });

    it('renders clickable app-ping-cell and removes ping button from action column', async () => {
        fixture.detectChanges();
        await flushAsync();
        fixture.detectChanges();

        const host: HTMLElement = fixture.nativeElement;
        const actionPingBtns = host.querySelectorAll(
            'tbody tr td:last-child button[aria-label*="Ping"], tbody tr td:last-child button[title*="Ping"]',
        );
        expect(actionPingBtns.length).toBe(0);

        const pingBtn = host.querySelector(
            'tbody tr app-ping-cell button',
        ) as HTMLButtonElement | null;
        expect(pingBtn).not.toBeNull();
        const pingSpy = vi.spyOn(component, 'onPingServer');
        pingBtn?.click();
        expect(pingSpy).toHaveBeenCalledTimes(1);
        expect(component.selectedServerId()).toBeNull();
    });

    afterEach(() => {
        vi.useRealTimers();
        const win = window as unknown as {
            __TAURI_INTERNALS__: TauriInternals | undefined;
            isTauri?: boolean;
        };
        win.__TAURI_INTERNALS__ = undefined;
        delete win.isTauri;
    });

    it('hydrates cached ping results on reload and skips re-pinging unless forced', async () => {
        const service = TestBed.inject(ServerService);
        const pingCalls: string[] = [];
        tauriInvoke.mockImplementation(
            (cmd: string, args?: Record<string, unknown>) => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve(xmlOf([makeServer()]));
                }
                if (cmd === 'ping_server') {
                    pingCalls.push(`${args?.['address']}:${args?.['port']}`);
                    return Promise.resolve(42);
                }
                return Promise.resolve(null);
            },
        );

        fixture.detectChanges();
        await flushAsync();

        // First load pings the unpinged server and caches its result.
        expect(pingCalls).toEqual(['1.2.3.4:5000']);
        expect(service.serversSig()[0]?.ping).toBe(42);
        expect(service.serversSig()[0]?.pingStatus).toBe('ok');

        // Re-entering / reloading keeps the cached ping and does not auto-ping again.
        component.loadData();
        await flushAsync();

        expect(pingCalls).toEqual(['1.2.3.4:5000']);
        expect(service.serversSig()[0]?.ping).toBe(42);
        expect(service.serversSig()[0]?.pingStatus).toBe('ok');

        // Explicit manual Ping All (force = true) re-pings it.
        component.onPingServers(true);
        await flushAsync();

        expect(pingCalls).toEqual(['1.2.3.4:5000', '1.2.3.4:5000']);
    });

    it('streams batch ping results as each server finishes instead of waiting for the slowest one', async () => {
        const service = TestBed.inject(ServerService);
        const fastServer = makeServer({
            id: '10.0.0.1:5000',
            address: '10.0.0.1',
            port: 5000,
        });
        const slowServer = makeServer({
            id: '10.0.0.2:5000',
            address: '10.0.0.2',
            port: 5000,
        });
        let resolveSlow!: (value: number) => void;
        const slowPromise = new Promise<number>((resolve) => {
            resolveSlow = resolve;
        });

        tauriInvoke.mockImplementation(
            (cmd: string, args?: Record<string, unknown>) => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve(xmlOf([fastServer, slowServer]));
                }
                if (cmd === 'ping_server') {
                    return args?.['address'] === fastServer.address
                        ? Promise.resolve(15)
                        : slowPromise;
                }
                return Promise.resolve(null);
            },
        );

        fixture.detectChanges();
        await flushAsync();

        // Fast server already displays latency and stops spinning while slow server is still pending.
        const beforeSlow = new Map(
            service.serversSig().map((s) => [s.id, s]),
        );
        expect(beforeSlow.get(fastServer.id)?.ping).toBe(15);
        expect(beforeSlow.get(fastServer.id)?.pingStatus).toBe('ok');
        expect(component.isServerPinging(fastServer.id)).toBe(false);
        expect(beforeSlow.get(slowServer.id)?.ping).toBeUndefined();
        expect(component.isServerPinging(slowServer.id)).toBe(true);

        // Resolving slow server streams its result in and clears the spinner.
        resolveSlow(120);
        await flushAsync();

        const afterSlow = new Map(service.serversSig().map((s) => [s.id, s]));
        expect(afterSlow.get(slowServer.id)?.ping).toBe(120);
        expect(afterSlow.get(slowServer.id)?.pingStatus).toBe('ok');
        expect(component.isServerPinging(slowServer.id)).toBe(false);
    });

    it('batch auto-ping skips already-measured rows while still pinging new rows', async () => {
        const serverA = makeServer({
            id: '1.1.1.1:1000',
            address: '1.1.1.1',
            port: 1000,
        });
        const serverB = makeServer({
            id: '2.2.2.2:2000',
            address: '2.2.2.2',
            port: 2000,
        });
        const pingCalls: string[] = [];
        tauriInvoke.mockImplementation(
            (cmd: string, args?: Record<string, unknown>) => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve(xmlOf([serverA, serverB]));
                }
                if (cmd === 'ping_server') {
                    const id = `${args?.['address']}:${args?.['port']}`;
                    pingCalls.push(id);
                    return Promise.resolve(id === serverA.id ? 30 : 85);
                }
                return Promise.resolve(null);
            },
        );

        TestBed.inject(ServerService).updateServerPing(serverA.id, 30);

        fixture.detectChanges();
        await flushAsync();

        expect(pingCalls).toEqual([serverB.id]);
        const byId = new Map(component.servers().map((s) => [s.id, s]));
        expect(byId.get(serverA.id)?.ping).toBe(30);
        expect(byId.get(serverB.id)?.ping).toBe(85);
    });
});
