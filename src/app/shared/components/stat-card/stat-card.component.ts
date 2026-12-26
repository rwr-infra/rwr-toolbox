import { ChangeDetectionStrategy, Component, input } from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';

/**
 * A single headline number with its label and an optional status line.
 *
 * The number is deliberately not tinted: it is already the loudest thing in
 * the card through size and weight, and colouring each card differently reads
 * as a category difference that does not exist. Colour is left for the [desc]
 * slot, where online/offline actually means something.
 */
@Component({
    selector: 'app-stat-card',
    standalone: true,
    changeDetection: ChangeDetectionStrategy.OnPush,
    imports: [LucideDynamicIcon, TranslocoPipe],
    host: { class: 'block h-full min-w-0' },
    template: `
        <div
            class="flex h-full min-w-0 flex-col rounded-box border border-subtle bg-base-100 px-3.5 py-3"
        >
            <div class="flex items-center justify-between gap-2">
                <span class="truncate text-xs font-medium text-base-content/70">
                    {{ labelKey() | transloco }}
                </span>
                @if (icon()) {
                    <svg
                        [lucideIcon]="icon()"
                        class="h-4 w-4 shrink-0 text-base-content/50"
                    ></svg>
                } @else {
                    <ng-content select="[figure]" />
                }
            </div>

            <p
                class="mt-1.5 font-mono text-xl leading-tight font-bold tabular-nums"
            >
                <ng-content select="[value]" />
            </p>

            <div
                class="mt-1 truncate text-xs text-base-content/50 empty:hidden"
            >
                <ng-content select="[desc]" />
            </div>
        </div>
    `,
})
export class StatCardComponent {
    readonly labelKey = input.required<string>();
    readonly icon = input<string>('');
}
