import {
    Component,
    OnInit,
    computed,
    inject,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { open } from '@tauri-apps/plugin-dialog';
import { DirectoryService } from './services/directory.service';
import {
    normalizeRextBackupLimit,
    REXT_BACKUP_LIMIT_MAX,
    REXT_BACKUP_LIMIT_MIN,
    SettingsService,
} from '../../core/services/settings.service';
import { SectionTitleComponent } from '../../shared/components';
import type { InstallSource } from '../../shared/models/directory.models';
import { DETECT_SOURCE_LABEL_KEYS } from '../../core/services/settings-config';
import { SettingsScanDirectoriesComponent } from './settings-scan-directories.component';

/**
 * Directory management card: game install path, REXT Workshop directories,
 * removed Workshop items and backup retention. The scan directory list lives
 * in the nested scan-directories component.
 */
@Component({
    selector: 'app-settings-directories',
    standalone: true,
    imports: [
        TranslocoDirective,
        LucideDynamicIcon,
        SectionTitleComponent,
        SettingsScanDirectoriesComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-directories.component.html',
})
export class SettingsDirectoriesComponent implements OnInit {
    private translocoService = inject(TranslocoService);
    private directoryService = inject(DirectoryService);
    private settingsService = inject(SettingsService);
    /** Input bounds, kept in one place with the service constants. */
    protected readonly rextBackupLimitMin = REXT_BACKUP_LIMIT_MIN;
    protected readonly rextBackupLimitMax = REXT_BACKUP_LIMIT_MAX;

    private readonly validatingGameInstallDir = signal(false);
    readonly validatingGameInstallDirSig =
        this.validatingGameInstallDir.asReadonly();
    private pendingGameDirValidation = false;

    private readonly detectingGameInstallDirs = signal(false);
    readonly detectingGameInstallDirsSig =
        this.detectingGameInstallDirs.asReadonly();

    private readonly detectNotFound = signal(false);
    readonly detectNotFoundSig = this.detectNotFound.asReadonly();

    readonly gameInstallDirectorySig = computed(
        () => this.settingsService.settings().gameInstallDirectory,
    );
    readonly gameInstallDirectorySourceSig = computed(
        () => this.settingsService.settings().gameInstallDirectorySource,
    );
    readonly gameInstallDirectoryValidationSig =
        this.settingsService.gameInstallDirectoryValidation;
    readonly rextWorkshopDirectoriesSig = computed(
        () => this.settingsService.settings().rextWorkshopDirectories,
    );
    readonly workshopScanEnabledSig = computed(
        () => this.settingsService.settings().workshopScanEnabled,
    );

    readonly disabledWorkshopItemsSig = computed(
        () => this.settingsService.settings().disabledWorkshopItems,
    );
    readonly rextBackupLimitSig = computed(
        () => this.settingsService.settings().rextBackupLimit,
    );

    ngOnInit(): void {
        // Ensure directories are loaded/revalidated even if the user navigated here first.
        // DirectoryService also auto-initializes on first injection, so this is mostly a no-op.
        void this.directoryService.ensureInitialized();

        // Validate current game install directory (if any) in the background.
        if (this.gameInstallDirectorySig()) {
            void this.onValidateGameInstallDirectory();
        }
    }

    async onSelectGameInstallDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.dialog.selectGameInstallDirectoryTitle',
                ),
            });
            if (!selected || typeof selected !== 'string') {
                return;
            }

            await this.settingsService.setGameInstallDirectory(selected, null);
            await this.onValidateGameInstallDirectory();
        } catch (e) {
            console.error('Failed to select game install directory:', e);
        }
    }

    async onClearGameInstallDirectory(): Promise<void> {
        await this.settingsService.setGameInstallDirectory(null, null);
        await this.onValidateGameInstallDirectory();
    }

    /** Run Steam install detection and apply the best valid result. */
    async onDetectGameInstallDirs(): Promise<void> {
        if (this.detectingGameInstallDirs()) return;

        this.detectingGameInstallDirs.set(true);
        this.detectNotFound.set(false);
        try {
            const candidates =
                await this.settingsService.detectGameInstallDirectories();
            const candidate = candidates.find((item) => item.valid);
            if (!candidate) {
                this.detectNotFound.set(true);
                return;
            }

            await this.settingsService.setGameInstallDirectory(
                candidate.path,
                candidate.source,
            );
            await this.onValidateGameInstallDirectory();
        } finally {
            this.detectingGameInstallDirs.set(false);
        }
    }

    protected detectSourceLabelKey(source: InstallSource): string {
        return DETECT_SOURCE_LABEL_KEYS[source];
    }

    async onValidateGameInstallDirectory(): Promise<void> {
        if (this.validatingGameInstallDir()) {
            this.pendingGameDirValidation = true;
            return;
        }

        this.validatingGameInstallDir.set(true);
        try {
            await this.settingsService.validateGameInstallDirectory();
        } finally {
            this.validatingGameInstallDir.set(false);
            if (this.pendingGameDirValidation) {
                this.pendingGameDirValidation = false;
                void this.onValidateGameInstallDirectory();
            }
        }
    }

    /**
     * Append one or more Workshop directories.
     *
     * The picker allows a multi-selection; duplicates and empty entries are
     * collapsed by the service, so selecting an already-configured directory
     * leaves the list unchanged.
     */
    onToggleWorkshopScan(event: Event): void {
        const enabled = (event.target as HTMLInputElement).checked;
        // Each list re-reads the switch on its next scan (page entry or an
        // explicit refresh), so persisting is enough; no cross-feature event
        // is needed and none is emitted.
        void this.settingsService.setWorkshopScanEnabled(enabled);
    }

    async onAddRextWorkshopDirectories(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: true,
                title: this.translocoService.translate(
                    'settings.rextWorkshop.selectDirectoryTitle',
                ),
            });
            if (!selected) return;
            const picked = Array.isArray(selected) ? selected : [selected];
            await this.settingsService.setRextWorkshopDirectories([
                ...this.rextWorkshopDirectoriesSig(),
                ...picked,
            ]);
        } catch (e) {
            console.error('Failed to select REXT scan directory:', e);
        }
    }

    async onRemoveRextWorkshopDirectory(path: string): Promise<void> {
        await this.settingsService.setRextWorkshopDirectories(
            this.rextWorkshopDirectoriesSig().filter((entry) => entry !== path),
        );
    }

    /** Restores a Workshop item the user removed from the toolbox lists. */
    async onRestoreWorkshopItem(itemId: string): Promise<void> {
        await this.settingsService.setWorkshopItemEnabled(itemId, true);
    }

    async onClearRextWorkshopDirectories(): Promise<void> {
        await this.settingsService.setRextWorkshopDirectories([]);
    }

    /**
     * Persist the REXT transaction backup retention limit.
     *
     * An empty or non-numeric input falls back to the default and an
     * out-of-range number is clamped; the input is rewritten immediately so
     * the field never keeps text the store rejected.
     */
    async onRextBackupLimitChange(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        const next = normalizeRextBackupLimit(
            Number.parseInt(target.value, 10),
        );
        target.value = String(next);
        await this.settingsService.setRextBackupLimit(next);
    }
}
