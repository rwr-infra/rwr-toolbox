import {
    Component,
    DestroyRef,
    OnInit,
    computed,
    inject,
    signal,
    ChangeDetectionStrategy,
} from '@angular/core';
import { Observable, firstValueFrom } from 'rxjs';
import { takeUntilDestroyed } from '@angular/core/rxjs-interop';
import { RouterLink } from '@angular/router';
import { TranslocoDirective, TranslocoService } from '@jsverse/transloco';
import { LucideDynamicIcon } from '@lucide/angular';
import { open } from '@tauri-apps/plugin-dialog';
import {
    EmptyStateComponent,
    PageHeaderComponent,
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
import { RextAvailablePanelComponent } from './rext-available-panel.component';
import { RextCorePanelComponent } from './rext-core-panel.component';
import { promptCascadeDisable, promptOrderConflict } from './rext-dialogs';
import { RextErrorAlertComponent } from './rext-error-alert.component';
import {
    RextFilesModalComponent,
    type RextFilesModalTarget,
} from './rext-files-modal.component';
import {
    RextPluginsPanelComponent,
    type RextPluginFilesRequest,
} from './rext-plugins-panel.component';
import {
    RextUninstallModalComponent,
    type RextUninstallOptions,
    type RextUninstallTarget,
} from './rext-uninstall-modal.component';
import {
    dependentNames,
    orderConflictPairs,
    planRextInstallAll,
    sortByName,
    sortPlugins,
    type RextInstallAllPlanError,
    type RextInstallAllStep,
} from './rext-view.utils';
import { RextService } from './services/rext.service';

/** i18n key of every backend progress step (`rext://progress`). */
const PROGRESS_LABELS: Record<RextProgressStep, string> = {
    'game-check': 'rext.progress.gameCheck',
    mutating: 'rext.progress.mutating',
};

/** Action the hard-gate banner offers for the current core state. */
type RextGateAction = 'install' | 'enable' | 'repair';

/**
 * Banner model locking sub-plugin operations while RExtCore cannot load
 * plugins (prototype `#rextGateBanner`).
 */
interface RextCoreGate {
    messageKey: string;
    actionKey: string;
    action: RextGateAction;
}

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
        RouterLink,
        TranslocoDirective,
        LucideDynamicIcon,
        PageHeaderComponent,
        EmptyStateComponent,
        RextErrorAlertComponent,
        RextCorePanelComponent,
        RextPluginsPanelComponent,
        RextAvailablePanelComponent,
        RextUninstallModalComponent,
        RextFilesModalComponent,
    ],
    changeDetection: ChangeDetectionStrategy.Eager,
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
    readonly uninstallTarget = signal<RextUninstallTarget | null>(null);

    /** Plugin config/log viewer modal target. */
    readonly filesModalTarget = signal<RextFilesModalTarget | null>(null);

    /** Bumped after a selected batch install finishes cleanly to clear checkboxes. */
    readonly selectionClearVersion = signal(0);

    /** Active one-click install-all progress (`current/total · name`). */
    readonly installAllProgress = signal<{
        current: number;
        total: number;
        name: string;
    } | null>(null);

    /** True while either a backend call or a multi-step batch is running. */
    readonly busy = computed(
        () => this.loading() || this.installAllProgress() !== null,
    );

    /** Deterministic Core + dependency-sorted install-all plan for the current scan. */
    readonly installAllPlan = computed(() => {
        const view = this.scan();
        return view ? planRextInstallAll(view) : null;
    });

    /** Step count offered by the Install All button (0 hides the action). */
    readonly installAllCount = computed(
        () => this.installAllPlan()?.steps.length ?? 0,
    );

    /** Enabled plugins in `plugins.yaml` order, then the rest by name. */
    readonly plugins = computed(() => sortPlugins(this.scan()?.plugins ?? []));

    readonly available = computed(() =>
        sortByName(this.scan()?.available ?? []),
    );

    readonly incompatible = computed(() =>
        sortByName(this.scan()?.incompatible ?? []),
    );

    readonly warnings = computed(() => this.scan()?.warnings ?? []);

    readonly updatablePackages = this.rextService.updatablePackagesSig;
    readonly hasCoreUpdate = computed(() =>
        this.updatablePackages().some((pkg) => pkg.kind === 'core'),
    );
    readonly actionableUpdates = computed(() => {
        const updates = this.updatablePackages();
        const hasCore = this.hasCoreUpdate();
        if (!hasCore && this.coreGate() !== null) {
            return [];
        }
        // When a core upgrade is included, plugins are evaluated against the
        // incoming core during execution (matching `planRextInstallAll`).
        if (hasCore) {
            return updates;
        }
        return updates.filter((pkg) => pkg.kind === 'core' || pkg.compatible);
    });
    readonly visibleUpdates = computed(() =>
        this.updatablePackages().slice(0, 3),
    );
    readonly hiddenUpdateCount = computed(() =>
        Math.max(0, this.updatablePackages().length - 3),
    );

    /**
     * Hard gate over sub-plugin operations: plugins only load while RExtCore
     * is `active`, so `null` / `disabled` / `broken` / the rare `installed`
     * state lock the panels below and offer the action that lifts the lock.
     * Absent while no scan has landed yet, so the initial load does not
     * flash a "not installed" banner.
     */
    readonly coreGate = computed<RextCoreGate | null>(() => {
        if (!this.scan()) {
            return null;
        }
        const status = this.scan()?.core?.status ?? null;
        switch (status) {
            case 'active':
                return null;
            case 'disabled':
                return {
                    messageKey: 'rext.gate.lockedDisabled',
                    actionKey: 'rext.gate.actionEnable',
                    action: 'enable',
                };
            case 'broken':
                return {
                    messageKey: 'rext.gate.lockedBroken',
                    actionKey: 'rext.gate.actionRepair',
                    action: 'repair',
                };
            case 'installed':
                // Core files present but the executable is not patched yet.
                return {
                    messageKey: 'rext.gate.lockedInstalled',
                    actionKey: 'rext.gate.actionEnable',
                    action: 'enable',
                };
            default:
                return {
                    messageKey: 'rext.gate.lockedNotInstalled',
                    actionKey: 'rext.gate.actionInstall',
                    action: 'install',
                };
        }
    });

    private readonly destroyRef = inject(DestroyRef);

    /** Refresh after a mutation; a null/false result leaves the view alone. */
    private readonly onMutationResult = (result: unknown): void => {
        if (result) {
            this.refreshAfterMutation();
        }
    };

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
    private refreshAfterMutation(preserveError: RextError | null = null): void {
        // A committed mutation may have written a transaction backup: enforce
        // the retention limit once per operation (TASK #2). The prune is
        // best-effort and never blocks the refresh below.
        this.rextService.pruneBackups(this.backupLimit());
        queueMicrotask(() => {
            this.rextService
                .scan({
                    preserveOnError: preserveError !== null,
                    preserveError,
                })
                .subscribe(() => {
                    if (preserveError) {
                        const scanError = this.error();
                        if (scanError) {
                            this.rextService.setError({
                                ...preserveError,
                                message: `${preserveError.message} (${scanError.message})`,
                            });
                        } else {
                            this.rextService.setError(preserveError);
                        }
                    }
                });
        });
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
                        .subscribe(this.onMutationResult);
                } else {
                    this.rextService
                        .installCore(selected)
                        .subscribe(this.onMutationResult);
                }
            } else {
                this.rextService
                    .install(selected, false)
                    .subscribe(this.onMutationResult);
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

    /**
     * One-click install: RExtCore first (install/update/enable), then every
     * compatible Workshop sub-plugin topologically sorted by `dependencies`
     * and enabled serially. Stops immediately on the first error so the
     * backend's structured error banner and rollback stay intact.
     */
    async onInstallAll(): Promise<void> {
        const view = this.scan();
        if (!view || this.busy()) {
            return;
        }
        const plan = planRextInstallAll(view);
        if (plan.error) {
            this.rextService.setError(this.formatInstallAllError(plan.error));
            return;
        }
        if (plan.steps.length === 0) {
            return;
        }

        await this.runInstallPlan(plan.steps);
    }

    /**
     * Install a user-selected subset of available packages.
     * - Never auto-adds an unchecked active core update.
     * - Includes transitive compatible dependencies that exist in `view.available`.
     * - Preserves selections and backend errors if planning or any step fails.
     */
    async onInstallSelected(selected: RextAvailableView[]): Promise<void> {
        const view = this.scan();
        if (!view || this.busy() || selected.length === 0) {
            return;
        }

        const installedByKey = new Map(
            view.plugins.map((p) => [p.name.toLowerCase(), p]),
        );
        const availablePluginsByKey = new Map<string, RextAvailableView>();
        for (const pkg of view.available) {
            if (pkg.kind !== 'plugin' || !pkg.compatible) continue;
            const installed = installedByKey.get(pkg.name.toLowerCase());
            // Skip older/no-op Workshop manifests whose dependencies no longer apply.
            if (
                installed &&
                !pkg.needsUpdate &&
                (installed.status === 'enabled' ||
                    installed.status === 'broken')
            ) {
                continue;
            }
            availablePluginsByKey.set(pkg.name.toLowerCase(), pkg);
        }

        const scopedPaths = new Set<string>(selected.map((pkg) => pkg.path));
        const queue = [...selected];
        while (queue.length > 0) {
            const current = queue.shift()!;
            const installedCurrent = installedByKey.get(
                current.name.toLowerCase(),
            );
            // Enable-only installed plugins validate against the installed state,
            // not an older Workshop manifest carrying obsolete dependencies.
            if (
                current.kind === 'plugin' &&
                installedCurrent &&
                !current.needsUpdate
            ) {
                continue;
            }
            for (const dep of current.dependencies ?? []) {
                const depKey = dep.toLowerCase();
                const installedDep = installedByKey.get(depKey);
                // Do not auto-upgrade any unchecked installed dependency
                // (even if disabled, a Workshop major bump may violate the
                // selected plugin's declared version range).
                if (installedDep && installedDep.status !== 'broken') {
                    continue;
                }
                const depPkg = availablePluginsByKey.get(depKey);
                if (depPkg && !scopedPaths.has(depPkg.path)) {
                    scopedPaths.add(depPkg.path);
                    queue.push(depPkg);
                }
            }
        }

        const scopedAvailable = view.available.filter((pkg) =>
            scopedPaths.has(pkg.path),
        );
        // Hide an already-active core's unchecked update from `planRextInstallAll`.
        const coreSelected = selected.some((pkg) => pkg.kind === 'core');
        const plan = planRextInstallAll({
            ...view,
            available: coreSelected
                ? scopedAvailable
                : scopedAvailable.filter((pkg) => pkg.kind !== 'core'),
        });
        if (plan.error) {
            this.rextService.setError(this.formatInstallAllError(plan.error));
            return;
        }
        if (plan.steps.length === 0) {
            return;
        }

        const ok = await this.runInstallPlan(plan.steps);
        if (ok) {
            this.selectionClearVersion.update((v) => v + 1);
        }
    }

    private async runInstallPlan(
        steps: RextInstallAllStep[],
        preserveEnabledState = false,
    ): Promise<boolean> {
        this.rextService.clearError();
        const total = steps.length;
        let committedAny = false;
        let failure: RextError | null = null;
        try {
            for (let index = 0; index < total; index += 1) {
                const step = steps[index]!;
                this.installAllProgress.set({
                    current: index + 1,
                    total,
                    name: step.name,
                });
                const result = await this.executeInstallAllStep(
                    step,
                    preserveEnabledState,
                );
                if (!result) {
                    failure = this.error();
                    return false;
                }
                committedAny = true;
                // `rext_install` succeeds at IPC level when install commits but enable fails.
                if (
                    step.kind === 'install-plugin' &&
                    typeof result === 'object' &&
                    'enableError' in result &&
                    result.enableError
                ) {
                    failure = result.enableError as RextError;
                    this.rextService.setError(failure);
                    return false;
                }
            }
            return true;
        } finally {
            this.installAllProgress.set(null);
            if (committedAny || !failure) {
                this.refreshAfterMutation(failure);
            }
        }
    }

    openPluginFiles(request: RextPluginFilesRequest): void {
        this.filesModalTarget.set({
            pluginName: request.plugin.name,
            kind: request.kind,
        });
    }

    closePluginFiles(): void {
        this.filesModalTarget.set(null);
    }

    private executeInstallAllStep(
        step: RextInstallAllStep,
        preserveEnabledState = false,
    ): Promise<unknown> {
        switch (step.kind) {
            case 'install-core':
                return firstValueFrom(this.rextService.installCore(step.path));
            case 'update-core':
                return firstValueFrom(this.rextService.updateCore(step.path));
            case 'enable-core':
                return firstValueFrom(this.rextService.enableCore());
            case 'install-plugin':
                return firstValueFrom(
                    this.rextService.install(step.path, !preserveEnabledState),
                );
            case 'enable-plugin':
                return firstValueFrom(this.rextService.enable(step.name));
        }
    }

    private formatInstallAllError(error: RextInstallAllPlanError): RextError {
        switch (error.code) {
            case 'no-core':
                return {
                    code: 'rext.install_all.no_core',
                    specRef: '§9.4',
                    message: this.translocoService.translate(
                        'rext.available.installAllNoCore',
                    ),
                };
            case 'core-broken':
                return {
                    code: 'rext.install_all.core_broken',
                    specRef: '§9.6',
                    message: this.translocoService.translate(
                        'rext.available.installAllCoreBroken',
                    ),
                };
            case 'missing-dep':
                return {
                    code: 'rext.install_all.missing_dep',
                    specRef: '§9.8',
                    message: this.translocoService.translate(
                        'rext.available.installAllMissingDep',
                        {
                            plugin: error.plugin,
                            dependency: error.dependency,
                        },
                    ),
                };
            case 'cycle':
                return {
                    code: 'rext.install_all.cycle',
                    specRef: '§5.2',
                    message: this.translocoService.translate(
                        'rext.available.installAllCycle',
                        { names: error.names.join(', ') },
                    ),
                };
        }
    }

    /** Install one scanned Workshop package, optionally enabling it. */
    onInstallPackage(pkg: RextAvailableView, enable: boolean): void {
        if (!pkg.compatible || this.busy()) {
            return;
        }
        if (pkg.kind === 'core') {
            // Core packages route through the dedicated lifecycle commands:
            // an installed core turns "install" into "update" (same semantics
            // as the core-card update button); there is no "install and
            // enable" for the core.
            if (this.scan()?.core) {
                this.rextService
                    .updateCore(pkg.path)
                    .subscribe(this.onMutationResult);
            } else {
                this.rextService
                    .installCore(pkg.path)
                    .subscribe(this.onMutationResult);
            }
            return;
        }
        this.rextService
            .install(pkg.path, enable)
            .subscribe(this.onMutationResult);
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
        this.rextService.updateCore(selected).subscribe(this.onMutationResult);
    }

    /** Enable RExtCore by re-applying the patch (spec §9.5). */
    onEnableCore(): void {
        this.rextService.enableCore().subscribe(this.onMutationResult);
    }

    /** Disable RExtCore by restoring the pristine EXE (spec §9.5). */
    onDisableCore(): void {
        this.rextService.disableCore().subscribe(this.onMutationResult);
    }

    /** Run the action the hard-gate banner offers for the current state. */
    onGateAction(action: RextGateAction): void {
        if (action === 'enable') {
            this.onEnableCore();
        } else if (action === 'repair') {
            void this.onUpdateCoreFromFile();
        } else {
            void this.onInstallFromFile();
        }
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
                this.onMutationResult(result);
                return;
            }

            const failure = this.error();
            if (failure?.code !== 'order.dependency_conflict') {
                return;
            }
            const pairs = orderConflictPairs(failure);
            if (pairs.length === 0) {
                return;
            }
            // Deferred so the mutation's `finalize` has dropped the loading
            // flag before the dialog takes its own hold.
            queueMicrotask(() => void this.confirmOrderConflict(next, pairs));
        });
    }

    /**
     * Update all actionable local packages without changing enabled/disabled
     * state and without clearing unrelated checkboxes in the available panel.
     */
    async onUpdateAll(): Promise<void> {
        const view = this.scan();
        const targets = this.actionableUpdates();
        if (!view || this.busy() || targets.length === 0) {
            return;
        }
        const plan = planRextInstallAll({
            ...view,
            available: targets,
        });
        if (plan.error) {
            this.rextService.setError(this.formatInstallAllError(plan.error));
            return;
        }
        const updateSteps = plan.steps.filter(
            (step) =>
                step.kind === 'update-core' || step.kind === 'install-plugin',
        );
        if (updateSteps.length === 0) {
            return;
        }
        await this.runInstallPlan(updateSteps, true);
    }

    onJumpToAvailable(): void {
        const prefersReduced =
            typeof window !== 'undefined' &&
            window.matchMedia('(prefers-reduced-motion: reduce)').matches;
        document.getElementById('rext-available-panel')?.scrollIntoView({
            behavior: prefersReduced ? 'auto' : 'smooth',
            block: 'start',
        });
    }

    /** Open the persistent backup directory (spec §9.12). */
    onOpenBackups(): void {
        this.rextService.openBackups().subscribe();
    }

    onEnable(plugin: RextPluginView): void {
        this.rextService.enable(plugin.name).subscribe(this.onMutationResult);
    }

    onDisable(plugin: RextPluginView): void {
        this.rextService.disable(plugin.name, false).subscribe((result) => {
            if (result) {
                this.onMutationResult(result);
                return;
            }

            const failure = this.error();
            if (failure?.code !== 'installer.required_by_enabled') {
                return;
            }
            const dependents = dependentNames(failure);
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
        this.uninstallTarget.set({ name: plugin.name, isCore: false });
    }

    /** Open the uninstall modal for RExtCore (spec §9.7). */
    openCoreUninstall(): void {
        this.uninstallTarget.set({
            name: this.scan()?.core?.name || 'RExtCore',
            isCore: true,
        });
    }

    closeUninstall(): void {
        this.uninstallTarget.set(null);
    }

    confirmUninstall(options: RextUninstallOptions): void {
        const target = this.uninstallTarget();
        if (!target) {
            return;
        }
        this.uninstallTarget.set(null);
        const request: Observable<
            RextCoreUninstallReportView | RextUninstallReportView | null
        > = target.isCore
            ? this.rextService.uninstallCore(options.removeConfig)
            : this.rextService.uninstall(
                  target.name,
                  options.removeConfig,
                  options.cascade,
              );
        request.subscribe(this.onMutationResult);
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
            confirmed = await promptOrderConflict(this.translocoService, pairs);
        } catch (error) {
            console.error('REXT order conflict confirmation failed:', error);
            return;
        } finally {
            this.rextService.endBusy();
        }

        if (!confirmed) {
            return;
        }

        this.rextService.setOrder(names, true).subscribe(this.onMutationResult);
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
            confirmed = await promptCascadeDisable(
                this.translocoService,
                name,
                dependents,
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

        this.rextService.disable(name, true).subscribe(this.onMutationResult);
    }
}
