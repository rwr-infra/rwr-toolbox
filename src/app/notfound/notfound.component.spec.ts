import { ComponentFixture, TestBed } from '@angular/core/testing';

import { provideAppTesting } from '../../testing/test-providers';
import { NotfoundComponent } from './notfound.component';

describe('NotfoundComponent', () => {
    let component: NotfoundComponent;
    let fixture: ComponentFixture<NotfoundComponent>;

    beforeEach(async () => {
        await TestBed.configureTestingModule({
            imports: [NotfoundComponent],
            providers: [...provideAppTesting()],
        }).compileComponents();

        fixture = TestBed.createComponent(NotfoundComponent);
        component = fixture.componentInstance;
        fixture.detectChanges();
    });

    it('should create', () => {
        expect(component).toBeTruthy();
    });
});
