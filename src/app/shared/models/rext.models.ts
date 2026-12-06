/**
 * TypeScript mirrors of the `rext_*` Tauri command views
 * (`src-tauri/src/rext/commands.rs`, serialized with `rename_all = "camelCase"`).
 */

/**
 * Canonical structured RExt error crossing the Tauri boundary.
 *
 * `code` is the machine readable reason code (`rext.game_running`,
 * `installer.*`, `state.*`, `package.*`, ...), `specRef` the spec chapter and
 * `message` a human readable diagnostic. `details` only carries structured
 * payloads the UI renders (dependents, dependency names, required versions,
 * ...).
 */
export interface RextError {
    code: string;
    specRef: string;
    message: string;
    details?: Record<string, unknown>;
}

/** Fail-soft scan finding; shares the serialized error shape. */
export type RextWarning = RextError;

/** RExtCore state returned by `rext_scan` (spec §9.1). */
export interface RextCoreView {
    /** `installed` or `broken`. */
    status: string;
    /** Manifest name, when the manifest parsed. */
    name: string | null;
    /** Manifest version, when the manifest parsed. */
    version: string | null;
    /** `rextcoreCompatVersion`, when the manifest parsed. */
    rextcoreCompatVersion: string | null;
    /** Why the core is broken; empty when installed. */
    brokenReasons: RextError[];
}

/** One installed sub-plugin returned by `rext_scan` (spec §9.1). */
export interface RextPluginView {
    /** Plugin ID (install directory name). */
    name: string;
    /** Manifest version, when the manifest parsed. */
    version: string | null;
    /** `enabled`, `installed` or `broken`. */
    status: string;
    /** 1-based position in `plugins.yaml`, when enabled. */
    order: number | null;
    /** Why the plugin is broken; empty when not broken. */
    brokenReasons: RextError[];
}

/** One installable Workshop plugin package (spec §9.2). */
export interface RextAvailableView {
    /** Manifest `name`. */
    name: string;
    /** Manifest `version`. */
    version: string;
    /** Manifest `rextcoreCompatVersion`. */
    rextcoreCompatVersion: string;
    /** Whether the installed RExtCore satisfies `rextcoreCompatVersion`. */
    compatible: boolean;
    /** An installed item with the same name has a lower version. */
    needsUpdate: boolean;
    /** Package file on disk. */
    path: string;
    /** Manifest `entryDll`. */
    entryDll: string;
}

/** One Workshop package rejected by protocol validation (spec §9.2). */
export interface RextIncompatibleView {
    /** Package file name, or the full path when the name is unavailable. */
    name: string;
    /** Package file on disk. */
    path: string;
    /** Structured validation failure. */
    error: RextError;
}

/** Complete read-only view returned by `rext_scan` (spec §9.2). */
export interface RextScanView {
    /** RExtCore state; `null` when not installed. */
    core: RextCoreView | null;
    /** Installed sub-plugins, sorted case insensitively by name. */
    plugins: RextPluginView[];
    /** Effective `plugins.yaml` order (ghosts filtered out). */
    enabled: string[];
    /** Installable plugin packages from the Workshop directory. */
    available: RextAvailableView[];
    /** Workshop packages that failed protocol validation. */
    incompatible: RextIncompatibleView[];
    /** Fail-soft findings from installed-state scanning. */
    warnings: RextWarning[];
}

/** Successful install report (spec §9.8). */
export interface RextInstallReportView {
    /** Plugin `name`. */
    name: string;
    /** Installed product version. */
    version: string;
    /** `installed`, or `enabled` when a reinstall kept an existing entry. */
    status: string;
    /** Transaction id. */
    txid: string;
    /** Installed code directory. */
    installedDir: string;
    /** Native template directory for this version (spec §9.13). */
    defaultsDir: string;
    /** Log directory (spec §9.8 step 7). */
    logsDir: string;
    /** Configuration targets copied on first install. */
    configInstalled: string[];
    /** Configuration targets preserved because they existed. */
    configPreserved: string[];
    /** Backup directory when anything was backed up. */
    backupDir?: string;
}

/** Successful enable report (spec §9.9). */
export interface RextEnableReportView {
    /** Plugin name, using the installed directory casing. */
    name: string;
    /** Derived state (`enabled`). */
    status: string;
    /** Effective `plugins.yaml` order after the action. */
    enabled: string[];
    /** Whether `plugins.yaml` was rewritten. */
    changed: boolean;
}

/** Successful install result, including the optional enable step (spec §9.8). */
export interface RextInstallView {
    /** Completed install transaction. */
    install: RextInstallReportView;
    /** Completed enable step for "install and enable". */
    enable?: RextEnableReportView;
}

/** Successful disable report (spec §9.10). */
export interface RextDisableReportView {
    /** Plugin name, using the installed directory casing. */
    name: string;
    /** Derived state (`installed` means disabled but still on disk). */
    status: string;
    /** Effective `plugins.yaml` order after the action. */
    enabled: string[];
    /** Enabled dependents removed by `cascade = true`. */
    cascaded: string[];
    /** Removal order: cascaded dependents first, then the requested plugin. */
    removed: string[];
    /** Whether `plugins.yaml` was rewritten. */
    changed: boolean;
}

/** Successful uninstall report (spec §9.12). */
export interface RextUninstallReportView {
    /** Plugin name, using the installed directory casing. */
    name: string;
    /** Removed code directory. */
    removedPluginDir: string;
    /** Removed configuration directory, when `removeConfig` was requested. */
    removedConfigDir?: string;
    /** Configuration directory kept by default. */
    retainedConfigDir?: string;
    /** Removed native template directory (spec §9.12 step 6). */
    removedDefaultsDir?: string;
    /** Transaction id. */
    txid: string;
    /** Backup directory when anything was backed up. */
    backupDir?: string;
}
