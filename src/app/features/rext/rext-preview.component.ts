import {
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    ElementRef,
    HostListener,
    OnInit,
    ViewChild,
    computed,
    effect,
    inject,
    input,
    signal,
    untracked,
} from '@angular/core';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { Subscription } from 'rxjs';
import { RextService } from './services/rext.service';

const MIN_ZOOM = 50;
const MAX_ZOOM = 400;
const ZOOM_STEP = 25;
const VIEWPORT_PADDING_PX = 32;

/**
 * Lazy manifest `preview` thumbnail of one scanned package (spec §3.2).
 *
 * Each row fetches its own preview on render; the service caches the result
 * (including "no preview") per package path. Clicking the thumbnail opens the
 * already-loaded full-resolution data URL in a zoomable, focus-trapped lightbox.
 */
@Component({
    selector: 'app-rext-preview',
    changeDetection: ChangeDetectionStrategy.OnPush,
    imports: [TranslocoDirective, LucideDynamicIcon],
    template: `
        @if (preview(); as src) {
            <ng-container *transloco="let t">
                <button
                    #triggerButton
                    type="button"
                    class="h-12 w-12 shrink-0 overflow-hidden rounded-md border border-subtle bg-base-200 cursor-zoom-in transition-colors hover:border-primary focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-primary"
                    [title]="t('rext.preview.openHint')"
                    [attr.aria-label]="
                        label()
                            ? t('rext.preview.openAria', { name: label() })
                            : t('rext.preview.openHint')
                    "
                    (click)="openLightbox($event)"
                >
                    <img
                        [src]="src"
                        [alt]="label()"
                        class="h-full w-full object-cover"
                        (error)="onImageError()"
                    />
                </button>

                @if (lightboxOpen()) {
                    <div
                        class="fixed inset-0 z-30 flex items-center justify-center p-4 scrim-backdrop"
                        role="dialog"
                        aria-modal="true"
                        [attr.aria-label]="label() || t('rext.preview.title')"
                        (click)="onBackdropClick($event)"
                    >
                        <div
                            #dialogRoot
                            tabindex="-1"
                            class="flex h-[85vh] w-full max-w-5xl flex-col overflow-hidden rounded-box border border-strong bg-base-100 shadow-xl outline-none"
                            (click)="$event.stopPropagation()"
                        >
                            <div
                                class="flex shrink-0 flex-wrap items-center justify-between gap-2 border-b border-subtle bg-elevated px-4 py-2.5"
                            >
                                <div class="flex min-w-0 items-center gap-2">
                                    <svg
                                        lucideIcon="maximize-2"
                                        class="h-4 w-4 shrink-0 text-primary"
                                    ></svg>
                                    <h3
                                        class="truncate text-sm font-semibold text-base-content"
                                    >
                                        {{ label() || t('rext.preview.title') }}
                                    </h3>
                                </div>
                                <div class="flex shrink-0 items-center gap-1">
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs btn-square"
                                        [disabled]="zoom() <= minZoom"
                                        [title]="t('rext.preview.zoomOut')"
                                        [attr.aria-label]="
                                            t('rext.preview.zoomOut')
                                        "
                                        (click)="zoomOut()"
                                    >
                                        <svg
                                            lucideIcon="zoom-out"
                                            class="h-4 w-4"
                                        ></svg>
                                    </button>
                                    <span
                                        class="min-w-[3.25rem] text-center font-mono text-xs tabular-nums text-base-content/70"
                                    >
                                        {{ zoom() }}%
                                    </span>
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs btn-square"
                                        [disabled]="zoom() >= maxZoom"
                                        [title]="t('rext.preview.zoomIn')"
                                        [attr.aria-label]="
                                            t('rext.preview.zoomIn')
                                        "
                                        (click)="zoomIn()"
                                    >
                                        <svg
                                            lucideIcon="zoom-in"
                                            class="h-4 w-4"
                                        ></svg>
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs btn-square"
                                        [disabled]="zoom() === 100"
                                        [title]="t('rext.preview.reset')"
                                        [attr.aria-label]="
                                            t('rext.preview.reset')
                                        "
                                        (click)="resetZoom()"
                                    >
                                        <svg
                                            lucideIcon="rotate-ccw"
                                            class="h-4 w-4"
                                        ></svg>
                                    </button>
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-xs btn-square"
                                        [title]="t('rext.preview.close')"
                                        [attr.aria-label]="
                                            t('rext.preview.close')
                                        "
                                        (click)="closeLightbox()"
                                    >
                                        <svg
                                            lucideIcon="x"
                                            class="h-4 w-4"
                                        ></svg>
                                    </button>
                                </div>
                            </div>

                            <div
                                #viewportFrame
                                class="relative min-h-0 flex-1 overflow-hidden bg-base-200"
                            >
                                <div
                                    tabindex="0"
                                    class="custom-scrollbar flex h-full w-full overflow-auto p-4 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-primary"
                                    (wheel)="onWheel($event)"
                                >
                                    <div class="m-auto shrink-0">
                                        <img
                                            [src]="src"
                                            [alt]="label()"
                                            [class]="imageClass()"
                                            [style.width.px]="displaySize()?.width ?? null"
                                            [style.height.px]="displaySize()?.height ?? null"
                                            (load)="onLightboxImageLoad($event)"
                                            (dblclick)="toggleDoubleZoom()"
                                            (error)="onImageError()"
                                        />
                                    </div>
                                </div>
                            </div>
                        </div>
                    </div>
                }
            </ng-container>
        }
    `,
})
export class RextPreviewComponent implements OnInit {
    readonly path = input.required<string>();
    readonly label = input<string>('');

    private dialogRootEl: HTMLElement | null = null;
    @ViewChild('dialogRoot')
    private set dialogRootRef(ref: ElementRef<HTMLElement> | undefined) {
        const el = ref?.nativeElement ?? null;
        const mounted = el !== null && el !== this.dialogRootEl;
        this.dialogRootEl = el;
        if (mounted && this.lightboxOpen()) {
            el.focus();
        }
    }

    @ViewChild('triggerButton')
    private triggerButton?: ElementRef<HTMLButtonElement>;

    private viewportEl: HTMLElement | null = null;
    @ViewChild('viewportFrame')
    private set viewportRef(ref: ElementRef<HTMLElement> | undefined) {
        const el = ref?.nativeElement ?? null;
        if (el === this.viewportEl) return;
        this.resizeObserver?.disconnect();
        this.viewportEl = el;
        if (!el) return;
        this.measureViewport();
        if (typeof ResizeObserver !== 'undefined') {
            this.resizeObserver = new ResizeObserver(() =>
                this.measureViewport(),
            );
            this.resizeObserver.observe(el);
        }
    }

    private rextService = inject(RextService);
    private destroyRef = inject(DestroyRef);
    private subscription: Subscription | null = null;
    private resizeObserver: ResizeObserver | null = null;
    private previousFocus: HTMLElement | null = null;
    private skipInitialScanEffect = true;

    protected readonly minZoom = MIN_ZOOM;
    protected readonly maxZoom = MAX_ZOOM;
    protected readonly preview = signal<string | null>(null);
    protected readonly lightboxOpen = signal(false);
    protected readonly zoom = signal(100);

    private readonly naturalSize = signal<{ width: number; height: number } | null>(
        null,
    );
    private readonly viewportSize = signal<{ width: number; height: number } | null>(
        null,
    );

    /**
     * Baseline fitted dimensions computed once from natural aspect ratio and
     * available viewport size, so every zoom level (50%..400%) scales both
     * axes proportionally from the same 100% baseline.
     */
    private readonly fittedSize = computed(() => {
        const natural = this.naturalSize();
        const vp = this.viewportSize();
        if (!natural || !vp || natural.width <= 0 || natural.height <= 0) {
            return null;
        }
        const scale = Math.min(
            vp.width / natural.width,
            vp.height / natural.height,
            1,
        );
        return {
            width: natural.width * scale,
            height: natural.height * scale,
        };
    });

    protected readonly displaySize = computed(() => {
        const base = this.fittedSize();
        if (!base) return null;
        const factor = this.zoom() / 100;
        return {
            width: Math.max(1, Math.round(base.width * factor)),
            height: Math.max(1, Math.round(base.height * factor)),
        };
    });

    protected readonly imageClass = computed(() =>
        this.zoom() <= 100
            ? 'block max-w-none rounded-md cursor-zoom-in select-none'
            : 'block max-w-none rounded-md cursor-zoom-out select-none',
    );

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
                untracked(() => this.load());
            }
        });

        this.destroyRef.onDestroy(() => {
            this.subscription?.unsubscribe();
            this.resizeObserver?.disconnect();
            this.resizeObserver = null;
            if (this.lightboxOpen()) {
                this.restoreFocus();
            }
        });
    }

    ngOnInit(): void {
        this.load();
    }

    protected openLightbox(event: MouseEvent): void {
        event.stopPropagation();
        this.previousFocus =
            document.activeElement instanceof HTMLElement
                ? document.activeElement
                : (this.triggerButton?.nativeElement ?? null);
        this.zoom.set(100);
        this.naturalSize.set(null);
        this.lightboxOpen.set(true);
    }

    protected closeLightbox(): void {
        if (!this.lightboxOpen()) return;
        this.lightboxOpen.set(false);
        this.zoom.set(100);
        this.restoreFocus();
    }

    protected onBackdropClick(event: MouseEvent): void {
        if (event.target === event.currentTarget) {
            this.closeLightbox();
        }
    }

    protected onLightboxImageLoad(event: Event): void {
        const img = event.target as HTMLImageElement | null;
        if (!img || img.naturalWidth <= 0 || img.naturalHeight <= 0) return;
        this.naturalSize.set({
            width: img.naturalWidth,
            height: img.naturalHeight,
        });
        this.measureViewport();
    }

    protected onImageError(): void {
        this.closeLightbox();
        this.preview.set(null);
    }

    protected zoomIn(): void {
        this.zoom.update((z) => Math.min(MAX_ZOOM, z + ZOOM_STEP));
    }

    protected zoomOut(): void {
        this.zoom.update((z) => Math.max(MIN_ZOOM, z - ZOOM_STEP));
    }

    protected resetZoom(): void {
        this.zoom.set(100);
    }

    protected toggleDoubleZoom(): void {
        this.zoom.update((z) => (z === 100 ? 200 : 100));
    }

    protected onWheel(event: WheelEvent): void {
        if (event.deltaY === 0) return;
        event.preventDefault();
        if (event.deltaY < 0) {
            this.zoomIn();
        } else {
            this.zoomOut();
        }
    }

    @HostListener('document:keydown', ['$event'])
    protected onKeydown(event: KeyboardEvent): void {
        if (!this.lightboxOpen()) return;
        // Yield to higher-priority shell overlays (command palette, shortcuts).
        if (document.querySelector('[data-shell-overlay]')) return;
        if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            this.closeLightbox();
            return;
        }
        if (event.key !== 'Tab') return;
        const root = this.dialogRootEl;
        if (!root) return;
        const focusable = Array.from(
            root.querySelectorAll<HTMLElement>(
                'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [tabindex]:not([tabindex="-1"])',
            ),
        );
        if (focusable.length === 0) {
            event.preventDefault();
            root.focus();
            return;
        }
        const first = focusable[0]!;
        const last = focusable[focusable.length - 1]!;
        const active = document.activeElement;
        if (event.shiftKey) {
            if (active === first || active === root || !root.contains(active)) {
                event.preventDefault();
                last.focus();
            }
        } else if (active === last || !root.contains(active)) {
            event.preventDefault();
            first.focus();
        }
    }

    private measureViewport(): void {
        const el = this.viewportEl;
        if (!el) return;
        const width = Math.max(1, el.clientWidth - VIEWPORT_PADDING_PX);
        const height = Math.max(1, el.clientHeight - VIEWPORT_PADDING_PX);
        this.viewportSize.set({ width, height });
    }

    private restoreFocus(): void {
        const target = this.previousFocus ?? this.triggerButton?.nativeElement;
        this.previousFocus = null;
        if (target && target.isConnected) {
            target.focus();
        }
    }

    private load(): void {
        this.subscription?.unsubscribe();
        const hadLightbox = this.lightboxOpen();
        const prevSrc = this.preview();
        this.subscription = this.rextService
            .packagePreview(this.path())
            .subscribe((dataUrl) => {
                if (dataUrl === prevSrc && dataUrl !== null) {
                    return;
                }
                this.preview.set(dataUrl);
                if (!dataUrl) {
                    this.naturalSize.set(null);
                    this.closeLightbox();
                } else if (hadLightbox) {
                    this.naturalSize.set(null);
                }
            });
    }
}
