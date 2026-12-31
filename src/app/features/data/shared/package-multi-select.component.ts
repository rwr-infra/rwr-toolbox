import {
    ChangeDetectionStrategy,
    Component,
    DestroyRef,
    ElementRef,
    HostListener,
    computed,
    inject,
    input,
    output,
    signal,
} from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { TranslocoPipe, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { PackageFilterOption } from './package-filter.utils';

/**
 * Searchable multi-select dropdown for filtering Weapons/Items by source package.
 * Keys are `${normalizedSourceDirectory}::${packageName}` so duplicate package
 * folder names across different Workshop items remain distinct.
 */
@Component({
    selector: 'app-package-multi-select',
    standalone: true,
    imports: [TranslocoPipe, LucideDynamicIcon],
    templateUrl: './package-multi-select.component.html',
    changeDetection: ChangeDetectionStrategy.OnPush,
})
export class PackageMultiSelectComponent {
    private readonly hostRef = inject(ElementRef<HTMLElement>);
    private readonly transloco = inject(TranslocoService);
    private readonly destroyRef = inject(DestroyRef);

    readonly options = input.required<PackageFilterOption[]>();
    readonly selectedKeys = input.required<string[]>();
    readonly selectedKeysChange = output<string[]>();

    readonly isOpen = signal(false);
    readonly filterQuery = signal('');
    private readonly activeLang = signal(this.transloco.getActiveLang());

    readonly selectedSet = computed(() => new Set(this.selectedKeys()));

    readonly filteredOptions = computed(() => {
        const query = this.filterQuery().trim().toLowerCase();
        const all = this.options();
        if (!query) return all;
        // Read activeLang so search updates immediately on language switch.
        this.activeLang();
        const baseLabel = this.transloco
            .translate('data.packageFilter.baseTag')
            .toLowerCase();
        return all.filter((opt) => {
            const label = opt.isBaseGame
                ? baseLabel
                : opt.sourceLabel.toLowerCase();
            return (
                opt.packageName.toLowerCase().includes(query) ||
                label.includes(query) ||
                opt.sourceLabel.toLowerCase().includes(query)
            );
        });
    });

    constructor() {
        this.transloco.langChanges$
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe((lang) => this.activeLang.set(lang));
    }

    readonly singleSelectedName = computed(() => {
        const selected = this.selectedKeys();
        if (selected.length !== 1) return null;
        const match = this.options().find((o) => o.key === selected[0]);
        return match ? match.packageName : selected[0];
    });

    toggleOpen(): void {
        this.isOpen.update((v) => !v);
        if (!this.isOpen()) {
            this.filterQuery.set('');
        }
    }

    onFilterInput(value: string): void {
        this.filterQuery.set(value);
    }

    toggleOption(key: string): void {
        const next = new Set(this.selectedKeys());
        if (next.has(key)) {
            next.delete(key);
        } else {
            next.add(key);
        }
        this.selectedKeysChange.emit(Array.from(next));
    }

    selectAllVisible(): void {
        const next = new Set(this.selectedKeys());
        for (const opt of this.filteredOptions()) {
            next.add(opt.key);
        }
        this.selectedKeysChange.emit(Array.from(next));
    }

    clearSelection(): void {
        this.selectedKeysChange.emit([]);
    }

    @HostListener('document:click', ['$event'])
    onDocumentClick(event: MouseEvent): void {
        if (!this.isOpen()) return;
        const target = event.target as Node | null;
        if (target && !this.hostRef.nativeElement.contains(target)) {
            this.isOpen.set(false);
            this.filterQuery.set('');
        }
    }

    @HostListener('document:keydown.escape', ['$event'])
    onEscapeKey(event: Event): void {
        if (!this.isOpen()) return;
        if (this.hostRef.nativeElement.closest('[hidden]')) {
            this.isOpen.set(false);
            this.filterQuery.set('');
            return;
        }
        event.preventDefault();
        event.stopPropagation();
        this.isOpen.set(false);
        this.filterQuery.set('');
    }
}
