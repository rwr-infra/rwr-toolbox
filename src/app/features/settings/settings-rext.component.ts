import {
    ChangeDetectionStrategy,
    Component,
    computed,
    inject,
} from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { open } from '@tauri-apps/plugin-dialog';
import {
    normalizeRextBackupLimit,
    REXT_BACKUP_LIMIT_MAX,
    REXT_BACKUP_LIMIT_MIN,
    SettingsService,
} from '../../core/services/settings.service';
import { SectionTitleComponent } from '../../shared/components';

/**
 * REXT plugin management settings card: transaction backup retention and
 * optional custom `.rextpkg` scan directories.
 */
@Component({
    selector: 'app-settings-rext',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, SectionTitleComponent],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './settings-rext.component.html',
})
export class SettingsRextComponent {
    private readonly translocoService = inject(TranslocoService);
    private readonly settingsService = inject(SettingsService);

    protected readonly rextBackupLimitMin = REXT_BACKUP_LIMIT_MIN;
    protected readonly rextBackupLimitMax = REXT_BACKUP_LIMIT_MAX;

    readonly rextWorkshopDirectoriesSig = computed(
        () => this.settingsService.settings().rextWorkshopDirectories,
    );
    readonly rextBackupLimitSig = computed(
        () => this.settingsService.settings().rextBackupLimit,
    );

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

    async onClearRextWorkshopDirectories(): Promise<void> {
        await this.settingsService.setRextWorkshopDirectories([]);
    }

    async onRextBackupLimitChange(event: Event): Promise<void> {
        const target = event.target as HTMLInputElement;
        const next = normalizeRextBackupLimit(
            Number.parseInt(target.value, 10),
        );
        target.value = String(next);
        await this.settingsService.setRextBackupLimit(next);
    }
}
