import { ComponentFixture, TestBed } from '@angular/core/testing';
import { provideTransloco } from '@jsverse/transloco';
import { provideHttpClient } from '@angular/common/http';
import { provideHttpClientTesting } from '@angular/common/http/testing';
import { provideRouter } from '@angular/router';

import { DashboardComponent } from './dashboard.component';
import { DashboardService } from './services/dashboard.service';
import { ServerService } from '../servers/services/server.service';
import { SettingsService } from '../../core/services/settings.service';
import { RWR_API_HOST } from '../../shared/constants/api.constants';
import type { Server } from '../../shared/models/server.models';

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
                if (cmd === 'get_changelog') {
                    return Promise.resolve(
                        '# Changelog\n\n## [0.6.0] - 2026-12-20\n### Added\n\n- **Steam Workshop**: auto-detection via `steam_library`\n',
                    );
                }
                if (cmd === 'reveal_rwr_game_log') {
                    return Promise.resolve({ kind: 'ok' });
                }
                return Promise.resolve(null);
            });
        const win = window as unknown as {
            __TAURI_INTERNALS__: TauriInternals | undefined;
        };
        win.__TAURI_INTERNALS__ = { invoke: tauriInvoke };

        await TestBed.configureTestingModule({
            imports: [DashboardComponent],
            providers: [
                provideRouter([]),
                provideHttpClient(),
                provideHttpClientTesting(),
                provideTransloco({
                    config: {
                        availableLangs: ['en', 'zh'],
                        defaultLang: 'en',
                    },
                }),
            ],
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
        expect(activities.some((a) => a.id === 'activity-welcome')).toBeFalse();
        expect(activities.length).toBeGreaterThan(0);
        expect(activities[0].description).toBe(
            'Steam Workshop: auto-detection via steam_library',
        );
        expect(activities[0].dateLabel).toBe('2026-12-20');
    });

    it('renders clickable app-ping-cell for favorite servers', () => {
        const serverService = TestBed.inject(ServerService);
        const settingsService = TestBed.inject(SettingsService);
        spyOn(settingsService, 'getFavorites').and.returnValue([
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
        const pingSpy = spyOn(component, 'onPingFavoriteServer');
        pingBtn?.click();
        expect(pingSpy).toHaveBeenCalledTimes(1);
    });
});
