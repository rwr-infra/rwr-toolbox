import {
    Component,
    computed,
    inject,
    signal,
    OnInit,
    ChangeDetectionStrategy,
} from '@angular/core';

import { FormsModule } from '@angular/forms';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective } from '@jsverse/transloco';
import { SettingsService } from '../../../core/services/settings.service';
import { ModService } from '../services/mod.service';
import {
    ModReadInfo,
    ModInstallOptions,
    ModFileEntry,
    WorkshopModView,
} from '../../../shared/models/mod.models';
import { MarkdownPipe } from '../../../shared/pipes/markdown.pipe';
import {
    EmptyStateComponent,
    PageHeaderComponent,
    SectionTitleComponent,
} from '../../../shared/components';

@Component({
    selector: 'app-install',
    imports: [
        PageHeaderComponent,
        EmptyStateComponent,
        SectionTitleComponent,
        FormsModule,
        LucideDynamicIcon,
        TranslocoDirective,
        MarkdownPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './install.component.html',
})
export class InstallComponent implements OnInit {
    private modService = inject(ModService);
    private settingsService = inject(SettingsService);

    readonly loading = this.modService.loadingSig;
    readonly error = this.modService.errorSig;
    readonly archiveWarning = this.modService.archiveWarningSig;
    readonly workshop = this.modService.workshopSig;
    readonly workshopError = this.modService.workshopErrorSig;
    readonly workshopLoading = this.modService.workshopLoadingSig;

    workshopScanned = false;
    /** Whether the Workshop scan runs at all (settings `workshopScanEnabled`). */
    readonly workshopScanEnabled = computed(
        () => this.settingsService.settings().workshopScanEnabled,
    );

    activeStep = 0;
    selectedFilePath: string | null = null;
    modInfo: ModReadInfo | null = null;

    readonly steps = [0, 1, 2] as const;

    installOptions: ModInstallOptions = {
        backup: true,
        overwrite: false,
        selectedFiles: [],
    };

    showFileList = false;
    showReadme = false;
    showChangelog = false;

    /** Success/error notices as i18n keys instead of native dialogs. */
    private readonly noticeState = signal<string | null>(null);
    readonly noticeKey = this.noticeState.asReadonly();

    /** Two-step guard for restoring the latest backup (replaces `confirm`). */
    private readonly recoverConfirmState = signal(false);
    readonly recoverConfirmPending = this.recoverConfirmState.asReadonly();

    ngOnInit(): void {
        this.modService.clearArchiveWarning();
        this.scanWorkshop();

        const pendingPath = this.modService.pendingReinstallPathSig();
        if (pendingPath) {
            this.modService.setPendingReinstallPath(null);
            this.modService.readModInfo(pendingPath).subscribe({
                next: (info) => {
                    this.modInfo = info;
                    this.selectedFilePath = pendingPath;
                    this.initFileSelection();
                    this.activeStep = 1;
                },
                error: (err) => {
                    console.error('Failed to read pending reinstall mod:', err);
                },
            });
            return;
        }

        if (!this.modService.getGamePath()) {
            // Could redirect to settings or show a warning
        }
    }

    /**
     * Initialize file selection after reading mod info.
     * Default: select all non-txt files.
     */
    initFileSelection(): void {
        if (!this.modInfo) return;
        this.installOptions.selectedFiles = this.modInfo.file_entries
            .filter((entry) => !entry.path.toLowerCase().endsWith('.txt'))
            .map((entry) => entry.path);
    }

    /** Toggle selection of a single file */
    toggleFileSelection(path: string): void {
        const idx = this.installOptions.selectedFiles.indexOf(path);
        if (idx >= 0) {
            this.installOptions.selectedFiles.splice(idx, 1);
        } else {
            this.installOptions.selectedFiles.push(path);
        }
    }

    /** Check if a file is selected */
    isFileSelected(path: string): boolean {
        return this.installOptions.selectedFiles.includes(path);
    }

    /** Select all files */
    selectAllFiles(): void {
        if (!this.modInfo) return;
        this.installOptions.selectedFiles = this.modInfo.file_entries.map(
            (entry) => entry.path,
        );
    }

    /** Invert selection */
    invertSelection(): void {
        if (!this.modInfo) return;
        const allPaths = new Set(this.modInfo.file_entries.map((e) => e.path));
        const selected = new Set(this.installOptions.selectedFiles);
        this.installOptions.selectedFiles = this.modInfo.file_entries
            .filter((e) => !selected.has(e.path))
            .map((e) => e.path);
    }

    /** Calculate total size of selected files */
    get selectedSize(): number {
        if (!this.modInfo) return 0;
        const selected = new Set(this.installOptions.selectedFiles);
        return this.modInfo.file_entries
            .filter((e) => selected.has(e.path))
            .reduce((sum, e) => sum + e.size, 0);
    }

    /** Format bytes to human-readable string */
    formatBytes(bytes: number): string {
        if (bytes === 0) return '0 B';
        const k = 1024;
        const sizes = ['B', 'KB', 'MB', 'GB'];
        const i = Math.floor(Math.log(bytes) / Math.log(k));
        return parseFloat((bytes / Math.pow(k, i)).toFixed(2)) + ' ' + sizes[i];
    }

    onSelectFile(): void {
        this.modService.selectAndReadModFile().subscribe({
            next: (result) => {
                this.modInfo = result.info;
                this.selectedFilePath = result.path;
                this.initFileSelection();
                this.activeStep = 1;
            },
            error: (err) => {
                console.error('Failed to select file:', err);
            },
        });
    }

    onInstall(): void {
        if (!this.selectedFilePath) {
            return;
        }

        const targetPath = this.modService.getTargetPath();
        if (!targetPath) {
            this.noticeState.set('mods.install.errors.noTargetPath');
            return;
        }

        if (this.installOptions.selectedFiles.length === 0) {
            this.noticeState.set('mods.install.errors.noFilesSelected');
            return;
        }

        this.modService
            .installMod(this.selectedFilePath, targetPath, this.installOptions)
            .subscribe({
                next: () => {
                    this.noticeState.set('mods.install.installSuccess');
                    this.reset();
                },
                error: (err) => {
                    console.error('Installation failed:', err);
                },
            });
    }

    onBackup(): void {
        if (!this.selectedFilePath || !this.modInfo) {
            return;
        }

        const targetPath = this.modService.getTargetPath();
        if (!targetPath) {
            this.noticeState.set('mods.install.errors.noTargetPath');
            return;
        }

        this.modService
            .makeBackup(
                this.selectedFilePath,
                this.installOptions.selectedFiles.length > 0
                    ? this.installOptions.selectedFiles
                    : this.modInfo.file_path_list,
                targetPath,
            )
            .subscribe({
                next: () => {
                    this.noticeState.set('mods.install.backupSuccess');
                },
                error: (err) => {
                    console.error('Backup failed:', err);
                },
            });
    }

    /** Opens the inline confirmation for restoring the latest backup. */
    onRecover(): void {
        const targetPath = this.modService.getTargetPath();
        if (!targetPath) {
            this.noticeState.set('mods.install.errors.noTargetPath');
            return;
        }
        this.recoverConfirmState.set(true);
    }

    confirmRecover(): void {
        const targetPath = this.modService.getTargetPath();
        if (!targetPath) {
            this.recoverConfirmState.set(false);
            this.noticeState.set('mods.install.errors.noTargetPath');
            return;
        }

        this.modService.recoverBackup(targetPath).subscribe({
            next: () => {
                this.recoverConfirmState.set(false);
                this.noticeState.set('mods.install.recoverSuccess');
            },
            error: (err) => {
                this.recoverConfirmState.set(false);
                console.error('Recover failed:', err);
            },
        });
    }

    cancelRecover(): void {
        this.recoverConfirmState.set(false);
    }

    clearNotice(): void {
        this.noticeState.set(null);
        this.modService.clearArchiveWarning();
    }

    clearArchiveWarning(): void {
        this.modService.clearArchiveWarning();
    }

    onNext(): void {
        if (this.activeStep < this.steps.length - 1) {
            this.activeStep++;
        }
    }

    onPrev(): void {
        if (this.activeStep > 0) {
            this.activeStep--;
        }
    }

    goToStep(step: 0 | 1 | 2): void {
        if (step === 0 || this.modInfo) {
            this.activeStep = step;
        }
    }

    reset(): void {
        this.activeStep = 0;
        this.selectedFilePath = null;
        this.modInfo = null;
        this.installOptions = {
            backup: true,
            overwrite: false,
            selectedFiles: [],
        };
        this.showFileList = false;
        this.showReadme = false;
        this.showChangelog = false;
        this.noticeState.set(null);
        this.recoverConfirmState.set(false);
        this.modService.clearError();
    }

    /** File name of the item's installable archive, for the row subtitle. */
    archiveFileName(item: WorkshopModView): string {
        const parts = item.archive.split(/[\\/]/);
        return parts[parts.length - 1] || item.archive;
    }

    /**
     * Only real Workshop items can be hidden through
     * `disabledWorkshopItems`. A manually configured directory carries no
     * item id (`workshopItemId === null` once the backend exposes it) and
     * must not offer per-item hiding — removing it would take out an
     * unrelated directory. Today's scan only lists directory-derived ids;
     * the guard keeps that red line intact if the view model grows the
     * manual-dir flag.
     */
    canHide(item: WorkshopModView): boolean {
        if (!('workshopItemId' in item)) {
            return true;
        }
        return item.workshopItemId !== null;
    }

    toggleFileList(): void {
        this.showFileList = !this.showFileList;
        if (this.showFileList) {
            this.showReadme = false;
            this.showChangelog = false;
        }
    }

    toggleReadme(): void {
        this.showReadme = !this.showReadme;
        if (this.showReadme) {
            this.showFileList = false;
            this.showChangelog = false;
        }
    }

    toggleChangelog(): void {
        this.showChangelog = !this.showChangelog;
        if (this.showChangelog) {
            this.showFileList = false;
            this.showReadme = false;
        }
    }

    closeModals(): void {
        this.showFileList = false;
        this.showReadme = false;
        this.showChangelog = false;
    }

    get gamePath(): string | undefined {
        return this.modService.getGamePath();
    }

    get isGamePathConfigured(): boolean {
        return !!this.modService.getGamePath();
    }

    /** Load the subscribed Workshop items of the game's Steam client. */
    scanWorkshop(): void {
        this.workshopScanned = true;
        if (!this.modService.getGamePath()) {
            return;
        }
        this.modService.scanWorkshop().subscribe({
            error: () => {},
        });
    }

    installWorkshopItem(item: WorkshopModView): void {
        this.modService.clearArchiveWarning();
        this.modService.installWorkshopItem(item).subscribe({
            // The service raises its structured error banner on failure;
            // success feedback is the shared signal notice below the lists.
            next: () => {
                this.noticeState.set('mods.workshop.installSuccess');
            },
            error: () => {},
        });
    }

    /** Hides one Workshop item from the list; the content stays on disk. */
    removeWorkshopItem(item: WorkshopModView): void {
        this.settingsService
            .setWorkshopItemEnabled(item.itemId, false)
            .then(() => this.scanWorkshop());
    }

    openWorkshopItem(item: WorkshopModView): void {
        this.modService.openWorkshopItem(item).subscribe({ error: () => {} });
    }

    /** Human-readable byte size for the Workshop list. */
    formatSize(bytes: number): string {
        if (bytes >= 1024 * 1024 * 1024) {
            return `${(bytes / (1024 * 1024 * 1024)).toFixed(1)} GB`;
        }
        if (bytes >= 1024 * 1024) {
            return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
        }
        if (bytes >= 1024) {
            return `${(bytes / 1024).toFixed(0)} KB`;
        }
        return `${bytes} B`;
    }

    /** Localised headline for a Workshop backend code. */
    workshopErrorKey(code: string | null): string | null {
        if (!code) return null;
        const known = [
            'rwrmi.no_workshop',
            'rwrmi.no_media',
            'rwrmi.no_game_dir',
            'rwrmi.no_target_dir',
            'rwrmi.target_missing',
            'rwrmi.item_missing',
            'rwrmi.unsafe_path',
            'rwrmi.duplicate_destination',
        ];
        const key = code.trim();
        return known.includes(key)
            ? `mods.workshop.errors.${key.replace(/\./g, '_')}`
            : null;
    }
}
