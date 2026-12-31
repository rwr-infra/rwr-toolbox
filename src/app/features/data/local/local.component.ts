import {
    Component,
    computed,
    signal,
    inject,
    ChangeDetectionStrategy,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    EmptyStateComponent,
    PageHeaderComponent,
} from '../../../shared/components';
import { WeaponsComponent } from '../weapons/weapons.component';
import { ItemsComponent } from '../items/items.component';
import { DirectoryService } from '../../settings/services/directory.service';
import { SettingsService } from '../../../core/services/settings.service';

/**
 * Local data component with Weapons and Items tabs
 * Feature: 002-table-enhancements
 * Uses DaisyUI tabs for navigation
 */
@Component({
    selector: 'app-local',
    imports: [
        TranslocoPipe,
        LucideDynamicIcon,
        EmptyStateComponent,
        PageHeaderComponent,
        WeaponsComponent,
        ItemsComponent,
        RouterLink,
    ],
    changeDetection: ChangeDetectionStrategy.OnPush,
    templateUrl: './local.component.html',
})
export class LocalComponent {
    private directoryService = inject(DirectoryService);
    private settingsService = inject(SettingsService);

    readonly activeTab = signal<'weapons' | 'items'>('weapons');
    readonly weaponsMounted = signal<boolean>(true);
    readonly itemsMounted = signal<boolean>(false);
    readonly workshopExpanded = signal<boolean>(false);
    readonly scanProgressSig = this.directoryService.scanProgressSig;
    readonly workshopSourcesSig = this.directoryService.workshopSourcesSig;
    readonly workshopSummarySig = this.directoryService.workshopSummarySig;
    readonly workshopLoadingSig = this.directoryService.workshopLoadingSig;
    readonly workshopErrorSig = this.directoryService.workshopErrorSig;
    readonly workshopScanEnabledSig = computed(
        () => this.settingsService.settings().workshopScanEnabled,
    );
    readonly hasGameDirSig = computed(
        () => Boolean(this.settingsService.getGameInstallDirectory()),
    );

    readonly tabs = [
        { key: 'weapons' as const, label: 'weapons.title' },
        { key: 'items' as const, label: 'items.title' },
    ] as const;

    /** T042: Check if no scan sources are configured */
    hasNoDirectories(): boolean {
        const dirs = this.directoryService.directoriesSig();
        const progress = this.directoryService.scanProgressSig();
        const initialized = this.directoryService.initializedSig();
        const gameDir = this.settingsService.getGameInstallDirectory();
        const workshopSources = this.directoryService.workshopSourcesSig();

        // Empty state only when:
        // - initialized
        // - not scanning
        // - no extra scan directories
        // - no auto-detected Workshop media sources
        // - AND no game install directory
        return (
            initialized &&
            progress.state === 'idle' &&
            dirs.length === 0 &&
            workshopSources.length === 0 &&
            !gameDir
        );
    }

    selectTab(tab: 'weapons' | 'items'): void {
        if (tab === 'weapons') {
            this.weaponsMounted.set(true);
        } else {
            this.itemsMounted.set(true);
        }
        this.activeTab.set(tab);
    }

    toggleWorkshopExpanded(): void {
        this.workshopExpanded.update((v) => !v);
    }

    formatSize(bytes: number): string {
        if (!bytes || bytes <= 0) return '0 B';
        const units = ['B', 'KB', 'MB', 'GB'];
        let value = bytes;
        let idx = 0;
        while (value >= 1024 && idx < units.length - 1) {
            value /= 1024;
            idx += 1;
        }
        return idx === 0
            ? `${Math.round(value)} ${units[idx]}`
            : `${value.toFixed(1)} ${units[idx]}`;
    }

    /**
     * T066: Rescan all directories
     */
    async onRescanAll(): Promise<void> {
        await this.directoryService.scanAllDirectories();
    }
}
