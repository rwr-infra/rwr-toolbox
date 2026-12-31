import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../../testing/test-providers';
import { InstallComponent } from './install.component';

describe('InstallComponent', () => {
    let component: InstallComponent;
    let fixture: ComponentFixture<InstallComponent>;

    beforeEach(async () => {
        await TestBed.configureTestingModule({
            imports: [InstallComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(InstallComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
