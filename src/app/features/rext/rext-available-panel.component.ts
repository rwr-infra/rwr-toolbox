import {
    Component,
    DestroyRef,
    computed,
    effect,
    inject,
    input,
    output,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { writeText } from '@tauri-apps/plugin-clipboard-manager';
import {
    EmptyStateComponent,
    SectionTitleComponent,
} from '../../shared/components';
import {
    RextAvailableView,
    RextCoreView,
    RextError,
    RextIncompatibleView,
    RextPluginView,
    RextWarning,
} from '../../shared/models/rext.models';
import { RextPreviewComponent } from './rext-preview.component';
import {
    RextDescriptionPipe,
    resolveErrorHeadline,
} from './rext-view.utils';
import { compareVersions } from './services/rext.service';

export type RextPackageAction = 'install' | 'update' | 'reinstall' | 'downgrade';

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
        RextDescriptionPipe,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
    templateUrl: './rext-available-panel.component.html',
})
export class RextAvailablePanelComponent {
    private translocoService = inject(TranslocoService);
    private destroyRef = inject(DestroyRef);
    protected readonly activeLang = signal(
        this.translocoService.getActiveLang(),
    );

    readonly available = input.required<RextAvailableView[]>();
    readonly incompatible = input.required<RextIncompatibleView[]>();
    readonly workshopDirs = input.required<string[]>();
    readonly warnings = input.required<RextWarning[]>();
    readonly loading = input.required<boolean>();
    readonly hasCore = input.required<boolean>();
    /** Current installed core state (used to exclude no-op core selections). */
    readonly core = input<RextCoreView | null>(null);
    /** Currently installed sub-plugins (used to exclude no-op plugin selections). */
    readonly plugins = input<RextPluginView[]>([]);
    /** Bumped by the host only after a selected batch install succeeds. */
    readonly selectionClearVersion = input(0);
    /** Whether the hard gate locks sub-plugin installs. */
    readonly gated = input(false);
    /** Number of steps in the one-click install-all plan (0 hides the button). */
    readonly installAllCount = input(0);
    /** True while the one-click install-all batch is executing. */
    readonly installAllActive = input(false);

    readonly install = output<RextPackageInstall>();
    readonly installAll = output<void>();
    readonly installSelected = output<RextAvailableView[]>();
    readonly removeWorkshop = output<RextAvailableView>();

    /** Selected package identities (path -> `${name}@${version}`) for batch install. */
    private readonly selectedIdentities = signal<Map<string, string>>(
        new Map(),
    );
    private lastClearVersion = 0;

    private readonly pluginsByKey = computed(
        () => new Map(this.plugins().map((p) => [p.name.toLowerCase(), p])),
    );

    readonly selectablePackages = computed(() => {
        const core = this.core();
        const pluginsByKey = this.pluginsByKey();
        return this.available().filter((pkg) => {
            if (!pkg.compatible) return false;
            if (pkg.kind === 'core') {
                // Exclude an active, up-to-date core (no planned step).
                return !core || core.status !== 'active' || pkg.needsUpdate;
            }
            if (this.gated()) return false;
            const installed = pluginsByKey.get(pkg.name.toLowerCase());
            if (!installed || pkg.needsUpdate) return true;
            return (
                installed.status !== 'enabled' && installed.status !== 'broken'
            );
        });
    });

    readonly selectablePathSet = computed(
        () => new Set(this.selectablePackages().map((pkg) => pkg.path)),
    );

    readonly selectedPackages = computed(() => {
        const selected = this.selectedIdentities();
        return this.selectablePackages().filter(
            (pkg) => selected.get(pkg.path) === this.packageIdentity(pkg),
        );
    });

    readonly allSelected = computed(() => {
        const selectable = this.selectablePackages();
        return (
            selectable.length > 0 &&
            this.selectedPackages().length === selectable.length
        );
    });

    constructor() {
        this.destroyRef.onDestroy(() => {
            this.destroyed = true;
            this.copySeq += 1;
            clearTimeout(this.copiedTimer ?? undefined);
            this.copiedTimer = null;
        });

        this.translocoService.langChanges$
            .pipe(takeUntilDestroyed())
            .subscribe((lang) => this.activeLang.set(lang));

        // Reconcile selected entries whenever scan results or eligibility change.
        effect(() => {
            const eligibleByPath = new Map(
                this.selectablePackages().map((pkg) => [
                    pkg.path,
                    this.packageIdentity(pkg),
                ]),
            );
            const current = this.selectedIdentities();
            let changed = false;
            const next = new Map<string, string>();
            for (const [path, identity] of current) {
                if (eligibleByPath.get(path) === identity) {
                    next.set(path, identity);
                } else {
                    changed = true;
                }
            }
            if (changed) {
                this.selectedIdentities.set(next);
            }
        });

        // Clear selections only when the host confirms batch success.
        effect(() => {
            const version = this.selectionClearVersion();
            if (version !== this.lastClearVersion) {
                this.lastClearVersion = version;
                this.selectedIdentities.set(new Map());
            }
        });
    }

    private packageIdentity(pkg: RextAvailableView): string {
        return `${pkg.kind}:${pkg.name.toLowerCase()}@${pkg.version}:${pkg.modifiedMs}`;
    }

    protected isSelectable(pkg: RextAvailableView): boolean {
        return this.selectablePathSet().has(pkg.path);
    }

    protected isSelected(pkg: RextAvailableView): boolean {
        return (
            this.selectedIdentities().get(pkg.path) ===
            this.packageIdentity(pkg)
        );
    }

    protected toggleSelect(pkg: RextAvailableView): void {
        if (!this.isSelectable(pkg)) return;
        const identity = this.packageIdentity(pkg);
        this.selectedIdentities.update((prev) => {
            const next = new Map(prev);
            if (next.get(pkg.path) === identity) {
                next.delete(pkg.path);
            } else {
                next.set(pkg.path, identity);
            }
            return next;
        });
    }

    protected toggleSelectAll(): void {
        if (this.allSelected()) {
            this.selectedIdentities.set(new Map());
            return;
        }
        const next = new Map<string, string>();
        for (const pkg of this.selectablePackages()) {
            next.set(pkg.path, this.packageIdentity(pkg));
        }
        this.selectedIdentities.set(next);
    }

    protected clearSelection(): void {
        this.selectedIdentities.set(new Map());
    }

    protected onInstallSelected(): void {
        const list = this.selectedPackages();
        if (list.length === 0) return;
        this.installSelected.emit(list);
    }

    protected errorHeadline(error: RextError): string | null {
        return resolveErrorHeadline(error, this.translocoService);
    }

    protected packageAction(pkg: RextAvailableView): RextPackageAction {
        const installedVersion =
            pkg.kind === 'core'
                ? this.core()
                    ? this.core()!.version
                    : undefined
                : this.pluginsByKey().get(pkg.name.toLowerCase())?.version;

        if (installedVersion === undefined) {
            return 'install';
        }
        // Installed but manifest version could not be parsed: fall back to
        // backend `needsUpdate` or treat as reinstall.
        if (installedVersion === null) {
            return pkg.needsUpdate ? 'update' : 'reinstall';
        }
        const cmp = compareVersions(pkg.version, installedVersion);
        if (cmp > 0) return 'update';
        if (cmp < 0) return 'downgrade';
        return 'reinstall';
    }

    protected actionLabelKey(pkg: RextAvailableView): string {
        switch (this.packageAction(pkg)) {
            case 'update':
                return 'rext.update';
            case 'reinstall':
                return 'rext.reinstall';
            case 'downgrade':
                return 'rext.downgrade';
            default:
                return 'rext.install';
        }
    }

    protected actionAndEnableLabelKey(pkg: RextAvailableView): string {
        switch (this.packageAction(pkg)) {
            case 'update':
                return 'rext.updateAndEnable';
            case 'reinstall':
                return 'rext.reinstallAndEnable';
            case 'downgrade':
                return 'rext.downgradeAndEnable';
            default:
                return 'rext.installAndEnable';
        }
    }

    protected onInstall(pkg: RextAvailableView, enable: boolean): void {
        this.install.emit({ pkg, enable });
    }

    protected readonly copiedPath = signal<string | null>(null);
    protected readonly copyFailedPath = signal<string | null>(null);
    protected readonly copyAnnouncement = signal<string>('');
    private copySeq = 0;
    private copiedTimer: ReturnType<typeof setTimeout> | null = null;
    private destroyed = false;

    protected packageFileName(filePath: string): string {
        const trimmed = filePath.replace(/\\/g, '/').replace(/\/+$/, '');
        const idx = trimmed.lastIndexOf('/');
        return idx >= 0 ? trimmed.slice(idx + 1) : trimmed;
    }

    protected packageSourceLabel(pkg: RextAvailableView): string {
        if (pkg.workshopItemId) {
            return `#${pkg.workshopItemId}`;
        }
        const trimmed = pkg.path.replace(/\\/g, '/').replace(/\/+$/, '');
        const idx = trimmed.lastIndexOf('/');
        if (idx <= 0) return '';
        const parent = trimmed.slice(0, idx);
        const parentIdx = parent.lastIndexOf('/');
        return parentIdx >= 0 ? parent.slice(parentIdx + 1) : parent;
    }

    protected async onCopyPath(pkg: RextAvailableView): Promise<void> {
        const seq = ++this.copySeq;
        clearTimeout(this.copiedTimer ?? undefined);
        this.copiedTimer = null;
        this.copyFailedPath.set(null);

        let copied = false;
        try {
            await writeText(pkg.path);
            copied = true;
        } catch {
            // Only fall back if no newer copy request superseded this one.
            if (seq !== this.copySeq || this.destroyed) return;
            try {
                await navigator.clipboard.writeText(pkg.path);
                copied = true;
            } catch {
                copied = false;
            }
        }

        if (seq !== this.copySeq || this.destroyed) return;

        if (!copied) {
            this.copiedPath.set(null);
            this.copyFailedPath.set(pkg.path);
            this.copyAnnouncement.set(
                this.translocoService.translate('rext.available.copyPathFailed', {
                    name: pkg.name,
                }),
            );
            this.copiedTimer = setTimeout(() => {
                if (this.destroyed || seq !== this.copySeq) return;
                this.copyFailedPath.set(null);
                this.copyAnnouncement.set('');
                this.copiedTimer = null;
            }, 2500);
            return;
        }

        this.copiedPath.set(pkg.path);
        this.copyAnnouncement.set(
            this.translocoService.translate('rext.available.copiedPath'),
        );
        this.copiedTimer = setTimeout(() => {
            if (this.destroyed || seq !== this.copySeq) return;
            this.copiedPath.set(null);
            this.copyAnnouncement.set('');
            this.copiedTimer = null;
        }, 1500);
    }

    protected onRemoveWorkshop(pkg: RextAvailableView): void {
        this.removeWorkshop.emit(pkg);
    }
}
