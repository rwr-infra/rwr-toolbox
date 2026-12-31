/**
 * Weapon data models for RWR game weapons
 * Feature: 001-weapons-directory-scanner
 */

/**
 * Stance accuracy values for different positions
 */
export interface StanceAccuracy {
    /** Stance name (running, walking, crouch_moving, standing, crouching, prone, prone_moving, over_wall) */
    stance: string;
    /** Accuracy value (0.0 - 1.0) */
    accuracy: number;
}

/**
 * Complete weapon definition from parsed .weapon XML file
 */
export interface Weapon {
    /** Unique identifier for tracking (generated backend) */
    id: string;
    /** Unique weapon identifier (filename without extension) */
    key?: string;
    /** Display name shown to users */
    name: string;
    /** Weapon category/class (assault, sniper, smg, etc.) from <tag name="..."/> */
    tag: string;
    /** Weapon class value from <specification class="..."/> (separate from tag) */
    class?: number;
    /** Icon filename from <hud_icon filename="..."/> (e.g., "hud_ak47.png") */
    hudIcon?: string | null;
    /** Ammo capacity per magazine */
    magazineSize: number;
    /** Base damage (0.0 - 1.0) */
    killProbability: number;
    /** Fire rate in seconds between shots */
    retriggerTime: number;
    /** Number of rounds per burst */
    burstShots?: number;
    /** Accuracy spread */
    spreadRange?: number;
    /** Sight range multiplier */
    sightRangeModifier?: number;
    /** Bullet velocity */
    projectileSpeed?: number;
    /** Barrel length offset */
    barrelOffset?: number;
    /** Number of projectiles spawned per shot */
    projectilesPerShot?: number | null;
    /** Reload time in seconds */
    reloadTime?: number | null;
    /** Accuracy multiplier from <specification accuracy_factor="..."/> */
    accuracyFactor?: number | null;
    /** Recoil growth per shot from <specification sustained_fire_grow_step="..."/> */
    sustainedFireGrowStep?: number | null;
    /** Recoil recovery rate from <specification sustained_fire_diminish_rate="..."/> */
    sustainedFireDiminishRate?: number | null;
    /** Whether weapon can fire while standing */
    canShootStanding?: boolean | null;
    /** Whether weapon can fire while crouching */
    canShootCrouching?: boolean | null;
    /** Drop/spawn commonness weight from <commonness value="..."/> */
    commonnessValue?: number | null;
    /** Projectile result class (e.g. "hit", "blast") */
    resultClass?: string | null;
    /** Direct/blast damage from <projectile><result damage="..."/> */
    damage?: number | null;
    /** Blast radius from <projectile><result radius="..."/> */
    blastRadius?: number | null;
    /** Blast knockback push from <projectile><result push="..."/> */
    blastPush?: number | null;
    /** Movement speed modifier from <modifier class="speed" value="..."/> */
    speedModifier?: number | null;
    /** Weight/encumbrance value */
    encumbrance?: number;
    /** In-game cost */
    price?: number;
    /** Is weapon silenced */
    suppressed: boolean;
    /** Available in loadout */
    canRespawnWith: boolean;
    /** Available for purchase */
    inStock: boolean;
    /** Related weapon modes (next_in_chain) */
    chainVariants: string[];
    /** Accuracy values per stance */
    stanceAccuracies: StanceAccuracy[];
    /** File path relative to packages directory (e.g., 'vanilla/weapons/ak47.weapon') */
    filePath: string;
    /** Original absolute XML file path */
    sourceFile: string;
    /** Package name (vanilla or mod) */
    packageName: string;
    /** Directory path where this weapon was scanned from (multi-directory support) */
    sourceDirectory: string;
    /** Error message if template resolution failed (optional) */
    templateError?: string;
}

/**
 * Error encountered during weapon scanning
 */
export interface ScanError {
    /** File that caused error */
    file: string;
    /** Error message */
    error: string;
    /** Error classification */
    severity: 'error' | 'warning';
}

/**
 * Result from weapon scanning operation
 */
export interface WeaponScanResult {
    /** All scanned weapons */
    weapons: Weapon[];
    /** Errors encountered during scan */
    errors: ScanError[];
    /** Duplicate weapon keys detected */
    duplicateKeys: string[];
    /** Scan duration in milliseconds */
    scanTime: number;
}

/**
 * Column visibility preference
 */
export interface ColumnVisibility {
    /** Column identifier */
    columnId: string;
    /** Is column currently shown */
    visible: boolean;
    /** Display order (optional) */
    order?: number;
}

/**
 * Advanced search filters
 */
export interface AdvancedFilters {
    /** Range filters */
    damage?: { min: number; max: number };
    fireRate?: { min: number; max: number };
    magazineSize?: { min: number; max: number };
    encumbrance?: { min: number; max: number };
    price?: { min: number; max: number };

    /** Stance accuracy ranges */
    stanceAccuracies?: {
        [stance: string]: { min: number; max: number };
    };

    /** Exact match filters */
    tag?: string; // assault, sniper, smg, etc.
    packages?: string[]; // multi-select `${sourceDirectory}::${packageName}` keys
    suppressed?: boolean; // true/false
    canRespawnWith?: boolean; // true/false
}

/**
 * Weapon column keys (6 default columns for 800x600 + filePath + packageName + sourceDirectory + image)
 */
export type WeaponColumnKey =
    | 'image'
    | 'key'
    | 'name'
    | 'tag'
    | 'packageName'
    | 'class'
    | 'magazineSize'
    | 'killProbability'
    | 'retriggerTime'
    | 'filePath'
    | 'sourceDirectory';

/**
 * Weapon column configuration
 */
export interface WeaponColumn {
    /** Column key */
    key: WeaponColumnKey;
    /** Field name in Weapon interface */
    field: keyof Weapon;
    /** Default label (fallback) */
    label: string;
    /** i18n key for translation */
    i18nKey: string;
    /** Text alignment */
    alignment: 'left' | 'center' | 'right';
    /** Always visible (cannot be toggled) */
    alwaysVisible?: boolean;
}
