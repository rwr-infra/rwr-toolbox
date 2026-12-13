import {
    DestroyRef,
    Injectable,
    computed,
    inject,
    signal,
} from '@angular/core';
import { Observable, from, of } from 'rxjs';
import { map, catchError, finalize, tap } from 'rxjs/operators';
import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import {
    RextCoreInstallReportView,
    RextCoreToggleReportView,
    RextCoreUninstallReportView,
    RextDisableReportView,
    RextEnabledOrderView,
    RextEnableReportView,
    RextError,
    RextInstallView,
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
    private progressState = signal<RextProgressStep | null>(null);

    readonly loadingSig = this.loadingState.asReadonly();
    readonly errorSig = this.errorState.asReadonly();
    readonly scanSig = this.scanState.asReadonly();

    /** Step the running mutation is on, or `null` when idle. */
    readonly progressStepSig = this.progressState.asReadonly();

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

    /** Optional REXT Workshop directory, trimmed; `null` when unset. */
    readonly workshopDirSig = computed(() =>
        trimToNull(this.settingsService.settings().rextWorkshopDirectory),
    );

    /**
     * Read-only scan (spec §9.1 / §9.2).
     *
     * An unconfigured game directory is not an error: the page shows setup
     * guidance instead. The scan clears any previous error.
     */
    scan(): Observable<RextScanView | null> {
        if (this.loadingState()) {
            return of(null);
        }

        const gameDir = this.getGameDir();
        if (!gameDir) {
            this.errorState.set(null);
            this.scanState.set(null);
            return of(null);
        }

        this.loadingState.set(true);
        this.errorState.set(null);

        return from(
            invoke<RextScanView>('rext_scan', {
                gameDir,
                workshopDir: this.getWorkshopDir(),
            }),
        ).pipe(
            tap((view) => this.scanState.set(view)),
            catchError((error: unknown) => {
                this.scanState.set(null);
                this.errorState.set(normalizeRextError(error));
                return of(null);
            }),
            finalize(() => {
                this.loadingState.set(false);
            }),
        );
    }

    /** Detect the manifest `kind` of one `.rextpkg` (spec §3). */
    packageKind(path: string): Observable<'plugin' | 'core' | null> {
        return from(invoke<string>('rext_package_kind', { packagePath: path })).pipe(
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
    setOrder(names: string[]): Observable<RextEnabledOrderView | null> {
        return this.mutate<RextEnabledOrderView>('rext_set_order', { names });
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
    ): Observable<RextUninstallReportView | null> {
        return this.mutate<RextUninstallReportView>('rext_uninstall', {
            name,
            removeConfig,
        });
    }

    getGameDir(): string | null {
        return trimToNull(this.settingsService.getGameInstallDirectory());
    }

    getWorkshopDir(): string | null {
        return trimToNull(this.settingsService.getRextWorkshopDirectory());
    }

    clearError(): void {
        this.errorState.set(null);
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

function trimToNull(value: string | null | undefined): string | null {
    const trimmed = value?.trim() ?? '';
    return trimmed === '' ? null : trimmed;
}
