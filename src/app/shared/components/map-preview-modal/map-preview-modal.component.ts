import {
    AfterViewInit,
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    ElementRef,
    HostListener,
    ViewChild,
    computed,
    effect,
    inject,
    input,
    output,
    signal,
} from '@angular/core';
import { Router } from '@angular/router';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { EmptyStateComponent } from '../empty-state/empty-state.component';
import {
    MapPreviewService,
    MapPreviewTarget,
    MapPreviewView,
} from '../../services/map-preview.service';

const MIN_ZOOM = 1;
const MAX_ZOOM = 4;
const ZOOM_STEP = 0.5;

@Component({
    selector: 'app-map-preview-modal',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, EmptyStateComponent],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './map-preview-modal.component.html',
})
export class MapPreviewModalComponent implements AfterViewInit {
    private mapPreviewService = inject(MapPreviewService);
    private router = inject(Router);
    private destroyRef = inject(DestroyRef);

    @ViewChild('dialogRoot')
    private dialogRoot?: ElementRef<HTMLElement>;

    readonly target = input.required<MapPreviewTarget>();
    readonly close = output<void>();

    readonly preview = signal<MapPreviewView | null>(null);
    readonly loading = signal(false);
    readonly errorKey = signal<string | null>(null);
    readonly folderErrorKey = signal<string | null>(null);
    readonly hasGameDir = signal(true);

    readonly zoom = signal(1);
    readonly panX = signal(0);
    readonly panY = signal(0);
    readonly dragging = signal(false);

    readonly zoomPercent = computed(() => Math.round(this.zoom() * 100));
    readonly imageTransform = computed(
        () =>
            `translate3d(${this.panX()}px, ${this.panY()}px, 0) scale(${this.zoom()})`,
    );

    private requestId = 0;
    private dragStartX = 0;
    private dragStartY = 0;
    private panStartX = 0;
    private panStartY = 0;
    private previousFocus: HTMLElement | null = null;

    constructor() {
        this.previousFocus =
            document.activeElement instanceof HTMLElement
                ? document.activeElement
                : null;

        effect(() => {
            const current = this.target();
            void this.load(current);
        });

        this.destroyRef.onDestroy(() => {
            this.requestId += 1;
            this.previousFocus?.focus();
            this.previousFocus = null;
        });
    }

    ngAfterViewInit(): void {
        this.dialogRoot?.nativeElement.focus();
    }

    @HostListener('document:keydown', ['$event'])
    onKeydown(event: KeyboardEvent): void {
        // Yield keyboard ownership while a higher shell overlay is open.
        if (document.querySelector('[data-shell-overlay]')) return;
        if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            this.close.emit();
            return;
        }
        if (this.preview() && !this.loading()) {
            if (event.key === '+' || event.key === '=') {
                this.zoomIn();
                return;
            }
            if (event.key === '-') {
                this.zoomOut();
                return;
            }
            if (event.key === '0') {
                this.resetView();
                return;
            }
        }
        if (event.key !== 'Tab') return;
        const root = this.dialogRoot?.nativeElement;
        if (!root) return;
        const focusable = Array.from(
            root.querySelectorAll<HTMLElement>(
                'button:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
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

    async load(target: MapPreviewTarget): Promise<void> {
        const req = ++this.requestId;
        this.resetView();
        this.preview.set(null);
        this.errorKey.set(null);
        this.folderErrorKey.set(null);
        const gameDir = this.mapPreviewService.getGameDir();
        this.hasGameDir.set(gameDir !== null);
        if (!gameDir) {
            this.loading.set(false);
            return;
        }

        this.loading.set(true);
        try {
            const view = await this.mapPreviewService.loadPreview(target.mapId);
            if (req !== this.requestId || this.destroyRef.destroyed) return;
            this.preview.set(view);
        } catch {
            if (req !== this.requestId || this.destroyRef.destroyed) return;
            this.errorKey.set('mapPreview.errors.loadFailed');
        } finally {
            if (req === this.requestId) {
                this.loading.set(false);
            }
        }
    }

    zoomIn(): void {
        this.zoom.update((z) =>
            Math.min(MAX_ZOOM, +(z + ZOOM_STEP).toFixed(2)),
        );
    }

    zoomOut(): void {
        const next = Math.max(MIN_ZOOM, +(this.zoom() - ZOOM_STEP).toFixed(2));
        this.zoom.set(next);
        if (next === MIN_ZOOM) {
            this.resetView();
        }
    }

    resetView(): void {
        this.zoom.set(1);
        this.panX.set(0);
        this.panY.set(0);
        this.dragging.set(false);
    }

    onWheel(event: WheelEvent): void {
        if (!this.preview() || event.deltaY === 0) return;
        event.preventDefault();
        if (event.deltaY < 0) {
            this.zoomIn();
        } else {
            this.zoomOut();
        }
    }

    onImageError(): void {
        this.mapPreviewService.evictPreview(this.target().mapId);
        this.preview.set(null);
        this.resetView();
        this.errorKey.set('mapPreview.errors.loadFailed');
    }

    onPointerDown(event: PointerEvent): void {
        if (this.zoom() <= 1 || event.button !== 0) return;
        this.dragging.set(true);
        this.dragStartX = event.clientX;
        this.dragStartY = event.clientY;
        this.panStartX = this.panX();
        this.panStartY = this.panY();
        (event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
    }

    onPointerMove(event: PointerEvent): void {
        if (!this.dragging()) return;
        this.panX.set(this.panStartX + (event.clientX - this.dragStartX));
        this.panY.set(this.panStartY + (event.clientY - this.dragStartY));
    }

    onPointerUp(event: PointerEvent): void {
        if (!this.dragging()) return;
        this.dragging.set(false);
        try {
            (event.currentTarget as HTMLElement).releasePointerCapture(
                event.pointerId,
            );
        } catch {
            // Pointer capture already released.
        }
    }

    async onOpenFolder(): Promise<void> {
        this.folderErrorKey.set(null);
        try {
            await this.mapPreviewService.revealFolder(
                this.target().mapId,
                this.preview()?.mapDir,
            );
        } catch {
            if (!this.destroyRef.destroyed) {
                this.folderErrorKey.set('mapPreview.errors.openFolderFailed');
            }
        }
    }

    onGoToSettings(): void {
        this.close.emit();
        void this.router.navigate(['/settings']);
    }

    onBackdropClick(event: MouseEvent): void {
        if (event.target === event.currentTarget) {
            this.close.emit();
        }
    }

    formatBytes(bytes: number): string {
        if (bytes < 1024) return `${bytes} B`;
        if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
        return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
    }
}
