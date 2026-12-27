import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../testing/test-providers';
import { PlayersComponent } from './players.component';

describe('PlayersComponent', () => {
    let component: PlayersComponent;
    let fixture: ComponentFixture<PlayersComponent>;

    beforeEach(async () => {
        const win = window as unknown as {
            __TAURI_INTERNALS__?: {
                invoke: (cmd: string) => Promise<unknown>;
            };
            isTauri?: boolean;
        };
        win.__TAURI_INTERNALS__ = {
            invoke: vi.fn((cmd: string) => {
                if (cmd === 'proxy_fetch') {
                    return Promise.resolve('<table></table>');
                }
                return Promise.resolve(null);
            }),
        };
        win.isTauri = true;

        await TestBed.configureTestingModule({
            imports: [PlayersComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(PlayersComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    afterEach(() => {
        const win = window as unknown as {
            __TAURI_INTERNALS__?: unknown;
            isTauri?: boolean;
        };
        delete win.__TAURI_INTERNALS__;
        delete win.isTauri;
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
