import {
    Component,
    inject,
    input,
    output,
    ChangeDetectionStrategy,
} from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { SectionTitleComponent } from '../../shared/components';
import { RextCoreView, RextError } from '../../shared/models/rext.models';
import {
    coreStatusIcon as resolveCoreStatusIcon,
    coreStatusKey as resolveCoreStatusKey,
    resolveErrorHeadline,
} from './rext-view.utils';

/**
 * RExtCore status card with its lifecycle actions (spec §9.5 / §9.6 / §9.7).
 * The host component owns the busy state and the underlying commands.
 */
@Component({
    selector: 'app-rext-core-panel',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon, SectionTitleComponent],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-core-panel.component.html',
})
export class RextCorePanelComponent {
    private translocoService = inject(TranslocoService);

    readonly core = input.required<RextCoreView | null>();
    readonly loading = input.required<boolean>();

    readonly update = output<void>();
    readonly enable = output<void>();
    readonly disable = output<void>();
    readonly uninstall = output<void>();
    readonly openBackups = output<void>();

    protected coreStatusKey(status: string): string {
        return resolveCoreStatusKey(status);
    }

    protected coreStatusIcon(status: string): string {
        return resolveCoreStatusIcon(status);
    }

    protected errorHeadline(error: RextError): string | null {
        return resolveErrorHeadline(error, this.translocoService);
    }
}
