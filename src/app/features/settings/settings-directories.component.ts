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
import { SettingsService } from '../../core/services/settings.service';
import type { InstallSource } from '../../shared/models/directory.models';
import { DETECT_SOURCE_LABEL_KEYS } from '../../core/services/settings-config';
import { SettingsGameLogComponent } from './settings-game-log.component';

/**
 * Game install directory and diagnostics card (install path detection,
 * validation, and quick access to `rwr_game.log`).
 */
@Component({
    selector: 'app-settings-directories',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, SettingsGameLogComponent],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-directories.component.html',
})
export class SettingsDirectoriesComponent implements OnInit {
    private translocoService = inject(TranslocoService);
    private directoryService = inject(DirectoryService);
    private settingsService = inject(SettingsService);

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

    ngOnInit(): void {
        void this.directoryService.ensureInitialized();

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
}
