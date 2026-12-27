import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../../testing/test-providers';
import { LocalComponent } from './local.component';

describe('LocalComponent', () => {
    let component: LocalComponent;
    let fixture: ComponentFixture<LocalComponent>;

    beforeEach(async () => {
        await TestBed.configureTestingModule({
            imports: [LocalComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(LocalComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
