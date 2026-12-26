import { Component, inject, ChangeDetectionStrategy } from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { open } from '@tauri-apps/plugin-dialog';
import { SettingsService } from '../../core/services/settings.service';

/**
 * Mod archive card.
 */
@Component({
    selector: 'app-settings-mod-archive',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon],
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

    async onToggleModArchive(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        await this.settingsService.setModArchiveEnabled(
            Boolean(target?.checked),
        );
    }

    async onSelectModArchiveDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.modArchive.selectDirectoryTitle',
                ),
            });
            if (selected && typeof selected === 'string') {
                await this.settingsService.setModArchiveDirectory(selected);
            }
        } catch (e) {
            console.error('Failed to select mod archive directory:', e);
        }
    }

    async onClearModArchiveDirectory(): Promise<void> {
        await this.settingsService.setModArchiveDirectory(null);
    }
}
