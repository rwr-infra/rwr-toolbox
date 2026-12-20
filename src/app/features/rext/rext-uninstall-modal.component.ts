import {
    Component,
    ElementRef,
    OnInit,
    input,
    output,
    viewChild,
    ChangeDetectionStrategy,
} from '@angular/core';
import { FormsModule } from '@angular/forms';
import { TranslocoDirective } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';

/** Item the uninstall modal was opened for (`isCore` selects the core flow). */
export interface RextUninstallTarget {
    name: string;
    isCore: boolean;
}

/** Checkbox choices confirmed in the uninstall modal. */
export interface RextUninstallOptions {
    removeConfig: boolean;
    cascade: boolean;
}

/**
 * Uninstall confirmation modal. Owns the two checkboxes; the host component
 * runs the command and refreshes the scan after `confirm`.
 */
@Component({
    selector: 'app-rext-uninstall-modal',
    standalone: true,
    imports: [FormsModule, TranslocoDirective, LucideDynamicIcon],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-uninstall-modal.component.html',
})
export class RextUninstallModalComponent implements OnInit {
    readonly target = input.required<RextUninstallTarget>();
    readonly loading = input.required<boolean>();

    readonly confirm = output<RextUninstallOptions>();
    readonly close = output<void>();

    private readonly uninstallTitleRef =
        viewChild<ElementRef<HTMLElement>>('uninstallTitle');

    /** "Also delete configuration" checkbox in the uninstall modal. */
    removeConfigOnUninstall = false;
    /** Uninstall enabled dependents together with the target (force). */
    cascadeUninstall = false;

    ngOnInit(): void {
        // Focus the dialog title once the modal is rendered; Escape and the
        // title's aria-labelledby anchor the keyboard/screen-reader path.
        setTimeout(() => this.uninstallTitleRef()?.nativeElement.focus());
    }

    protected onClose(): void {
        this.close.emit();
    }

    protected onConfirm(): void {
        this.confirm.emit({
            removeConfig: this.removeConfigOnUninstall,
            cascade: this.cascadeUninstall,
        });
    }
}
