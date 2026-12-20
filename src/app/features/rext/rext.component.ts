import {
    Component,
    DestroyRef,
    ElementRef,
    OnInit,
    computed,
    inject,
    signal,
    viewChild,
} from '@angular/core';
import { Observable } from 'rxjs';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { FormsModule } from '@angular/forms';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideAngularModule } from 'lucide-angular';
import { ask, open } from '@tauri-apps/plugin-dialog';
import {
    EmptyStateComponent,
    PageHeaderComponent,
    SectionTitleComponent,
} from '../../shared/components';
import {
    RextAvailableView,
    RextCoreUninstallReportView,
    RextError,
    RextPluginView,
    RextProgressStep,
    RextUninstallReportView,
} from '../../shared/models/rext.models';
import { SettingsService } from '../../core/services/settings.service';
import { RextPreviewComponent } from './rext-preview.component';
import { RextService } from './services/rext.service';

/** i18n key of every backend progress step (`rext://progress`). */
const PROGRESS_LABELS: Record<RextProgressStep, string> = {
    'game-check': 'rext.progress.gameCheck',
    mutating: 'rext.progress.mutating',
};

/**
 * REXT sub-plugin management page (spec §9.1 / §9.2 / §9.8–§9.12).
 *
 * The page is read-only until a game directory is configured; every mutation
 * runs through [`RextService`], which funnels backend failures into the shared
 * error signal rendered at the top of the page.
 */
@Component({
    selector: 'app-rext',
    imports: [
        FormsModule,
        RouterLink,
        TranslocoDirective,
        LucideAngularModule,
        PageHeaderComponent,
        EmptyStateComponent,
        SectionTitleComponent,
        RextPreviewComponent,
    ],
    templateUrl: './rext.component.html',
})
export class RextComponent implements OnInit {
    private rextService = inject(RextService);
    private translocoService = inject(TranslocoService);
    private settingsService = inject(SettingsService);

    readonly scan = this.rextService.scanSig;
    readonly loading = this.rextService.loadingSig;
    readonly error = this.rextService.errorSig;
    readonly gameDir = this.rextService.gameDirSig;
    readonly workshopDirs = this.rextService.workshopDirsSig;

    /** Transaction backups kept after each successful mutation (TASK #2). */
    readonly backupLimit = computed(
        () => this.settingsService.settings().rextBackupLimit,
    );

    /** Step the running mutation is on, or `null` when idle (#4 / #9). */
    readonly progressStep = this.rextService.progressStepSig;

    /** i18n key of the reported step, rendered next to the spinner. */
    readonly progressLabelKey = computed(() => {
        const step = this.progressStep();
        return step ? PROGRESS_LABELS[step] : null;
    });

    /** Uninstall confirmation modal target (`isCore` selects the core flow). */
    readonly uninstallTarget = signal<{ name: string; isCore: boolean } | null>(
        null,
    );

    private readonly uninstallTitleRef =
        viewChild<ElementRef<HTMLElement>>('uninstallTitle');

    /** "Also delete configuration" checkbox in the uninstall modal. */
    removeConfigOnUninstall = false;
    /** Uninstall enabled dependents together with the target (force). */
    cascadeUninstall = false;

    /** Enabled plugins in `plugins.yaml` order, then the rest by name. */
    readonly plugins = computed(() => {
        const view = this.scan();
        if (!view) {
            return [];
        }
        return [...view.plugins].sort((first, second) => {
            const firstOrder = first.order ?? Number.MAX_SAFE_INTEGER;
            const secondOrder = second.order ?? Number.MAX_SAFE_INTEGER;
            if (firstOrder !== secondOrder) {
                return firstOrder - secondOrder;
            }
            return first.name.localeCompare(second.name, undefined, {
                sensitivity: 'base',
            });
        });
    });

    readonly available = computed(() =>
        [...(this.scan()?.available ?? [])].sort((first, second) =>
            first.name.localeCompare(second.name, undefined, {
                sensitivity: 'base',
            }),
        ),
    );

    readonly incompatible = computed(() =>
        [...(this.scan()?.incompatible ?? [])].sort((first, second) =>
            first.name.localeCompare(second.name, undefined, {
                sensitivity: 'base',
            }),
        ),
    );

    readonly warnings = computed(() => this.scan()?.warnings ?? []);

    private readonly destroyRef = inject(DestroyRef);

    ngOnInit(): void {
        // A missing game directory is handled by clearing the view; the page
        // then shows the settings guidance instead of an error. The in-flight
        // scan is cancelled when the component is torn down, so a quick
        // leave-and-return does not race the global loading flag.
        this.rextService
            .scan()
            .pipe(takeUntilDestroyed(this.destroyRef))
            .subscribe();
    }

    /**
     * Manual and post-mutation refreshes funnel here. While a scan is already
     * running (typically the init one) the extra request is dropped by the
     * service — without this guard a mutation's microtask refresh would be
     * silently swallowed by the in-flight init scan instead of following it.
     */
    refresh(): void {
        this.rextService.scan().subscribe();
    }

    /**
     * Refresh after a mutation. Deferred so the mutation's `finalize` has
     * already dropped the loading flag; otherwise the follow-up scan would be
     * marked as finished by the mutation teardown.
     */
    private refreshAfterMutation(): void {
        // A committed mutation may have written a transaction backup: enforce
        // the retention limit once per operation (TASK #2). The prune is
        // best-effort and never blocks the refresh below.
        this.rextService.pruneBackups(this.backupLimit());
        queueMicrotask(() => this.refresh());
    }

    /**
     * Pick one `.rextpkg` through the native dialog while holding the shared
     * loading flag, so no command can start behind the dialog.
     */
    private async pickPackageFile(): Promise<string | null> {
        this.rextService.beginBusy();
        let selected: string | string[] | null;
        try {
            selected = await open({
                multiple: false,
                filters: [
                    {
                        name: this.translocoService.translate(
                            'rext.dialog.packageFilter',
                        ),
                        extensions: ['rextpkg'],
                    },
                ],
                title: this.translocoService.translate(
                    'rext.dialog.selectPackageTitle',
                ),
            });
        } catch (error) {
            console.error('Failed to open REXT package dialog:', error);
            return null;
        } finally {
            this.rextService.endBusy();
        }
        return typeof selected === 'string' && selected !== ''
            ? selected
            : null;
    }

    /** Install a `.rextpkg` chosen through the native file dialog. */
    async onInstallFromFile(): Promise<void> {
        if (!this.gameDir() || this.loading()) {
            return;
        }

        const selected = await this.pickPackageFile();
        if (!selected) {
            return;
        }

        // Route by manifest kind: a core package picked through the dialog
        // installs through the dedicated lifecycle command (spec §9.4),
        // where "install and enable" has no meaning.
        this.rextService.packageKind(selected).subscribe((kind) => {
            if (!kind) {
                return;
            }
            if (kind === 'core') {
                // An installed core turns "install" into "update" (same
                // semantics as the dedicated update button): the backend
                // update command handles reinstall, upgrade and downgrade.
                if (this.scan()?.core) {
                    this.rextService
                        .updateCore(selected)
                        .subscribe((result) => {
                            if (result) {
                                this.refreshAfterMutation();
                            }
                        });
                } else {
                    this.rextService
                        .installCore(selected)
                        .subscribe((result) => {
                            if (result) {
                                this.refreshAfterMutation();
                            }
                        });
                }
            } else {
                this.rextService
                    .install(selected, false)
                    .subscribe((result) => {
                        if (result) {
                            this.refreshAfterMutation();
                        }
                    });
            }
        });
    }

    /**
     * Hides the Workshop item a package came from.
     *
     * The item's files stay on disk; it is recorded in
     * `disabledWorkshopItems` and disappears from both the REXT and RWRMI
     * lists until restored in Settings. Manually configured directories have
     * no item id and offer no such action.
     */
    onRemoveWorkshopItem(pkg: RextAvailableView): void {
        const itemId = pkg.workshopItemId;
        if (!itemId || this.loading()) {
            return;
        }
        // Hold the busy state while the settings write is in flight. Otherwise
        // a user could open the file picker before the write settles; the
        // follow-up scan would queue behind the picker's busy flag, and
        // canceling the picker clears that flag without flushing the queue.
        this.rextService.beginBusy();
        this.settingsService
            .setWorkshopItemEnabled(itemId, false)
            .then(() => {
                this.rextService.endBusy();
                // `scan()` sets the loading flag synchronously and only its
                // subscription runs the state update and clears the flag, so
                // the result must be subscribed (same as `refresh()`).
                this.rextService.scan().subscribe();
            })
            .catch(() => {
                this.rextService.endBusy();
            });
    }

    /** Install one scanned Workshop package, optionally enabling it. */
    onInstallPackage(pkg: RextAvailableView, enable: boolean): void {
        if (!pkg.compatible || this.loading()) {
            return;
        }
        if (pkg.kind === 'core') {
            // Core packages route through the dedicated lifecycle commands:
            // an installed core turns "install" into "update" (same semantics
            // as the core-card update button); there is no "install and
            // enable" for the core.
            if (this.scan()?.core) {
                this.rextService.updateCore(pkg.path).subscribe((result) => {
                    if (result) {
                        this.refreshAfterMutation();
                    }
                });
            } else {
                this.rextService.installCore(pkg.path).subscribe((result) => {
                    if (result) {
                        this.refreshAfterMutation();
                    }
                });
            }
            return;
        }
        this.rextService.install(pkg.path, enable).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    /**
     * Update RExtCore from a `.rextpkg` chosen through the native dialog
     * (spec §9.6).
     *
     * The package kind is validated by the backend: a plugin package is
     * rejected with `installer.package_not_core` through the shared error
     * banner.
     */
    async onUpdateCoreFromFile(): Promise<void> {
        if (!this.scan()?.core || this.loading()) {
            return;
        }
        const selected = await this.pickPackageFile();
        if (!selected) {
            return;
        }
        this.rextService.updateCore(selected).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    /** Enable RExtCore by re-applying the patch (spec §9.5). */
    onEnableCore(): void {
        this.rextService.enableCore().subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    /** Disable RExtCore by restoring the pristine EXE (spec §9.5). */
    onDisableCore(): void {
        this.rextService.disableCore().subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    /** Move one enabled plugin up or down in the `plugins.yaml` order. */
    onMovePlugin(plugin: RextPluginView, direction: -1 | 1): void {
        const order = this.scan()?.enabled ?? [];
        const from = order.findIndex((name) => name === plugin.name);
        const to = from + direction;
        if (from < 0 || to < 0 || to >= order.length) {
            return;
        }
        const moving = order[from];
        const target = order[to];
        if (moving === undefined || target === undefined) {
            return;
        }
        const next = [...order];
        next[from] = target;
        next[to] = moving;
        this.rextService.setOrder(next, false).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
                return;
            }

            const failure = this.error();
            if (failure?.code !== 'order.dependency_conflict') {
                return;
            }
            const pairs = this.orderPairs(failure);
            if (pairs.length === 0) {
                return;
            }
            // Deferred so the mutation's `finalize` has dropped the loading
            // flag before the dialog takes its own hold.
            queueMicrotask(() => void this.confirmOrderConflict(next, pairs));
        });
    }

    /** Open the persistent backup directory (spec §9.12). */
    onOpenBackups(): void {
        this.rextService.openBackups().subscribe();
    }

    onEnable(plugin: RextPluginView): void {
        this.rextService.enable(plugin.name).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    onDisable(plugin: RextPluginView): void {
        this.rextService.disable(plugin.name, false).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
                return;
            }

            const failure = this.error();
            if (failure?.code !== 'installer.required_by_enabled') {
                return;
            }
            const dependents = this.dependentNames(failure);
            if (dependents.length === 0) {
                return;
            }
            // Deferred so the mutation's `finalize` has dropped the loading
            // flag before the dialog takes its own hold.
            queueMicrotask(
                () => void this.confirmCascadeDisable(plugin.name, dependents),
            );
        });
    }

    clearError(): void {
        this.rextService.clearError();
    }

    openUninstall(plugin: RextPluginView): void {
        this.removeConfigOnUninstall = false;
        this.cascadeUninstall = false;
        this.uninstallTarget.set({ name: plugin.name, isCore: false });
        // Focus the dialog title once the modal is rendered; Escape and the
        // title's aria-labelledby anchor the keyboard/screen-reader path.
        setTimeout(() => this.uninstallTitleRef()?.nativeElement.focus());
    }

    /** Open the uninstall modal for RExtCore (spec §9.7). */
    openCoreUninstall(): void {
        this.removeConfigOnUninstall = false;
        this.cascadeUninstall = false;
        this.uninstallTarget.set({
            name: this.scan()?.core?.name || 'RExtCore',
            isCore: true,
        });
    }

    closeUninstall(): void {
        this.uninstallTarget.set(null);
        this.removeConfigOnUninstall = false;
    }

    confirmUninstall(): void {
        const target = this.uninstallTarget();
        if (!target) {
            return;
        }
        this.uninstallTarget.set(null);
        const request: Observable<
            RextCoreUninstallReportView | RextUninstallReportView | null
        > = target.isCore
            ? this.rextService.uninstallCore(this.removeConfigOnUninstall)
            : this.rextService.uninstall(
                  target.name,
                  this.removeConfigOnUninstall,
                  this.cascadeUninstall,
              );
        request.subscribe((result) => {
            this.removeConfigOnUninstall = false;
            this.cascadeUninstall = false;
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    /** Whether the plugin is listed in `plugins.yaml` (enabled intent). */
    protected isListed(plugin: RextPluginView): boolean {
        return plugin.order !== null;
    }

    protected pluginBadgeKey(status: string): string {
        if (status === 'enabled') {
            return 'rext.plugins.badgeEnabled';
        }
        if (status === 'broken') {
            return 'rext.plugins.badgeBroken';
        }
        return 'rext.plugins.badgeInstalled';
    }

    protected pluginStatusIcon(status: string): string {
        if (status === 'enabled') {
            return 'check-circle';
        }
        if (status === 'broken') {
            return 'x-circle';
        }
        return 'circle-dot';
    }

    protected coreStatusKey(status: string): string {
        if (status === 'active') {
            return 'rext.status.active';
        }
        if (status === 'disabled') {
            return 'rext.status.disabled';
        }
        if (status === 'broken') {
            return 'rext.status.broken';
        }
        return 'rext.status.installed';
    }

    protected coreStatusIcon(status: string): string {
        if (status === 'broken') {
            return 'x-circle';
        }
        if (status === 'disabled') {
            return 'circle-dot';
        }
        return 'check-circle';
    }

    /**
     * Localised headline for a backend error code, when one exists.
     *
     * Every backend code ships a `rext.errors.<code_with_underscores>` entry;
     * unknown codes (a JS failure, a newer backend) fall back to the raw
     * message so nothing is hidden.
     */
    protected errorHeadline(error: RextError): string | null {
        const key = `rext.errors.${error.code.replace(/\./g, '_')}`;
        const translations = this.translocoService.getTranslation(
            this.translocoService.getActiveLang(),
        );
        return translationExists(translations, key) ? key : null;
    }

    /** `{ dependent, dependency }` pairs of an order conflict. */
    private orderPairs(
        error: RextError,
    ): { dependent: string; dependency: string }[] {
        const pairs = error.details?.['pairs'];
        if (!Array.isArray(pairs)) {
            return [];
        }
        return pairs.flatMap((pair) => {
            if (typeof pair !== 'object' || pair === null) {
                return [];
            }
            const { dependent, dependency } = pair as Record<string, unknown>;
            return typeof dependent === 'string' &&
                typeof dependency === 'string'
                ? [{ dependent, dependency }]
                : [];
        });
    }

    /**
     * The concrete plugin/dependency names behind a dependency error.
     *
     * The i18n headline states the situation in the player's language; this
     * adds which plugin and which dependency, which the generic sentence
     * cannot express. Empty when the backend sent no names.
     */
    protected dependencyContext(error: RextError | null): string | null {
        const details = error?.details;
        if (!details) {
            return null;
        }
        const text = (key: string): string | null => {
            const value = details[key];
            return typeof value === 'string' && value !== '' ? value : null;
        };
        const plugin = text('plugin');
        const dependency = text('dependency');
        const required = text('required');
        const installed = text('installed');
        const dependent = text('dependent');

        if (plugin && dependency) {
            if (required && installed) {
                return this.translocoService.translate(
                    'rext.errors.detail_version',
                    { plugin, dependency, required, installed },
                );
            }
            switch (error?.code) {
                case 'installer.dependency_missing':
                    return this.translocoService.translate(
                        'rext.errors.detail_pair',
                        { plugin, dependency },
                    );
                case 'installer.dependency_unreadable':
                    return this.translocoService.translate(
                        'rext.errors.detail_unreadable',
                        { plugin, dependency },
                    );
                case 'installer.dependency_not_enabled':
                    return this.translocoService.translate(
                        'rext.errors.detail_not_enabled',
                        { plugin, dependency },
                    );
                default:
                    // Unknown code: the headline already explains the
                    // situation; do not claim the dependency is missing.
                    return null;
            }
        }
        if (dependent && plugin && required) {
            return this.translocoService.translate(
                'rext.errors.detail_dependent',
                { dependent, plugin, required },
            );
        }
        return null;
    }

    /** String entries of `details.dependents`, when the backend supplied them. */
    protected dependentNames(error: RextError | null): string[] {
        const dependents = error?.details?.['dependents'];
        if (!Array.isArray(dependents)) {
            return [];
        }
        return dependents.filter(
            (name): name is string => typeof name === 'string',
        );
    }

    /**
     * Confirm an order that loads a plugin before its dependency, then retry
     * with `force` (spec §5.2).
     */
    private async confirmOrderConflict(
        names: string[],
        pairs: { dependent: string; dependency: string }[],
    ): Promise<void> {
        if (this.loading()) {
            return;
        }

        this.rextService.beginBusy();
        let confirmed: boolean;
        try {
            confirmed = await ask(
                this.translocoService.translate('rext.order.conflictConfirm', {
                    pairs: pairs
                        .map((pair) =>
                            this.translocoService.translate(
                                'rext.order.pair',
                                pair,
                            ),
                        )
                        .join(', '),
                }),
                {
                    title: this.translocoService.translate(
                        'rext.order.conflictTitle',
                    ),
                    kind: 'warning',
                    okLabel: this.translocoService.translate(
                        'rext.order.conflictOk',
                    ),
                    cancelLabel:
                        this.translocoService.translate('common.cancel'),
                },
            );
        } catch (error) {
            console.error('REXT order conflict confirmation failed:', error);
            return;
        } finally {
            this.rextService.endBusy();
        }

        if (!confirmed) {
            return;
        }

        this.rextService.setOrder(names, true).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }

    private async confirmCascadeDisable(
        name: string,
        dependents: string[],
    ): Promise<void> {
        if (this.loading()) {
            return;
        }

        this.rextService.beginBusy();
        let confirmed: boolean;
        try {
            confirmed = await ask(
                this.translocoService.translate('rext.plugins.cascadeConfirm', {
                    name,
                    dependents: dependents.join(', '),
                }),
                {
                    title: this.translocoService.translate(
                        'rext.plugins.cascadeTitle',
                    ),
                    kind: 'warning',
                    okLabel: this.translocoService.translate(
                        'rext.plugins.cascadeOk',
                    ),
                    cancelLabel:
                        this.translocoService.translate('common.cancel'),
                },
            );
        } catch (error) {
            console.error('REXT cascade confirmation failed:', error);
            return;
        } finally {
            this.rextService.endBusy();
        }

        if (!confirmed) {
            return;
        }

        this.rextService.disable(name, true).subscribe((result) => {
            if (result) {
                this.refreshAfterMutation();
            }
        });
    }
}

/** Whether a dotted translation key resolves to a string in `translations`. */
function translationExists(
    translations: Record<string, unknown>,
    key: string,
): boolean {
    let node: unknown = translations;
    for (const part of key.split('.')) {
        if (typeof node !== 'object' || node === null) {
            return false;
        }
        node = (node as Record<string, unknown>)[part];
    }
    return typeof node === 'string';
}
