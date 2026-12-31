import { ComponentFixture, TestBed } from '@angular/core/testing';
import { firstValueFrom } from 'rxjs';

import { provideAppTesting } from '../../../testing/test-providers';
import { DashboardComponent } from './dashboard.component';
import { DashboardService } from './services/dashboard.service';
import { ServerService } from '../servers/services/server.service';
import { SettingsService } from '../../core/services/settings.service';
import { RextService } from '../rext/services/rext.service';
import { RWR_API_HOST } from '../../shared/constants/api.constants';
import type { Server } from '../../shared/models/server.models';
import type { RextScanView } from '../../shared/models/rext.models';

type TauriInternals = {
    invoke: (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
};

function makeServer(overrides: Partial<Server> = {}): Server {
    return {
        id: '1.2.3.4:5000',
        name: 'Fav Server',
        address: '1.2.3.4',
        port: 5000,
        country: 'DE',
        mapId: 'maps/mp/coop',
        map: 'coop',
        currentPlayers: 8,
        maxPlayers: 32,
        mode: 'COOP',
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

describe('DashboardComponent', () => {
    let component: DashboardComponent;
    let fixture: ComponentFixture<DashboardComponent>;
    let tauriInvoke: ReturnType<
        typeof vi.fn<
            (cmd: string, args?: Record<string, unknown>) => Promise<unknown>
        >
    >;

    beforeEach(async () => {
        tauriInvoke = vi.fn(
            (
                cmd: string,
                _args?: Record<string, unknown>,
            ): Promise<unknown> => {
                if (cmd === 'get_changelog') {
                    return Promise.resolve(
                        '# Changelog\n\n## [0.6.0] - 2026-12-20\n### Added\n\n- **Steam Workshop**: auto-detection via `steam_library`\n',
                    );
                }
                if (cmd === 'reveal_rwr_game_log') {
                    return Promise.resolve({ kind: 'ok' });
                }
                return Promise.resolve(null);
            },
        );
        const win = window as unknown as {
            __TAURI_INTERNALS__: TauriInternals | undefined;
        };
        win.__TAURI_INTERNALS__ = { invoke: tauriInvoke };

        await TestBed.configureTestingModule({
            imports: [DashboardComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(DashboardComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });

    it('reports the active RWR API host for dashboard display and probe', () => {
        const service = TestBed.inject(DashboardService);
        expect(service.apiEndpointHost()).toBe(RWR_API_HOST);
    });

    it('surfaces REXT quick action instead of RWRMI bundle and drops active online badge', () => {
        const host: HTMLElement = fixture.nativeElement;
        expect(host.querySelectorAll('a[href="/mods/install"]').length).toBe(0);
        expect(host.querySelectorAll('a[href="/mods/bundle"]').length).toBe(0);
        expect(host.querySelectorAll('a[href="/mods/rext"]').length).toBe(1);
        const activeCard = host.querySelector(
            'app-stat-card[labelKey="common.active_servers"]',
        );
        expect(activeCard).not.toBeNull();
        expect(activeCard?.querySelector('.bg-success')).toBeNull();
        expect(activeCard?.querySelector('.bg-error')).toBeNull();
    });

    it('parses first changelog bullet and dateLabel without welcome placeholder', async () => {
        const service = TestBed.inject(DashboardService);
        await service.syncChangelog();
        const activities = service.activities();
        expect(activities.some((a) => a.id === 'activity-welcome')).toBe(false);
        expect(activities.length).toBeGreaterThan(0);
        expect(activities[0]?.description).toBe(
            'Steam Workshop: auto-detection via steam_library',
        );
        expect(activities[0]?.dateLabel).toBe('2026-12-20');
    });

    it('renders clickable app-ping-cell for favorite servers', () => {
        const serverService = TestBed.inject(ServerService);
        const settingsService = TestBed.inject(SettingsService);
        vi.spyOn(settingsService, 'getFavorites').mockReturnValue([
            '1.2.3.4:5000',
        ]);
        (
            serverService as unknown as {
                serversState: { set: (value: Server[]) => void };
            }
        ).serversState.set([makeServer()]);
        fixture.detectChanges();

        const host: HTMLElement = fixture.nativeElement;
        const pingBtn = host.querySelector(
            'tbody tr app-ping-cell button',
        ) as HTMLButtonElement | null;
        expect(pingBtn).not.toBeNull();
        const pingSpy = vi.spyOn(component, 'onPingFavoriteServer');
        pingBtn?.click();
        expect(pingSpy).toHaveBeenCalledTimes(1);
    });

    it('renders deduplicated REXT update banner and quick-action badge with core first', () => {
        const rextService = TestBed.inject(RextService);
        const settingsService = TestBed.inject(SettingsService);
        (
            settingsService as unknown as {
                settingsState: { set: (value: unknown) => void };
            }
        ).settingsState.set({
            ...settingsService.settings(),
            gameInstallDirectory: 'C:/Games/RWR',
            workshopScanEnabled: true,
        });
        const scan: RextScanView = {
            core: {
                status: 'active',
                name: 'RExtCore',
                version: '1.0.0',
                rextcoreCompatVersion: '1.0.0',
                brokenReasons: [],
            },
            plugins: [],
            available: [
                {
                    name: 'alpha',
                    kind: 'plugin',
                    version: '1.5.0',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: true,
                    path: '/w1/alpha.rextpkg',
                    entryDll: 'alpha.dll',
                    dependencies: [],
                    modifiedMs: 1,
                    workshopItemId: '1',
                },
                {
                    name: 'Alpha',
                    kind: 'plugin',
                    version: '2.0.0',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: true,
                    path: '/w2/alpha.rextpkg',
                    entryDll: 'alpha.dll',
                    dependencies: [],
                    modifiedMs: 2,
                    workshopItemId: '2',
                },
                {
                    name: 'RExtCore',
                    kind: 'core',
                    version: '1.2.0-rc.1',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: true,
                    path: '/w1/core-rc.rextpkg',
                    entryDll: 'core.dll',
                    dependencies: [],
                    modifiedMs: 3,
                    workshopItemId: '3',
                },
                {
                    name: 'RExtCore',
                    kind: 'core',
                    version: '1.2.0',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: true,
                    path: '/w2/core.rextpkg',
                    entryDll: 'core.dll',
                    dependencies: [],
                    modifiedMs: 4,
                    workshopItemId: '4',
                },
                {
                    name: 'up-to-date',
                    kind: 'plugin',
                    version: '1.0.0',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: false,
                    path: '/w1/ok.rextpkg',
                    entryDll: 'ok.dll',
                    dependencies: [],
                    modifiedMs: 5,
                    workshopItemId: '5',
                },
            ],
            enabled: [],
            incompatible: [],
            warnings: [],
        };
        const rextInternal = rextService as unknown as {
            scanState: { set: (value: RextScanView | null) => void };
            scannedGameDirState: { set: (value: string | null) => void };
        };
        rextInternal.scannedGameDirState.set('C:/Games/RWR');
        rextInternal.scanState.set(scan);
        fixture.detectChanges();

        const host: HTMLElement = fixture.nativeElement;
        const banner = host.querySelector('[role="status"]');
        expect(banner?.textContent).toContain('RExtCore v1.2.0, Alpha v2.0.0');
        expect(banner?.querySelector('a[href="/mods/rext"]')).not.toBeNull();
        expect(
            host
                .querySelector('a[href="/mods/rext"] .tag-info')
                ?.textContent?.trim(),
        ).toBe('2');
    });

    it('hides REXT update banner when workshop scanning is disabled', () => {
        const rextService = TestBed.inject(RextService);
        const settingsService = TestBed.inject(SettingsService);
        vi.spyOn(settingsService, 'settings').mockReturnValue({
            ...settingsService.settings(),
            workshopScanEnabled: false,
        });
        (
            rextService as unknown as {
                scanState: { set: (value: RextScanView | null) => void };
            }
        ).scanState.set({
            core: null,
            plugins: [],
            available: [
                {
                    name: 'alpha',
                    kind: 'plugin',
                    version: '2.0.0',
                    rextcoreCompatVersion: '1.0.0',
                    compatible: true,
                    needsUpdate: true,
                    path: '/w1/alpha.rextpkg',
                    entryDll: 'alpha.dll',
                    dependencies: [],
                    modifiedMs: 1,
                    workshopItemId: '1',
                },
            ],
            enabled: [],
            incompatible: [],
            warnings: [],
        });
        fixture.detectChanges();

        expect(component.rextUpdateCount()).toBe(0);
        expect(
            (fixture.nativeElement as HTMLElement).querySelector(
                '[role="status"]',
            ),
        ).toBeNull();
    });

    it('silent REXT scan failure does not pollute RextService errorSig', async () => {
        const rextService = TestBed.inject(RextService);
        const settingsService = TestBed.inject(SettingsService);
        vi.spyOn(settingsService, 'getGameInstallDirectory').mockReturnValue(
            'C:/Games/RWR',
        );
        vi.spyOn(settingsService, 'getWorkshopScanEnabled').mockReturnValue(
            true,
        );
        tauriInvoke.mockImplementation((cmd: string) => {
            if (cmd === 'rext_scan') {
                return Promise.reject({
                    code: 'io_error',
                    message: 'disk offline',
                });
            }
            return Promise.resolve(null);
        });

        await firstValueFrom(
            rextService.scan({ preserveOnError: true, silent: true }),
        );

        expect(
            tauriInvoke.mock.calls.some(([cmd]) => cmd === 'rext_scan'),
        ).toBe(true);
        expect(rextService.errorSig()).toBeNull();
    });
});
