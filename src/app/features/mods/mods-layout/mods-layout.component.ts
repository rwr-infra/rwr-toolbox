import {
    Component,
    DestroyRef,
    inject,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    Router,
    RouterLink,
    RouterLinkActive,
    RouterOutlet,
    NavigationEnd,
} from '@angular/router';
import { TranslocoDirective } from '@jsverse/transloco';

@Component({
    selector: 'app-mods-layout',
    imports: [
        RouterOutlet,
        RouterLink,
        RouterLinkActive,
        LucideDynamicIcon,
        TranslocoDirective,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './mods-layout.component.html',
})
export class ModsLayoutComponent {
    /** Whether the active child is the standalone REXT page (no tabs). */
    protected readonly rextActive = signal(
        inject(Router).url.startsWith('/mods/rext'),
    );

    constructor() {
        const router = inject(Router);
        const subscription = router.events.subscribe((event) => {
            if (event instanceof NavigationEnd) {
                this.rextActive.set(
                    event.urlAfterRedirects.startsWith('/mods/rext'),
                );
            }
        });
        inject(DestroyRef).onDestroy(() => subscription.unsubscribe());
    }
}
