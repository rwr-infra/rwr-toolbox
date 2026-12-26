import {
    Component,
    inject,
    input,
    output,
    ChangeDetectionStrategy,
} from '@angular/core';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import {
    EmptyStateComponent,
    SectionTitleComponent,
} from '../../shared/components';
import {
    RextAvailableView,
    RextError,
    RextIncompatibleView,
    RextWarning,
} from '../../shared/models/rext.models';
import { RextPreviewComponent } from './rext-preview.component';
import { resolveErrorHeadline } from './rext-view.utils';

export interface RextPackageInstall {
    pkg: RextAvailableView;
    enable: boolean;
}

/**
 * Fail-soft scan warnings and the Workshop package lists (installable and
 * incompatible). Installation and the Workshop-item removal stay with the host
 * component.
 */
@Component({
    selector: 'app-rext-available-panel',
    standalone: true,
    imports: [
        RouterLink,
        TranslocoDirective,
        LucideDynamicIcon,
        SectionTitleComponent,
        EmptyStateComponent,
        RextPreviewComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-available-panel.component.html',
})
export class RextAvailablePanelComponent {
    private translocoService = inject(TranslocoService);

    readonly available = input.required<RextAvailableView[]>();
    readonly incompatible = input.required<RextIncompatibleView[]>();
    readonly workshopDirs = input.required<string[]>();
    readonly warnings = input.required<RextWarning[]>();
    readonly loading = input.required<boolean>();
    readonly hasCore = input.required<boolean>();
    /** Whether the hard gate locks sub-plugin installs. */
    readonly gated = input(false);
    /** Number of steps in the one-click install-all plan (0 hides the button). */
    readonly installAllCount = input(0);
    /** True while the one-click install-all batch is executing. */
    readonly installAllActive = input(false);

    readonly install = output<RextPackageInstall>();
    readonly installAll = output<void>();
    readonly removeWorkshop = output<RextAvailableView>();

    protected errorHeadline(error: RextError): string | null {
        return resolveErrorHeadline(error, this.translocoService);
    }

    protected onInstall(pkg: RextAvailableView, enable: boolean): void {
        this.install.emit({ pkg, enable });
    }

    protected onRemoveWorkshop(pkg: RextAvailableView): void {
        this.removeWorkshop.emit(pkg);
    }
}
