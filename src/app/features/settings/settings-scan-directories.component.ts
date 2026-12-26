import {
    Component,
    computed,
    inject,
    ChangeDetectionStrategy,
} from '@angular/core';
import { DatePipe } from '@angular/common';
import {
    TranslocoDirective,
    TranslocoPipe,
    TranslocoService,
} from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { open } from '@tauri-apps/plugin-dialog';
import { DirectoryService } from './services/directory.service';
import { SettingsService } from '../../core/services/settings.service';
import {
    EmptyStateComponent,
    SectionTitleComponent,
} from '../../shared/components';

/**
 * Scan directory list inside the Directory Management card.
 */
@Component({
    selector: 'app-settings-scan-directories',
    standalone: true,
    imports: [
        TranslocoDirective,
        TranslocoPipe,
        LucideDynamicIcon,
        EmptyStateComponent,
        SectionTitleComponent,
    ],
    providers: [DatePipe],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './settings-scan-directories.component.html',
})
export class SettingsScanDirectoriesComponent {
    private translocoService = inject(TranslocoService);
    private directoryService = inject(DirectoryService);
    private settingsService = inject(SettingsService);
    private datePipe = inject(DatePipe);

    /** T034: Directory management - readonly directories signal reference */
    readonly directoriesSig = this.directoryService.directoriesSig;
    readonly validatingSig = this.directoryService.validatingSig;
    readonly isAnyValidatingSig = this.directoryService.isAnyValidatingSig;
    readonly validationProgressSig =
        this.directoryService.validationProgressSig;
    readonly loadingSig = this.directoryService.loadingSig;
    readonly errorSig = this.directoryService.errorSig;

    /** T004: Selected directory ID from SettingsService */
    readonly selectedDirectoryIdSig = computed(
        () => this.settingsService.settings().selectedDirectoryId,
    );

    /**
     * T035: Add directory using file dialog
     */
    async onAddDirectory(): Promise<void> {
        try {
            const selected = await open({
                directory: true,
                multiple: false,
                title: this.translocoService.translate(
                    'settings.dialog.selectScanDirectoryTitle',
                ),
            });
            if (selected && typeof selected === 'string') {
                await this.directoryService.addDirectory(selected);
            }
        } catch (e) {
            console.error('Failed to open directory dialog:', e);
        }
    }

    /**
     * T036: Remove directory by ID
     */
    async onRemoveDirectory(directoryId: string): Promise<void> {
        await this.directoryService.removeDirectory(directoryId);
    }

    /**
     * T037: Revalidate directory
     */
    async onRevalidateDirectory(directoryId: string): Promise<void> {
        await this.directoryService.revalidateDirectory(directoryId);
    }

    /**
     * Toggle active state of a directory
     */
    async onToggleActive(directoryId: string): Promise<void> {
        await this.directoryService.toggleActive(directoryId);
    }

    /**
     * T004: Check if a directory is currently selected
     */
    isDirectorySelected(directoryId: string): boolean {
        return this.selectedDirectoryIdSig() === directoryId;
    }

    /**
     * T004: Handle directory selection change
     */
    async onDirectorySelect(directoryId: string): Promise<void> {
        await this.directoryService.setSelectedDirectory(directoryId);
    }

    /**
     * Format a timestamp for display
     * @param timestamp Unix timestamp in milliseconds
     * @returns Formatted date string or empty string if timestamp is 0
     */
    formatTimestamp(timestamp: number): string {
        if (timestamp === 0) return '';
        return this.datePipe.transform(timestamp, 'short') || '';
    }
}
