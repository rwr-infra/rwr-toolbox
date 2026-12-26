import { ChangeDetectionStrategy, Component, input } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';

/**
 * One field in a detail panel: a de-emphasised label with the value below it.
 * The value goes through content projection so it can be a badge, a link, or
 * highlighted innerHTML rather than plain text.
 *
 *   <app-label-value labelKey="items.detail.key" mono>
 *       {{ item.key }}
 *   </app-label-value>
 */
@Component({
    selector: 'app-label-value',
    standalone: true,
    changeDetection: ChangeDetectionStrategy.OnPush,
    imports: [TranslocoPipe],
    template: `
        <div class="min-w-0" [class.kv-row]="inline()">
            <span
                class="text-xs font-medium text-base-content/70"
                [class.mb-0.5]="!inline()"
                [class.block]="!inline()"
                [class.shrink-0]="inline()"
            >
                {{ labelKey() | transloco }}
            </span>
            <div
                class="min-w-0 text-sm text-base-content"
                [class.font-mono]="mono()"
                [class.tabular-nums]="mono()"
                [class.truncate]="truncate()"
                [class.text-right]="inline()"
            >
                <ng-content />
            </div>
        </div>
    `,
})
export class LabelValueComponent {
    readonly labelKey = input.required<string>();
    /** Monospace value — file paths, ids, numeric keys. */
    readonly mono = input<boolean>(false);
    readonly truncate = input<boolean>(false);
    /** Render horizontally as a compact key-value row. */
    readonly inline = input<boolean>(false);
}
