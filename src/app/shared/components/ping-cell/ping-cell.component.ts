import {
    ChangeDetectionStrategy,
    Component,
    computed,
    input,
    output,
} from '@angular/core';
import { TranslocoPipe } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';

const PING_BARS = [1, 2, 3, 4] as const;

/**
 * Shared clickable latency cell used by Servers and Dashboard Favorites.
 * Single source of truth for signal bar count, semantic colors, and timeout UI.
 */
@Component({
    selector: 'app-ping-cell',
    standalone: true,
    imports: [LucideDynamicIcon, TranslocoPipe],
    changeDetection: ChangeDetectionStrategy.OnPush,
    template: `
        <button
            type="button"
            class="group inline-flex min-w-[78px] items-center justify-center rounded-field px-1.5 py-0.5 whitespace-nowrap transition-colors"
            [class.cursor-pointer]="clickable() && !pinging()"
            [class.cursor-wait]="pinging()"
            [class.cursor-default]="!clickable() && !pinging()"
            [class.hover:bg-base-200]="clickable()"
            [attr.aria-busy]="pinging()"
            [attr.aria-disabled]="pinging() || !clickable()"
            [attr.aria-label]="tooltipKey() | transloco"
            [title]="clickable() ? (tooltipKey() | transloco) : ''"
            (click)="onClick($event)"
        >
            @if (pinging()) {
                <span class="loading loading-spinner loading-xs"></span>
            } @else if (isTimeout()) {
                <span class="inline-flex items-center gap-1 text-xs text-error">
                    @if (clickable()) {
                        <svg
                            lucideIcon="refresh-cw"
                            class="hidden h-3 w-3 shrink-0 text-primary group-hover:inline-block"
                        ></svg>
                    }
                    <span>{{ 'servers.ping_timeout' | transloco }}</span>
                </span>
            } @else if (ping() !== undefined) {
                <span class="inline-flex items-center gap-1.5">
                    <span
                        class="inline-flex h-[14px] w-[18px] shrink-0 items-end justify-center"
                        aria-hidden="true"
                    >
                        <span
                            class="ping-wrap"
                            [class.group-hover:hidden]="clickable()"
                            [style.margin-right.px]="0"
                        >
                            @for (bar of pingBars; track bar) {
                                <span
                                    class="ping-bar"
                                    [class.on-ok]="
                                        bar <= activeBars() &&
                                        barClass() === 'on-ok'
                                    "
                                    [class.on-warn]="
                                        bar <= activeBars() &&
                                        barClass() === 'on-warn'
                                    "
                                    [class.on-err]="
                                        bar <= activeBars() &&
                                        barClass() === 'on-err'
                                    "
                                    [style.height.px]="4 + bar * 2.5"
                                ></span>
                            }
                        </span>
                        @if (clickable()) {
                            <svg
                                lucideIcon="refresh-cw"
                                class="hidden h-3 w-3 text-primary group-hover:inline-block"
                            ></svg>
                        }
                    </span>
                    <span
                        class="font-mono text-xs tabular-nums"
                        [class]="textClass()"
                    >
                        {{ ping() }}ms
                    </span>
                </span>
            } @else {
                <span
                    class="text-xs text-base-content/50"
                    [class.group-hover:hidden]="clickable()"
                >
                    -
                </span>
                @if (clickable()) {
                    <svg
                        lucideIcon="refresh-cw"
                        class="hidden h-3 w-3 text-primary group-hover:inline-block"
                    ></svg>
                }
            }
        </button>
    `,
})
export class PingCellComponent {
    readonly ping = input<number | undefined>(undefined);
    readonly pingStatus = input<'idle' | 'ok' | 'timeout' | undefined>(
        undefined,
    );
    readonly pinging = input<boolean>(false);
    readonly clickable = input<boolean>(true);
    readonly pingClick = output<void>();

    readonly pingBars = PING_BARS;

    readonly isTimeout = computed(
        () => this.pingStatus() === 'timeout' && this.ping() === undefined,
    );

    readonly activeBars = computed(() => {
        const value = this.ping();
        if (value === undefined) return 0;
        if (value < 60) return 4;
        if (value < 100) return 3;
        if (value < 200) return 2;
        return 1;
    });

    readonly barClass = computed(() => {
        const value = this.ping();
        if (value === undefined) return '';
        if (value < 100) return 'on-ok';
        if (value < 200) return 'on-warn';
        return 'on-err';
    });

    readonly textClass = computed(() => {
        const value = this.ping();
        if (value === undefined) return 'text-base-content/50';
        if (value < 100) return 'text-success';
        if (value < 200) return 'text-warning';
        return 'text-error';
    });

    readonly tooltipKey = computed(() =>
        this.isTimeout() ? 'servers.ping_timeout' : 'servers.ping_retry_hint',
    );

    onClick(event: Event): void {
        event.stopPropagation();
        if (!this.clickable() || this.pinging()) {
            return;
        }
        this.pingClick.emit();
    }
}
