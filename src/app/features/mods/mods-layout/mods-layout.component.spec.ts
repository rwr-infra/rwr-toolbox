import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../../testing/test-providers';
import { ModsLayoutComponent } from './mods-layout.component';

describe('ModsLayoutComponent', () => {
    let component: ModsLayoutComponent;
    let fixture: ComponentFixture<ModsLayoutComponent>;

    beforeEach(async () => {
        await TestBed.configureTestingModule({
            imports: [ModsLayoutComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(ModsLayoutComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
