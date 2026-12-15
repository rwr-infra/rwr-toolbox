import {
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    OnInit,
    effect,
    inject,
    input,
    signal,
} from '@angular/core';
import { Subscription } from 'rxjs';
import { RextService } from './services/rext.service';

/**
 * Lazy manifest `preview` thumbnail of one scanned package (spec §3.2).
 *
 * Each row fetches its own preview on render; the service caches the result
 * (including "no preview") per package path. When a successful scan clears
 * that cache, the row refetches so a rebuilt package never keeps a stale
 * thumbnail. A missing or broken preview renders nothing — never an error
 * banner.
 */
@Component({
    selector: 'app-rext-preview',
    changeDetection: ChangeDetectionStrategy.OnPush,
    template: `
        @if (preview(); as src) {
            <img
                [src]="src"
                alt=""
                class="h-12 w-12 shrink-0 rounded-md object-cover"
                (error)="preview.set(null)"
            />
        }
    `,
})
export class RextPreviewComponent implements OnInit {
    readonly path = input.required<string>();

    private rextService = inject(RextService);
    private destroyRef = inject(DestroyRef);
    private subscription: Subscription | null = null;
    private skipInitialScanEffect = true;

    protected readonly preview = signal<string | null>(null);

    constructor() {
        // A successful scan clears the service cache; the row may be reused
        // by `@for` tracking, so refetch here instead of relying on `ngOnInit`.
        effect(() => {
            const scan = this.rextService.scanSig();
            if (this.skipInitialScanEffect) {
                this.skipInitialScanEffect = false;
                return;
            }
            if (scan) {
                this.load();
            }
        });

        this.destroyRef.onDestroy(() => {
            this.subscription?.unsubscribe();
        });
    }

    ngOnInit(): void {
        this.load();
    }

    private load(): void {
        this.subscription?.unsubscribe();
        this.preview.set(null);
        this.subscription = this.rextService
            .packagePreview(this.path())
            .subscribe((dataUrl) => this.preview.set(dataUrl));
    }
}
