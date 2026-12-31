import {
    DestroyRef,
    Injectable,
    computed,
    inject,
    signal,
} from '@angular/core';
import { Observable, Subscriber, from, of } from 'rxjs';
import { map, catchError, finalize, shareReplay, tap } from 'rxjs/operators';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
    RextAvailableView,
    RextCoreInstallReportView,
    RextCoreToggleReportView,
    RextCoreUpdateReportView,
    RextCoreUninstallReportView,
    RextDisableReportView,
    RextEnabledOrderView,
    RextEnableReportView,
    RextError,
    RextInstallView,
    RextPluginFileContentView,
    RextPluginFileEntryView,
    RextPluginFileKind,
    RextProgressPayload,
    RextProgressStep,
    RextScanView,
    RextUninstallReportView,
} from '../../../shared/models/rext.models';
import { SettingsService } from '../../../core/services/settings.service';

/** Event a mutating RExt command emits with the step it is currently on. */
const REXT_PROGRESS_EVENT = 'rext://progress';

/**
 * Turn a rejected `invoke` reason into the structured RExt error shape.
 *
 * RExt commands reject with a [`RextError`] object; anything else (a JS
 * exception, a missing Tauri runtime in the browser preview) is wrapped so the
 * page can always render `code` + `message`.
 */
function normalizeRextError(error: unknown): RextError {
    if (typeof error === 'object' && error !== null) {
        const candidate = error as Partial<RextError>;
        if (
            typeof candidate.code === 'string' &&
            typeof candidate.message === 'string'
        ) {
            return {
                code: candidate.code,
                specRef:
                    typeof candidate.specRef === 'string'
                        ? candidate.specRef
                        : '',
                message: candidate.message,
                details:
                    typeof candidate.details === 'object' &&
                    candidate.details !== null
                        ? (candidate.details as Record<string, unknown>)
                        : undefined,
            };
        }
    }

    return {
        code: 'ui.invoke_failed',
        specRef: '',
        message: error instanceof Error ? error.message : String(error),
    };
}

/**
 * RExt sub-plugin management (Tauri `rext_*` commands).
 *
 * Read-only scan state, loading state and structured errors are exposed as
 * read-only signals; every command funnels failures into `errorSig` instead of
 * throwing, so the page renders one error panel regardless of the command.
 */
@Injectable({
    providedIn: 'root',
})
export class RextService {
    private settingsService = inject(SettingsService);
    private destroyRef = inject(DestroyRef);

    private loadingState = signal<boolean>(false);
    private errorState = signal<RextError | null>(null);
    private scanState = signal<RextScanView | null>(null);
    private scannedGameDirState = signal<string | null>(null);
    private progressState = signal<RextProgressStep | null>(null);

    /** Preview data URL per package path; `null` marks a missing preview. */
    private readonly previewCache = new Map<string, string | null>();
    /** In-flight preview requests, so a repeated render does not refetch. */
    private readonly previewRequests = new Map<
        string,
        Observable<string | null>
    >();
    /** Bumped by a successful scan; late preview responses from before it are dropped. */
    private previewGeneration = 0;
    /** Scan subscribers queued while another scan is in flight. */
    private pendingScanSubscribers = new Set<Subscriber<RextScanView | null>>();
    private pendingScanPreserveError: RextError | null = null;
    /** Last-seen package mtime per available package path (cache invalidation). */
    private readonly previewMtimes = new Map<string, number>();

    readonly loadingSig = this.loadingState.asReadonly();
    readonly errorSig = this.errorState.asReadonly();
    readonly scanSig = this.scanState.asReadonly();

    /** Step the running mutation is on, or `null` when idle. */
    readonly progressStepSig = this.progressState.asReadonly();

    /**
     * Unique Workshop packages that have a newer version than the currently
     * installed core or plugin, sorted with RExtCore first then by name.
     * Returns empty immediately when Workshop scanning is turned off.
     */
    readonly updatablePackagesSig = computed<RextAvailableView[]>(() => {
        if (!this.settingsService.settings().workshopScanEnabled) {
            return [];
        }
        const currentDir = this.gameDirSig();
        if (!currentDir || this.scannedGameDirState() !== currentDir) {
            return [];
        }
        const scan = this.scanState();
        if (!scan) {
            return [];
        }
        const byKey = new Map<string, RextAvailableView>();
        for (const pkg of scan.available) {
            if (!pkg.needsUpdate) {
                continue;
            }
            const key = `${pkg.kind}:${pkg.name.toLowerCase()}`;
            const prev = byKey.get(key);
            if (!prev || compareVersions(pkg.version, prev.version) > 0) {
                byKey.set(key, pkg);
            }
        }
        return Array.from(byKey.values()).sort((a, b) => {
            if (a.kind !== b.kind) {
                return a.kind === 'core' ? -1 : 1;
            }
            return a.name.localeCompare(b.name, undefined, {
                sensitivity: 'base',
            });
        });
    });

    constructor() {
        let unlisten: (() => void) | null = null;
        let destroyed = false;

        listen<RextProgressPayload>(REXT_PROGRESS_EVENT, (event) => {
            // A step that lands after its command finished must not stick.
            if (!this.loadingState()) {
                return;
            }
            const step = event.payload?.step;
            // Unknown step names are dropped instead of leaking into i18n.
            this.progressState.set(
                step === 'game-check' || step === 'mutating' ? step : null,
            );
        })
            .then((stop) => {
                if (destroyed) {
                    stop();
                    return;
                }
                unlisten = stop;
            })
            .catch(() => {
                // No Tauri runtime (browser preview): no step to report.
            });

        this.destroyRef.onDestroy(() => {
            destroyed = true;
            unlisten?.();
        });
    }

    /** Configured game install directory, trimmed; `null` when unset. */
    readonly gameDirSig = computed(() =>
        trimToNull(this.settingsService.settings().gameInstallDirectory),
    );

    /**
     * Configured REXT scan directories, trimmed; empty when unset.
     *
     * An empty list lets the backend derive the Steam Workshop item dirs from
     * the game installation (spec §9.2).
     */
    readonly workshopDirsSig = computed(() =>
        this.settingsService
            .settings()
            .rextWorkshopDirectories.map((path) => path.trim())
            .filter((path) => path !== ''),
    );

    /**
     * Read-only scan (spec §9.1 / §9.2).
     *
     * An unconfigured game directory is not an error: the page shows setup
     * guidance instead. The scan clears any previous error.
     *
     * A request arriving while another scan runs (the init scan plus the
     * refresh button, or a post-mutation refresh racing a slow scan) is not
     * dropped: it is queued and executed when the in-flight scan settles, so
     * a mutation can never have its follow-up scan swallowed by the page's
     * initial scan.
     */
    scan(options?: {
        preserveOnError?: boolean;
        preserveError?: RextError | null;
        /** Background probe mode (e.g. Dashboard): skip queuing and never mutate error state. */
        silent?: boolean;
    }): Observable<RextScanView | null> {
        if (this.loadingState()) {
            if (options?.silent) {
                return of(null);
            }
            // Queue behind the in-flight scan: preserve any mutation error
            // across the drained follow-up scan so diagnostics are never lost.
            return new Observable<RextScanView | null>((subscriber) => {
                this.pendingScanSubscribers.add(subscriber);
                if (options?.preserveError) {
                    this.pendingScanPreserveError = options.preserveError;
                }
                return () => {
                    this.pendingScanSubscribers.delete(subscriber);
                };
            });
        }

        const gameDir = this.getGameDir();
        if (!gameDir) {
            if (!options?.silent) {
                this.errorState.set(null);
                this.scanState.set(null);
                this.scannedGameDirState.set(null);
            }
            return of(null);
        }

        this.loadingState.set(true);
        if (!options?.silent) {
            this.errorState.set(null);
        }

        return from(
            invoke<RextScanView>('rext_scan', {
                gameDir,
                workshopDirs: this.getWorkshopDirs(),
                disabledItems: this.settingsService.getDisabledWorkshopItems(),
                // `false` runs an installed-only scan on the backend: the
                // core and installed plugins are still refreshed while the
                // Workshop filesystem stays untouched.
                scanWorkshop: this.settingsService.getWorkshopScanEnabled(),
            }),
        ).pipe(
            tap((view) => {
                // A scan started while Workshop scanning was enabled can
                // finish after the switch was turned off (the page was
                // revisited or Settings toggled). Never restore packages in
                // that case: the current setting wins at commit time.
                const workshopEnabled =
                    this.settingsService.getWorkshopScanEnabled();
                const committed: RextScanView = workshopEnabled
                    ? view
                    : { ...view, available: [], incompatible: [] };
                // A scan may describe rebuilt packages at the same paths.
                this.previewGeneration += 1;
                // Invalidate only entries whose file changed on disk: the
                // backend reports each available package's modification time,
                // so the usual scan (page re-entry, refresh after an
                // unrelated mutation) leaves every thumbnail cached instead
                // of paying one full package validation per row.
                const seen = new Map<string, number>();
                for (const pkg of committed.available) {
                    seen.set(pkg.path, pkg.modifiedMs);
                }
                for (const [path, mtime] of this.previewMtimes) {
                    const current = seen.get(path);
                    // Missing from this scan (workshop changed) or modified.
                    if (current === undefined || current !== mtime) {
                        this.previewCache.delete(path);
                        this.previewRequests.delete(path);
                        this.previewMtimes.delete(path);
                    }
                }
                for (const [path, mtime] of seen) {
                    this.previewMtimes.set(path, mtime);
                }
                this.scannedGameDirState.set(gameDir);
                this.scanState.set(committed);
            }),
            catchError((error: unknown) => {
                if (!options?.preserveOnError && !options?.silent) {
                    this.scanState.set(null);
                    this.scannedGameDirState.set(null);
                }
                if (!options?.silent) {
                    this.errorState.set(normalizeRextError(error));
                }
                return of(null);
            }),
            finalize(() => {
                this.loadingState.set(false);
                // A queued request (refresh pressed mid-scan, mutation
                // follow-up) starts now, serially: one scan at a time keeps
                // `loadingState` monotonic and the backend uncontended.
                if (this.pendingScanSubscribers.size > 0) {
                    queueMicrotask(() => {
                        if (
                            this.pendingScanSubscribers.size > 0 &&
                            !this.loadingState()
                        ) {
                            const waiters = Array.from(
                                this.pendingScanSubscribers,
                            );
                            this.pendingScanSubscribers.clear();
                            const carriedError = this.pendingScanPreserveError;
                            this.pendingScanPreserveError = null;
                            this.scan({
                                preserveOnError: carriedError !== null,
                                preserveError: carriedError,
                            }).subscribe({
                                next: (value) => {
                                    if (carriedError) {
                                        const scanError = this.errorState();
                                        this.errorState.set(
                                            scanError
                                                ? {
                                                      ...carriedError,
                                                      message: `${carriedError.message} (${scanError.message})`,
                                                  }
                                                : carriedError,
                                        );
                                    }
                                    for (const sub of waiters) {
                                        sub.next(value);
                                        sub.complete();
                                    }
                                },
                                error: (err: unknown) => {
                                    for (const sub of waiters) {
                                        sub.error(err);
                                    }
                                },
                            });
                        }
                    });
                }
            }),
        );
    }

    /** Detect the manifest `kind` of one `.rextpkg` (spec §3). */
    packageKind(path: string): Observable<'plugin' | 'core' | null> {
        return from(
            invoke<string>('rext_package_kind', { packagePath: path }),
        ).pipe(
            map((kind) => (kind === 'plugin' || kind === 'core' ? kind : null)),
            catchError((error: unknown) => {
                this.errorState.set(normalizeRextError(error));
                return of(null);
            }),
        );
    }

    /** Install one `.rextpkg`, optionally enabling it after commit (spec §9.8). */
    install(
        packagePath: string,
        enable: boolean,
    ): Observable<RextInstallView | null> {
        return this.mutate<RextInstallView>('rext_install', {
            packagePath,
            enable,
        });
    }

    /** Install RExtCore from a `kind: core` package (spec §9.4). */
    installCore(
        packagePath: string,
    ): Observable<RextCoreInstallReportView | null> {
        return this.mutate<RextCoreInstallReportView>('rext_install_core', {
            packagePath,
        });
    }

    /** Update RExtCore with a same-baseline package (spec §9.6). */
    updateCore(
        packagePath: string,
    ): Observable<RextCoreUpdateReportView | null> {
        return this.mutate<RextCoreUpdateReportView>('rext_update_core', {
            packagePath,
        });
    }

    /** Enable RExtCore by re-applying the patch (spec §9.5). */
    enableCore(): Observable<RextCoreToggleReportView | null> {
        return this.mutate<RextCoreToggleReportView>('rext_enable_core', {});
    }

    /** Disable RExtCore by restoring the pristine EXE (spec §9.5). */
    disableCore(): Observable<RextCoreToggleReportView | null> {
        return this.mutate<RextCoreToggleReportView>('rext_disable_core', {});
    }

    /** Uninstall RExtCore, optionally removing its config (spec §9.7). */
    uninstallCore(
        removeConfig: boolean,
    ): Observable<RextCoreUninstallReportView | null> {
        return this.mutate<RextCoreUninstallReportView>('rext_uninstall_core', {
            removeConfig,
        });
    }

    /** Reorder the enabled plugins (`plugins.yaml`, spec §5.2). */
    setOrder(
        names: string[],
        force: boolean,
    ): Observable<RextEnabledOrderView | null> {
        return this.mutate<RextEnabledOrderView>('rext_set_order', {
            names,
            force,
        });
    }

    /**
     * Open the persistent backup directory in the OS file manager (spec §9.12).
     *
     * A missing directory is reported as a structured error by the backend and
     * rendered by the page-level error banner.
     */
    openBackups(): Observable<boolean> {
        const gameDir = this.getGameDir();
        if (!gameDir) {
            return of(false);
        }
        this.errorState.set(null);
        return from(invoke<void>('rext_open_backups', { gameDir })).pipe(
            map(() => true),
            catchError((error: unknown) => {
                this.errorState.set(normalizeRextError(error));
                return of(false);
            }),
        );
    }

    /**
     * Keep only the newest `limit` transaction backup directories (TASK #2).
     *
     * Fire-and-forget: retention is best-effort, so a failed prune never
     * raises the page-level error banner and callers do not await it.
     */
    pruneBackups(limit: number): void {
        const gameDir = this.getGameDir();
        if (!gameDir) {
            return;
        }
        void invoke<unknown>('rext_prune_backups', { gameDir, limit }).catch(
            (error: unknown) => {
                // Retention never blocks or fails the mutation that ran;
                // failures surface only in the debug log (TASK decision).
                console.warn('[REXT] backup prune skipped:', error);
            },
        );
    }

    /**
     * Manifest `preview` image of one package as a data URL (spec §3.2).
     *
     * Thumbnails are decorative: failures resolve to `null` instead of raising
     * the page-level error banner. Results (including `null`) are cached per
     * package path, and concurrent callers share one request.
     */
    packagePreview(packagePath: string): Observable<string | null> {
        const cached = this.previewCache.get(packagePath);
        if (cached !== undefined) {
            return of(cached);
        }
        const pending = this.previewRequests.get(packagePath);
        if (pending) {
            return pending;
        }

        const generation = this.previewGeneration;
        const request = from(
            invoke<string | null>('rext_package_preview', { packagePath }),
        ).pipe(
            map((dataUrl) => dataUrl ?? null),
            catchError(() => of<string | null>(null)),
            tap((dataUrl) => {
                // A scan completed while the request was in flight: the
                // package may have changed, so do not cache the result.
                if (generation === this.previewGeneration) {
                    this.previewCache.set(packagePath, dataUrl);
                }
            }),
            finalize(() => {
                if (this.previewRequests.get(packagePath) === request) {
                    this.previewRequests.delete(packagePath);
                }
            }),
            shareReplay({ bufferSize: 1, refCount: false }),
        );
        this.previewRequests.set(packagePath, request);
        return request;
    }

    /** Enable one installed sub-plugin (spec §9.9). */
    enable(name: string): Observable<RextEnableReportView | null> {
        return this.mutate<RextEnableReportView>('rext_enable', { name });
    }

    /** Disable one sub-plugin, optionally cascading to dependents (spec §9.10). */
    disable(
        name: string,
        cascade: boolean,
    ): Observable<RextDisableReportView | null> {
        return this.mutate<RextDisableReportView>('rext_disable', {
            name,
            cascade,
        });
    }

    /** Uninstall one sub-plugin, optionally removing its config (spec §9.12). */
    uninstall(
        name: string,
        removeConfig: boolean,
        force = false,
    ): Observable<RextUninstallReportView | null> {
        return this.mutate<RextUninstallReportView>('rext_uninstall', {
            name,
            removeConfig,
            force,
        });
    }

    async listPluginFiles(
        name: string,
        kind: RextPluginFileKind,
    ): Promise<RextPluginFileEntryView[]> {
        const gameDir = this.getGameDir();
        if (!gameDir) return [];
        return invoke<RextPluginFileEntryView[]>('rext_list_plugin_files', {
            gameDir,
            name,
            kind,
        });
    }

    async readPluginFile(
        name: string,
        kind: RextPluginFileKind,
        relPath: string,
    ): Promise<RextPluginFileContentView> {
        const gameDir = this.getGameDir();
        if (!gameDir) {
            throw new Error('Game directory is not configured');
        }
        return invoke<RextPluginFileContentView>('rext_read_plugin_file', {
            gameDir,
            name,
            kind,
            relPath,
        });
    }

    async openPluginDir(name: string, kind: RextPluginFileKind): Promise<void> {
        const gameDir = this.getGameDir();
        if (!gameDir) return;
        await invoke('rext_open_plugin_dir', { gameDir, name, kind });
    }

    getGameDir(): string | null {
        return trimToNull(this.settingsService.getGameInstallDirectory());
    }

    getWorkshopDirs(): string[] {
        return this.workshopDirsSig();
    }

    clearError(): void {
        this.errorState.set(null);
    }

    setError(error: RextError | null): void {
        this.errorState.set(error);
    }

    /**
     * Hold the shared loading flag while a native dialog is open, so no other
     * command can start behind the dialog.
     */
    beginBusy(): void {
        this.loadingState.set(true);
    }

    /** Release the hold opened by [`beginBusy`]. */
    endBusy(): void {
        this.loadingState.set(false);
    }

    private mutate<T>(
        command: string,
        args: Record<string, unknown>,
    ): Observable<T | null> {
        if (this.loadingState()) {
            return of(null);
        }

        const gameDir = this.getGameDir();
        if (!gameDir) {
            // The page hides every mutation until a game directory is set.
            return of(null);
        }

        this.loadingState.set(true);
        this.errorState.set(null);
        this.progressState.set(null);

        return from(invoke<T>(command, { ...args, gameDir })).pipe(
            catchError((error: unknown) => {
                this.errorState.set(normalizeRextError(error));
                return of(null);
            }),
            finalize(() => {
                this.loadingState.set(false);
                this.progressState.set(null);
            }),
        );
    }
}

export function compareVersions(left: string, right: string): number {
    const split = (v: string) => {
        const withoutBuild = v.split('+')[0] ?? v;
        const dash = withoutBuild.indexOf('-');
        const core = (dash === -1 ? withoutBuild : withoutBuild.slice(0, dash))
            .split('.')
            .map((part) => Number.parseInt(part, 10))
            .map((n) => (Number.isFinite(n) ? n : 0));
        const pre = dash === -1 ? '' : withoutBuild.slice(dash + 1);
        return { core, pre };
    };
    const a = split(left);
    const b = split(right);
    const len = Math.max(a.core.length, b.core.length);
    for (let i = 0; i < len; i += 1) {
        const diff = (a.core[i] ?? 0) - (b.core[i] ?? 0);
        if (diff !== 0) {
            return diff;
        }
    }
    // Stable release ranks higher than prerelease for the same core tuple.
    if (a.pre === b.pre) return 0;
    if (!a.pre) return 1;
    if (!b.pre) return -1;
    return a.pre.localeCompare(b.pre, undefined, { numeric: true });
}

function trimToNull(value: string | null | undefined): string | null {
    const trimmed = value?.trim() ?? '';
    return trimmed === '' ? null : trimmed;
}
