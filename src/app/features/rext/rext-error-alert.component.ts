import {
    Component,
    inject,
    input,
    output,
    ChangeDetectionStrategy,
} from '@angular/core';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { RextError } from '../../shared/models/rext.models';
import {
    dependentNames as extractDependentNames,
    resolveDependencyContext,
    resolveErrorHeadline,
} from './rext-view.utils';

/**
 * Structured backend error banner. The error code drives a localised headline;
 * structured `details` add the concrete plugin/dependency names.
 */
@Component({
    selector: 'app-rext-error-alert',
    standalone: true,
    imports: [TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-error-alert.component.html',
})
export class RextErrorAlertComponent {
    private translocoService = inject(TranslocoService);

    readonly error = input.required<RextError>();
    readonly dismiss = output<void>();

    protected errorHeadline(error: RextError): string | null {
        return resolveErrorHeadline(error, this.translocoService);
    }

    protected dependencyContext(error: RextError | null): string | null {
        return resolveDependencyContext(error, this.translocoService);
    }

    protected dependentNames(error: RextError | null): string[] {
        return extractDependentNames(error);
    }
}
