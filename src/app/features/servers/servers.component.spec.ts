import {
    ComponentFixture,
    TestBed,
    fakeAsync,
    tick,
} from '@angular/core/testing';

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
    let tauriInvoke: jasmine.Spy<
        (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
    >;

    beforeEach(async () => {
        tauriInvoke = jasmine
            .createSpy<
                (
                    cmd: string,
                    args?: Record<string, unknown>,
                ) => Promise<unknown>
            >()
            .and.callFake((cmd: string) => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve(xmlOf([makeServer()]));
                }
                return Promise.resolve(null);
            });
        // One-line reason: `__TAURI_INTERNALS__` only exists inside the
        // Tauri webview; the test browser window needs the explicit shape.
        const win = window as unknown as {
            __TAURI_INTERNALS__: TauriInternals | undefined;
        };
        win.__TAURI_INTERNALS__ = { invoke: tauriInvoke };

        await TestBed.configureTestingModule({
            imports: [ServersComponent],
            providers: [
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

    it('marks the servers route active and loads servers on init', fakeAsync(() => {
        fixture.detectChanges();
        tick();

        expect(component.servers().length).toBe(1);
        expect(shellState.isServersRoute()).toBeTrue();
    }));

    it('selects a row, mirrors it to the shell, and toggles off', fakeAsync(() => {
        fixture.detectChanges();
        tick();

        component.onSelectServer(component.servers()[0]);
        expect(shellState.selectedServer()).toEqual({
            id: '1.2.3.4:5000',
            name: 'Test Server',
            address: '1.2.3.4',
            port: 5000,
            currentPlayers: 8,
            maxPlayers: 32,
        });
        expect(component.isSelected('1.2.3.4:5000')).toBeTrue();

        component.onSelectServer(component.servers()[0]);
        expect(shellState.selectedServer()).toBeNull();
        expect(component.isSelected('1.2.3.4:5000')).toBeFalse();
    }));

    it('clears shell route state and selection on destroy', fakeAsync(() => {
        fixture.detectChanges();
        tick();

        component.onSelectServer(component.servers()[0]);
        expect(shellState.selectedServer()).not.toBeNull();

        fixture.destroy();

        expect(shellState.isServersRoute()).toBeFalse();
        expect(shellState.selectedServer()).toBeNull();
    }));

    it('reports connected API status and telemetry after a successful fetch', fakeAsync(() => {
        tauriInvoke.and.callFake((cmd: string) => {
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
        tick();

        expect(shellState.apiStatus()).toBe('connected');
        expect(shellState.serverCount()).toBe(2);
        expect(shellState.onlinePlayerCount()).toBe(12);
    }));

    it('reports API error when every fetch attempt fails', fakeAsync(() => {
        tauriInvoke.and.rejectWith(new Error('network gone'));
        fixture.detectChanges();
        // proxy_fetch retries twice with a 1s delay between attempts.
        tick(5000);

        expect(shellState.apiStatus()).toBe('error');
    }));

    it('joins the selected server through the shell join handler', fakeAsync(() => {
        fixture.detectChanges();
        tick();

        component.onSelectServer(component.servers()[0]);
        shellState.requestJoinSelectedServer();
        tick();

        expect(tauriInvoke).toHaveBeenCalledWith('steam_launch_rwr', {
            argsText: jasmine.stringContaining(
                'server_address=1.2.3.4 server_port=5000',
            ),
        });
    }));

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

    it('clears stale ping value and marks timeout when updateServerPing receives null', fakeAsync(() => {
        const service = TestBed.inject(ServerService);
        fixture.detectChanges();
        tick();

        service.updateServerPing('1.2.3.4:5000', 48);
        expect(service.serversSig()[0].ping).toBe(48);
        expect(service.serversSig()[0].pingStatus).toBe('ok');

        service.updateServerPing('1.2.3.4:5000', null);
        expect(service.serversSig()[0].ping).toBeUndefined();
        expect(service.serversSig()[0].pingStatus).toBe('timeout');
    }));

    it('renders clickable app-ping-cell and removes ping button from action column', fakeAsync(() => {
        fixture.detectChanges();
        tick();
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
        const pingSpy = spyOn(component, 'onPingServer');
        pingBtn?.click();
        expect(pingSpy).toHaveBeenCalledTimes(1);
        expect(component.selectedServerId()).toBeNull();
    }));
});
