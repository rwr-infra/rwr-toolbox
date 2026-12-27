import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../testing/test-providers';
import { HotkeysComponent } from './hotkeys.component';

describe('HotkeysComponent', () => {
    let component: HotkeysComponent;
    let fixture: ComponentFixture<HotkeysComponent>;

    beforeEach(async () => {
        const win = window as unknown as {
            __TAURI_INTERNALS__?: {
                invoke: (cmd: string) => Promise<unknown>;
            };
            isTauri?: boolean;
        };
        win.__TAURI_INTERNALS__ = {
            invoke: vi.fn((cmd: string) => {
                if (cmd === 'read_profiles') {
                    return Promise.resolve(
                        JSON.stringify({
                            version: 1,
                            activeProfileId: 'default',
                            profiles: [],
                        }),
                    );
                }
                return Promise.resolve(null);
            }),
        };
        win.isTauri = true;

        await TestBed.configureTestingModule({
            imports: [HotkeysComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(HotkeysComponent);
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
