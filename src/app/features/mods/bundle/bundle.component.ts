import {
    Component,
    inject,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { CommonModule } from '@angular/common';
import { LucideDynamicIcon } from '@lucide/angular';
import { TranslocoDirective } from '@jsverse/transloco';
import { ModService } from '../services/mod.service';
import { ModBundleInfo } from '../../../shared/models/mod.models';
import { PageHeaderComponent } from '../../../shared/components';

@Component({
    selector: 'app-bundle',
    imports: [
        PageHeaderComponent,
        CommonModule,
        LucideDynamicIcon,
        TranslocoDirective,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './bundle.component.html',
})
export class BundleComponent {
    private modService = inject(ModService);

    // Use signals directly from service (refactored to Signal pattern)
    readonly loading = this.modService.loadingSig;
    readonly error = this.modService.errorSig;

    /** Success notices as i18n keys instead of native dialogs. */
    private readonly noticeState = signal<string | null>(null);
    readonly noticeKey = this.noticeState.asReadonly();

    /** The 5-field config.json example, localised for display. */
    configExample(t: (key: string) => string): ModBundleInfo {
        return {
            title: t('mods.bundle.exampleTitle'),
            description: t('mods.bundle.exampleDescription'),
            authors: [t('mods.bundle.exampleAuthor')],
            version: '0.1.0',
            game_version: '1.95',
        };
    }

    /**
     * Bundle a mod folder into `[RWRMI][{game_version}]title v{version}.zip`.
     */
    onBundle(): void {
        this.modService.selectAndBundleFolder().subscribe({
            next: () => {
                this.noticeState.set('mods.bundle.bundleSuccess');
            },
            error: (err) => {
                console.error('Bundle failed:', err);
            },
        });
    }

    /**
     * Generate the default 3-file template
     * (README.md / CHANGELOG.md / config.json) in the chosen folder.
     */
    onGenerateConfig(): void {
        this.modService.selectAndGenerateConfig().subscribe({
            next: () => {
                this.noticeState.set('mods.bundle.configGenerated');
            },
            error: (err) => {
                console.error('Generate config failed:', err);
            },
        });
    }

    clearNotice(): void {
        this.noticeState.set(null);
    }
}
