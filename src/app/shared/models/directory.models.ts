/**
 * Directory Models
 *
 * Models for managing scan directory configuration, validation, and progress tracking.
 */

/**
 * Represents a user-configured directory for scanning game data
 */
export interface ScanDirectory {
    /** Unique identifier for this directory configuration */
    id: string;

    /** Full file system path to the directory */
    path: string;

    /** Current validation status */
    status: DirectoryStatus;

    /** Display name (extracted from path or user-provided) */
    displayName: string;

    /** Timestamp when this directory was added */
    addedAt: number;

    /** Timestamp of last successful scan (0 if never scanned) */
    lastScannedAt: number;

    /** Number of items found in last scan */
    itemCount?: number;

    /** Number of weapons found in last scan */
    weaponCount?: number;

    /** Optional: Type classification (game/workshop/other) */
    type?: 'game' | 'workshop' | 'other';

    /** Include this directory in scans (default: true) */
    active?: boolean;

    /** Number of package subdirectories */
    packageCount?: number;

    /** Last validation error if status is 'invalid' */
    lastError?: ValidationResult;
}

/**
 * Validation status of a directory
 */
export type DirectoryStatus =
    | 'valid' // Directory exists and contains media subdirectory
    | 'invalid' // Directory failed validation
    | 'pending'; // Validation in progress

/**
 * Result of directory validation from backend
 */
export interface ValidationResult {
    /** Whether the directory is valid for scanning */
    valid: boolean;

    /** Error code if validation failed */
    errorCode: DirectoryErrorCode | null;

    /** Localized error message for display */
    message: string;

    /** Optional: Additional context */
    details?: {
        /** Whether the path exists */
        pathExists: boolean;
        /** Whether the path is a directory */
        isDirectory: boolean;
        /** Whether the path is readable */
        isReadable: boolean;
        /** Whether media subdirectory exists */
        hasMediaSubdirectory: boolean;
    };

    /** Number of package subdirectories found */
    packageCount?: number;
}

/**
 * Error codes for directory validation
 */
export type DirectoryErrorCode =
    | 'path_not_found' // Path does not exist on filesystem
    | 'not_a_directory' // Path exists but is not a directory
    | 'access_denied' // Directory exists but cannot be read
    | 'missing_media_subdirectory' // Directory exists but lacks media subdirectory
    | 'packages_not_found' // Base game packages folder not found
    | 'duplicate_directory'; // Directory already in configured list

/**
 * Where a detected Steam game installation came from.
 * Ordered from highest to lowest credibility.
 */
export type InstallSource =
    | 'uninstall'
    | 'manifest'
    | 'steamPath'
    | 'wellKnown'
    | 'envFallback';

/**
 * Why a detected installation candidate is not a valid game directory.
 */
export type DetectWarning =
    | 'drive_missing'
    | 'not_a_steam_layout'
    | 'not_installed';

/**
 * Read-only Steam game installation candidate from `detect_rwr_install`.
 */
export interface DetectedInstall {
    /** Normalized game installation base directory */
    path: string;
    /** Signal that produced this candidate */
    source: InstallSource;
    /** Steam root used for discovery, when known */
    steamRoot: string | null;
    /** Steam library containing the game, when known */
    libraryRoot: string | null;
    /** Whether the directory passes game install validation */
    valid: boolean;
    /** Number of game packages found in a valid directory */
    packageCount: number | null;
    /** Steam appmanifest StateFlags, informational only */
    stateFlags: number | null;
    /** Reason an invalid candidate was rejected */
    reason: DetectWarning | null;
}

/**
 * Progress tracking for multi-directory scanning
 */
export interface ScanProgress {
    /** Total number of directories to scan */
    total: number;

    /** Number of directories completed */
    completed: number;

    /** Currently scanning directory path */
    currentPath: string | null;

    /** Scan state */
    state: ScanState;

    /** Errors encountered during scan (path → error message) */
    errors: Record<string, string>;
}

/**
 * Scan state during multi-directory scanning
 */
export type ScanState =
    | 'idle' // Not scanning
    | 'scanning' // Currently scanning directories
    | 'completed' // All directories scanned
    | 'partial'; // Some directories failed, others succeeded

/**
 * One unpacked game package found inside `<workshop_item>/media/packages/<name>`.
 */
export interface WorkshopMediaPackage {
    /** Directory name under `media/packages/` (matches Weapon/Item.packageName). */
    name: string;
    /** Whether `package_config.xml` exists at the package root. */
    hasConfig: boolean;
    weaponCount: number;
    itemCount: number;
    mapCount: number;
    fileCount: number;
    sizeBytes: number;
}

/**
 * One auto-detected Steam Workshop item containing unpacked `media/packages/*`.
 */
export interface WorkshopMediaSource {
    itemId: string;
    path: string;
    sizeBytes: number;
    modifiedMs: number;
    weaponCount: number;
    itemCount: number;
    mapCount: number;
    fileCount: number;
    packages: WorkshopMediaPackage[];
}
