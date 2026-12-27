import {
    AfterViewInit,
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    ElementRef,
    HostListener,
    ViewChild,
    effect,
    inject,
    input,
    output,
    signal,
} from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import { EmptyStateComponent } from '../../shared/components';
import {
    RextPluginFileContentView,
    RextPluginFileEntryView,
    RextPluginFileKind,
} from '../../shared/models/rext.models';
import { RextService } from './services/rext.service';

export interface RextFilesModalTarget {
    pluginName: string;
    kind: RextPluginFileKind;
}

@Component({
    selector: 'app-rext-files-modal',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, EmptyStateComponent],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './rext-files-modal.component.html',
})
export class RextFilesModalComponent implements AfterViewInit {
    private rextService = inject(RextService);
    private transloco = inject(TranslocoService);
    private destroyRef = inject(DestroyRef);

    @ViewChild('dialogRoot')
    private dialogRoot?: ElementRef<HTMLElement>;

    readonly target = input.required<RextFilesModalTarget>();
    readonly close = output<void>();

    readonly files = signal<RextPluginFileEntryView[]>([]);
    readonly selectedRelPath = signal<string | null>(null);
    readonly content = signal<RextPluginFileContentView | null>(null);
    readonly loadingList = signal(false);
    readonly loadingFile = signal(false);
    readonly errorMessage = signal<string | null>(null);
    readonly folderErrorMessage = signal<string | null>(null);
    readonly copiedRelPath = signal<string | null>(null);
    readonly copyErrorMessage = signal<string | null>(null);

    private listRequestId = 0;
    private readRequestId = 0;
    private targetGeneration = 0;
    private copyTimer: number | null = null;
    private previousFocus: HTMLElement | null = null;

    constructor() {
        this.previousFocus =
            document.activeElement instanceof HTMLElement
                ? document.activeElement
                : null;

        // Reload whenever target plugin or kind changes (even without remounting).
        effect(() => {
            const current = this.target();
            void this.loadFiles(current);
        });

        this.destroyRef.onDestroy(() => {
            this.listRequestId += 1;
            this.readRequestId += 1;
            this.clearCopyTimer();
            this.previousFocus?.focus();
            this.previousFocus = null;
        });
    }

    ngAfterViewInit(): void {
        this.dialogRoot?.nativeElement.focus();
    }

    @HostListener('document:keydown', ['$event'])
    onKeydown(event: KeyboardEvent): void {
        if (document.querySelector('[data-shell-overlay]')) return;
        if (event.key === 'Escape') {
            event.preventDefault();
            event.stopPropagation();
            this.close.emit();
            return;
        }
        if (event.key !== 'Tab') return;
        const root = this.dialogRoot?.nativeElement;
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

    async loadFiles(current = this.target()): Promise<void> {
        const listReq = ++this.listRequestId;
        this.targetGeneration += 1;
        this.readRequestId += 1;
        this.resetCopyFeedback();
        this.loadingList.set(true);
        this.loadingFile.set(false);
        this.errorMessage.set(null);
        this.folderErrorMessage.set(null);
        this.content.set(null);
        this.selectedRelPath.set(null);

        try {
            const list = await this.rextService.listPluginFiles(
                current.pluginName,
                current.kind,
            );
            if (listReq !== this.listRequestId) return;
            this.files.set(list);
            const first = list[0];
            if (first) {
                await this.selectFile(first.relPath, current);
            }
        } catch (err) {
            if (listReq !== this.listRequestId) return;
            this.files.set([]);
            this.errorMessage.set(
                this.formatLocalizedError('rext.files.loadFailed', err),
            );
        } finally {
            if (listReq === this.listRequestId) {
                this.loadingList.set(false);
            }
        }
    }

    async selectFile(relPath: string, current = this.target()): Promise<void> {
        const readReq = ++this.readRequestId;
        this.resetCopyFeedback();
        this.selectedRelPath.set(relPath);
        this.loadingFile.set(true);
        this.errorMessage.set(null);
        this.content.set(null);

        try {
            const result = await this.rextService.readPluginFile(
                current.pluginName,
                current.kind,
                relPath,
            );
            if (readReq !== this.readRequestId) return;
            this.content.set(result);
        } catch (err) {
            if (readReq !== this.readRequestId) return;
            this.errorMessage.set(
                this.formatLocalizedError('rext.files.readFailed', err),
            );
        } finally {
            if (readReq === this.readRequestId) {
                this.loadingFile.set(false);
            }
        }
    }

    async onOpenDir(): Promise<void> {
        const { pluginName, kind } = this.target();
        const gen = this.targetGeneration;
        this.folderErrorMessage.set(null);
        try {
            await this.rextService.openPluginDir(pluginName, kind);
        } catch (err) {
            if (gen !== this.targetGeneration || this.destroyRef.destroyed) {
                return;
            }
            this.folderErrorMessage.set(
                this.formatLocalizedError('rext.files.openFolderFailed', err),
            );
        }
    }

    async onCopy(): Promise<void> {
        const text = this.content()?.content;
        const relPath = this.selectedRelPath();
        const readGen = this.readRequestId;
        if (!text || !relPath) return;
        this.copyErrorMessage.set(null);
        try {
            await writeText(text);
            if (readGen !== this.readRequestId || this.destroyRef.destroyed) {
                return;
            }
            this.clearCopyTimer();
            this.copiedRelPath.set(relPath);
            this.copyTimer = window.setTimeout(() => {
                this.copiedRelPath.set(null);
                this.copyTimer = null;
            }, 1500);
        } catch (err) {
            if (readGen !== this.readRequestId || this.destroyRef.destroyed) {
                return;
            }
            this.copyErrorMessage.set(
                this.formatLocalizedError('rext.files.copyFailed', err),
            );
        }
    }

    isCopied(): boolean {
        const rel = this.selectedRelPath();
        return rel !== null && this.copiedRelPath() === rel;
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

    private clearCopyTimer(): void {
        if (this.copyTimer !== null) {
            window.clearTimeout(this.copyTimer);
            this.copyTimer = null;
        }
    }

    private resetCopyFeedback(): void {
        this.clearCopyTimer();
        this.copiedRelPath.set(null);
        this.copyErrorMessage.set(null);
    }

    private formatLocalizedError(key: string, err: unknown): string {
        const code =
            typeof err === 'object' && err !== null && 'code' in err
                ? String(err.code)
                : '';
        const knownCodes: Record<string, true> = {
            'installer.dir_missing': true,
            'installer.invalid_file_kind': true,
            'installer.invalid_path': true,
            'installer.io_error': true,
        };
        const detail = knownCodes[code]
            ? this.transloco.translate(
                  `rext.files.errors.${code.replace(/\./g, '_')}`,
              )
            : typeof err === 'object' && err !== null && 'message' in err
              ? String(err.message)
              : err instanceof Error
                ? err.message
                : String(err);
        return this.transloco.translate(key, { detail });
    }
}
