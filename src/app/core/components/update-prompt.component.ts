import {
    Component,
    inject,
    OnInit,
    ChangeDetectionStrategy,
} from '@angular/core';
import { invoke } from '@tauri-apps/api/core';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoPipe } from '@jsverse/transloco';
import { VersionCheckService } from '../services/version-check.service';

@Component({
    selector: 'app-update-prompt',
    standalone: true,
    imports: [LucideDynamicIcon, TranslocoPipe],
    changeDetection: ChangeDetectionStrategy.Eager,
    template: `
        @if (isChecking()) {
            <div class="update-chip text-base-content/70">
                <span class="loading loading-spinner loading-xs"></span>
                <span class="text-xs">{{
                    'app.update.checking' | transloco
                }}</span>
            </div>
        } @else if (updateStatus().isAvailable) {
            <div class="update-chip is-available">
                <button
                    class="inline-flex min-w-0 cursor-pointer items-center gap-1 hover:underline"
                    (click)="openReleasesPage()"
                    type="button"
                >
                    <svg
                        lucideIcon="alert-triangle"
                        class="h-3.5 w-3.5 shrink-0"
                    ></svg>
                    <span class="max-w-32 truncate font-mono tabular-nums"
                        >v{{ updateStatus().availableVersion }}</span
                    >
                </button>
                <button
                    class="inline-flex cursor-pointer items-center justify-center rounded-field p-0.5 text-base-content/70 hover:text-error"
                    (click)="dismissUpdate()"
                    type="button"
                    [title]="'app.update.dismiss' | transloco"
                >
                    <svg lucideIcon="x" class="h-3 w-3"></svg>
                </button>
            </div>
        } @else if (updateStatus().error) {
            <button
                class="update-chip is-err cursor-pointer hover:underline"
                type="button"
                [title]="updateStatus().error || ''"
                (click)="retryCheck()"
            >
                <svg
                    lucideIcon="alert-circle"
                    class="h-3.5 w-3.5 shrink-0"
                ></svg>
                <span class="text-xs">{{ 'common.retry' | transloco }}</span>
            </button>
        }
    `,
})
export class UpdatePromptComponent implements OnInit {
    private versionCheckService = inject(VersionCheckService);

    updateStatus = this.versionCheckService.updateStatus;
    isChecking = this.versionCheckService.isChecking;

    async ngOnInit() {
        await this.versionCheckService.initialize();
        await this.checkUpdates();
    }

    async checkUpdates() {
        await this.versionCheckService.checkForUpdates();
    }

    async openReleasesPage() {
        const url = this.updateStatus().releaseUrl;
        if (url) {
            try {
                await invoke('open_releases_url', { url });
            } catch (error) {
                console.error('Failed to open releases page:', error);
            }
        }
    }

    async dismissUpdate() {
        const version = this.updateStatus().availableVersion;
        if (version) {
            try {
                await this.versionCheckService.dismiss_update(version);
            } catch (error) {
                console.error('Failed to dismiss update:', error);
            }
        }
    }

    async retryCheck() {
        await this.versionCheckService.checkForUpdates();
    }
}
