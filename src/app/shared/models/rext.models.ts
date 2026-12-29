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

/**
 * Step reported by the backend while a mutating command runs
 * (`rext://progress`, feedback #4 / #9).
 *
 * `game-check` covers the `tasklist` game-process probe, `mutating` covers the
 * transaction itself.
 */
export type RextProgressStep = 'game-check' | 'mutating';

/** Payload of one `rext://progress` event. */
export interface RextProgressPayload {
    /** Raw step name; unknown values are dropped by the service. */
    step?: string;
}

/** Optional manifest `description`: plain text or locale-keyed map. */
export type RextDescription = string | Record<string, string>;

/** RExtCore state returned by `rext_scan` (spec §9.1). */
export interface RextCoreView {
    /** `active`, `disabled`, `installed` or `broken`. */
    status: string;
    /** Manifest name, when the manifest parsed. */
    name: string | null;
    /** Manifest version, when the manifest parsed. */
    version: string | null;
    /** `rextcoreCompatVersion`, when the manifest parsed. */
    rextcoreCompatVersion: string | null;
    /** Optional manifest `description`, when present. */
    description?: RextDescription | null;
    /** Why the core is broken; empty when installed. */
    brokenReasons: RextError[];
}

/** One installed sub-plugin returned by `rext_scan` (spec §9.1). */
export interface RextPluginView {
    /** Plugin ID (install directory name). */
    name: string;
    /** Manifest version, when the manifest parsed. */
    version: string | null;
    /** Optional manifest `description`, when present. */
    description?: RextDescription | null;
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
    /** Manifest `kind`: `plugin` or `core`. */
    kind: 'plugin' | 'core';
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
    /** Optional manifest `description`, when present. */
    description?: RextDescription | null;
    /** Declared dependency plugin names (sorted, spec §3). */
    dependencies: string[];
    /**
     * Package file modification time (ms since epoch); keys the preview
     * cache. `0` when the file metadata cannot be read.
     */
    modifiedMs: number;
    /**
     * Steam Workshop item id the package came from, when the path sits in
     * `workshop/content/<app_id>/<item>`. `null` for a manually configured
     * directory, which cannot be removed as a unit.
     */
    workshopItemId: string | null;
}

/** Successful RExtCore install report (spec §9.4). */
export interface RextCoreInstallReportView {
    /** Manifest `name`, always `RExtCore`. */
    name: string;
    /** Installed core version. */
    version: string;
    /** Derived state after the install (`active`). */
    status: string;
    /** Transaction id. */
    txid: string;
    /** Installed core directory. */
    coreDir: string;
    /** SHA-256 of the patched game executable. */
    exeSha256: string;
    /** §8.3 fingerprint backfilled into the installed manifest. */
    sectionFingerprint: string;
    /** Pristine EXE backup path. */
    originalBackup: string;
    /** Generated `ogre_init.cfg` path (spec §5.1). */
    ogreInitPath: string;
    /** Whether an empty `plugins.yaml` was created. */
    pluginsYamlCreated: boolean;
    /** Configuration targets copied on first install. */
    configInstalled: string[];
    /** Configuration targets backfilled from the package defaults because the
     * user file was missing keys. */
    configMerged: string[];
    /** Configuration targets preserved because they existed. */
    configPreserved: string[];
    /** `gameFiles` targets installed. */
    gameFiles: string[];
    /** Backup directory when anything was backed up. */
    backupDir?: string;
}

/** Successful RExtCore update report (spec §9.6). */
export interface RextCoreUpdateReportView {
    /** Installed core version before the update. */
    fromVersion: string;
    /** Installed core version after the update. */
    toVersion: string;
    /** Derived state after the update (`active` / `disabled`). */
    status: string;
    /** Whether the game executable was rewritten. */
    exeChanged: boolean;
    /** SHA-256 of the game executable after the update. */
    exeSha256: string;
    /** §8.3 fingerprint backfilled into the new manifest. */
    sectionFingerprint: string;
    /** Transaction id. */
    txid: string;
    /** Backup directory; the old core directory is backed up below it. */
    backupDir?: string;
}

/** Successful RExtCore enable/disable report (spec §9.5). */
export interface RextCoreToggleReportView {
    /** Derived state after the action (`active` / `disabled`). */
    status: string;
    /** Whether the game executable was rewritten. */
    changed: boolean;
    /** SHA-256 of the game executable after the action. */
    exeSha256: string;
    /** §8.3 fingerprint after the action. */
    sectionFingerprint: string;
    /** Transaction id when the executable was rewritten. */
    txid?: string;
    /** Backup directory when anything was backed up. */
    backupDir?: string;
}

/** One `gameFiles` target outcome of a core uninstall (spec §9.7). */
export interface RextGameFileOutcomeView {
    /** `restored`, `removed`, `missing` or `conflict`. */
    outcome: string;
    /** Game-relative target path. */
    target: string;
}

/** Successful RExtCore uninstall report (spec §9.7). */
export interface RextCoreUninstallReportView {
    /** Transaction id. */
    txid: string;
    /** Whether a managed modification was reverted to the pristine original. */
    exeRestored: boolean;
    /** SHA-256 of the game executable after the uninstall. */
    exeSha256: string;
    /** Removed core directory. */
    removedCoreDir: string;
    /** Whether `ogre_init.cfg` was present inside the removed directory. */
    removedOgreInit: boolean;
    /** Whether `plugins.yaml` was removed. */
    removedPluginsYaml: boolean;
    /** Removed user configuration directory, with `removeConfig`. */
    removedConfigDir?: string;
    /** Removed runtime log directory, with `removeConfig`. */
    removedLogsDir?: string;
    /** Removed native template record, with `removeConfig`. */
    removedDefaultsDir?: string;
    /** `gameFiles` targets resolved by the uninstall. */
    gameFiles: RextGameFileOutcomeView[];
    /** Pristine EXE backup kept for a future reinstall. */
    originalBackup: string;
    /** Backup directory when anything was backed up. */
    backupDir?: string;
}

/** New `plugins.yaml` order after a reorder (spec §5.2). */
export interface RextEnabledOrderView {
    /** Effective `plugins.yaml` order after the reorder. */
    enabled: string[];
}

export type RextPluginFileKind = 'config' | 'log';

export interface RextPluginFileEntryView {
    relPath: string;
    name: string;
    size: number;
    modifiedMs: number;
}

export interface RextPluginFileContentView {
    path: string;
    content: string;
    size: number;
    truncated: boolean;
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
    /** Configuration targets backfilled from the package defaults because the
     * user file was missing keys. */
    configMerged: string[];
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
    /** Set when install committed but the follow-up enable step failed. */
    enableError?: RextError;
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
