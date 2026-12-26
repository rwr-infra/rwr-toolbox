import {
    ChangeDetectionStrategy,
    Component,
    computed,
    input,
} from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';

export type EmptyStateSize = 'sm' | 'md' | 'lg';

/**
 * "Nothing here" placeholder. `sm` fits inside a card, `lg` fills a page.
 * Project a call to action into the [action] slot when the user can fix the
 * emptiness themselves (configure a path, clear a filter).
 */
@Component({
    selector: 'app-empty-state',
    standalone: true,
    changeDetection: ChangeDetectionStrategy.OnPush,
    imports: [LucideDynamicIcon, TranslocoPipe],
    template: `
        <div
            class="flex flex-col items-center justify-center text-center"
            [class]="paddingClass()"
        >
            <svg
                [lucideIcon]="icon()"
                [class]="'mb-2 text-base-content/50 ' + iconClass()"
            ></svg>
            <p
                class="font-medium text-base-content/70"
                [class]="messageClass()"
            >
                {{ messageKey() | transloco }}
            </p>
            @if (descriptionKey()) {
                <p class="mt-1 max-w-[45ch] text-xs text-base-content/50">
                    {{ descriptionKey() | transloco }}
                </p>
            }
            <!-- Collapses when nothing is projected, so the spacing below the
                 text only exists when there is an action. -->
            <div class="mt-3 empty:hidden">
                <ng-content select="[action]" />
            </div>
        </div>
    `,
})
export class EmptyStateComponent {
    readonly icon = input<string>('inbox');
    readonly messageKey = input.required<string>();
    readonly descriptionKey = input<string>('');
    readonly size = input<EmptyStateSize>('md');

    protected readonly paddingClass = computed(
        () =>
            ({
                sm: 'py-5 px-3',
                md: 'py-7 px-4',
                lg: 'py-9 px-4',
            })[this.size()],
    );

    protected readonly iconClass = computed(
        () =>
            ({
                sm: 'h-4 w-4',
                md: 'icon-lg',
                lg: 'h-5 w-5',
            })[this.size()],
    );

    protected readonly messageClass = computed(
        () => ({ sm: 'text-xs', md: 'text-sm', lg: 'text-base' })[this.size()],
    );
}
