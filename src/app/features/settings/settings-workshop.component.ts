import {
    ChangeDetectionStrategy,
    Component,
    computed,
    inject,
} from '@angular/core';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { SettingsService } from '../../core/services/settings.service';
import { SectionTitleComponent } from '../../shared/components';

/**
 * Shared Steam Workshop card covering settings that affect both RWRMI and
 * REXT package discovery (master scan toggle and restoring removed items).
 */
@Component({
    selector: 'app-settings-workshop',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, SectionTitleComponent],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './settings-workshop.component.html',
})
export class SettingsWorkshopComponent {
    private readonly settingsService = inject(SettingsService);

    readonly workshopScanEnabledSig = computed(
        () => this.settingsService.settings().workshopScanEnabled,
    );
    readonly disabledWorkshopItemsSig = computed(
        () => this.settingsService.settings().disabledWorkshopItems,
    );

    onToggleWorkshopScan(event: Event): void {
        const enabled = (event.target as HTMLInputElement).checked;
        void this.settingsService.setWorkshopScanEnabled(enabled);
    }

    async onRestoreWorkshopItem(itemId: string): Promise<void> {
        await this.settingsService.setWorkshopItemEnabled(itemId, true);
    }
}
