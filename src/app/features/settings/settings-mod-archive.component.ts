import {
    ChangeDetectionStrategy,
    Component,
    computed,
    inject,
    signal,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { invoke } from '@tauri-apps/api/core';
import { open } from '@tauri-apps/plugin-dialog';
import { SettingsService } from '../../core/services/settings.service';

/**
 * RWRMI mod archive card.
 */
@Component({
    selector: 'app-settings-mod-archive',
    standalone: true,
    imports: [RouterLink, TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-mod-archive.component.html',
})
export class SettingsModArchiveComponent {
    private translocoService = inject(TranslocoService);
    private settingsService = inject(SettingsService);

    /** Mod archive settings */
    readonly modArchiveEnabledSig = this.settingsService.modArchiveEnabledSig;
    readonly modArchiveDirectorySig =
        this.settingsService.modArchiveDirectorySig;
    readonly missingDirectorySig = computed(
        () => this.modArchiveEnabledSig() && !this.modArchiveDirectorySig(),
    );

    private readonly openingDirectory = signal(false);
    readonly openingDirectorySig = this.openingDirectory.asReadonly();
    private readonly openDirectoryErrorKey = signal<string | null>(null);
    readonly openDirectoryErrorKeySig = this.openDirectoryErrorKey.asReadonly();
    private openDirRequestGen = 0;

    async onToggleModArchive(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        this.openDirRequestGen += 1;
        this.openDirectoryErrorKey.set(null);
        await this.settingsService.setModArchiveEnabled(
            Boolean(target?.checked),
        );
    }

    async onSelectModArchiveDirectory(): Promise<void> {
        this.openDirRequestGen += 1;
        this.openDirectoryErrorKey.set(null);
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.modArchive.selectDirectoryTitle',
                ),
            });
            if (selected && typeof selected === 'string') {
                this.openDirRequestGen += 1;
                this.openDirectoryErrorKey.set(null);
                await this.settingsService.setModArchiveDirectory(selected);
            }
        } catch (e) {
            console.error('Failed to select mod archive directory:', e);
        }
    }

    async onOpenModArchiveDirectory(): Promise<void> {
        const dir = this.modArchiveDirectorySig();
        if (!dir || this.openingDirectory()) return;

        const req = ++this.openDirRequestGen;
        this.openingDirectory.set(true);
        this.openDirectoryErrorKey.set(null);
        try {
            await invoke('rwrmi_open_archive_dir', { path: dir });
        } catch (e) {
            console.error('Failed to open mod archive directory:', e);
            if (
                req === this.openDirRequestGen &&
                this.modArchiveEnabledSig() &&
                this.modArchiveDirectorySig() === dir
            ) {
                this.openDirectoryErrorKey.set(
                    e === 'rwrmi.archive_dir_missing'
                        ? 'settings.modArchive.directoryMissing'
                        : 'settings.modArchive.openDirectoryError',
                );
            }
        } finally {
            this.openingDirectory.set(false);
        }
    }

    async onClearModArchiveDirectory(): Promise<void> {
        this.openDirRequestGen += 1;
        this.openDirectoryErrorKey.set(null);
        await this.settingsService.setModArchiveDirectory(null);
    }
}
