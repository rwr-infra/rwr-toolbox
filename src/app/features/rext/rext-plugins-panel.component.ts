import {
    Component,
    inject,
    input,
    output,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    EmptyStateComponent,
    SectionTitleComponent,
} from '../../shared/components';
import {
    RextError,
    RextPluginFileKind,
    RextPluginView,
} from '../../shared/models/rext.models';
import {
    RextDescriptionPipe,
    pluginBadgeKey as resolvePluginBadgeKey,
    pluginStatusIcon as resolvePluginStatusIcon,
    resolveErrorHeadline,
} from './rext-view.utils';

export interface RextPluginMove {
    plugin: RextPluginView;
    direction: -1 | 1;
}

export interface RextPluginFilesRequest {
    plugin: RextPluginView;
    kind: RextPluginFileKind;
}

/**
 * Installed sub-plugin list with load-order, enable/disable and uninstall
 * actions. Ordering, mutations and confirmations stay with the host component.
 */
@Component({
    selector: 'app-rext-plugins-panel',
    standalone: true,
    imports: [
        TranslocoDirective,
        LucideDynamicIcon,
        SectionTitleComponent,
        EmptyStateComponent,
        RextDescriptionPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-plugins-panel.component.html',
})
export class RextPluginsPanelComponent {
    private translocoService = inject(TranslocoService);
    protected readonly activeLang = signal(
        this.translocoService.getActiveLang(),
    );

    readonly plugins = input.required<RextPluginView[]>();

    constructor() {
        this.translocoService.langChanges$
            .pipe(takeUntilDestroyed())
            .subscribe((lang) => this.activeLang.set(lang));
    }
    readonly enabledCount = input.required<number>();
    readonly loading = input.required<boolean>();
    /** Whether the hard gate locks every sub-plugin operation. */
    readonly gated = input(false);

    readonly move = output<RextPluginMove>();
    readonly enable = output<RextPluginView>();
    readonly disable = output<RextPluginView>();
    readonly uninstall = output<RextPluginView>();
    readonly viewFiles = output<RextPluginFilesRequest>();

    /** Whether the plugin is listed in `plugins.yaml` (enabled intent). */
    protected isListed(plugin: RextPluginView): boolean {
        return plugin.order !== null;
    }

    protected pluginBadgeKey(status: string): string {
        return resolvePluginBadgeKey(status);
    }

    protected pluginStatusIcon(status: string): string {
        return resolvePluginStatusIcon(status);
    }

    protected errorHeadline(error: RextError): string | null {
        return resolveErrorHeadline(error, this.translocoService);
    }

    protected onMove(plugin: RextPluginView, direction: -1 | 1): void {
        this.move.emit({ plugin, direction });
    }

    protected onEnable(plugin: RextPluginView): void {
        this.enable.emit(plugin);
    }

    protected onDisable(plugin: RextPluginView): void {
        this.disable.emit(plugin);
    }

    protected onUninstall(plugin: RextPluginView): void {
        this.uninstall.emit(plugin);
    }

    protected onViewFiles(
        plugin: RextPluginView,
        kind: RextPluginFileKind,
    ): void {
        this.viewFiles.emit({ plugin, kind });
    }
}
