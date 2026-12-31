import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../../../testing/test-providers';
import { BundleComponent } from './bundle.component';

describe('BundleComponent', () => {
    let component: BundleComponent;
    let fixture: ComponentFixture<BundleComponent>;

    beforeEach(async () => {
        await TestBed.configureTestingModule({
            imports: [BundleComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(BundleComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
