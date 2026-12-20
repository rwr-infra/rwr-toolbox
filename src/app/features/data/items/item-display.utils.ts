import { GenericItem, getItemSlot } from '../../../shared/models/items.models';

/**
 * Pure display helpers shared by the items table and its detail panel.
 */

/** Get column value safely for display */
export function getColumnValue(item: GenericItem, field: string): unknown {
    // Handle special cases for type-specific fields
    if (field === 'slot') {
        return getItemSlot(item) ?? '';
    }
    // Use type assertion for common fields
    if (
        field === 'key' ||
        field === 'name' ||
        field === 'itemType' ||
        field === 'filePath' ||
        field === 'packageName' ||
        field === 'sourceDirectory' ||
        field === 'encumbrance' ||
        field === 'price' ||
        field === 'canRespawnWith' ||
        field === 'inStock'
    ) {
        return item[field as keyof GenericItem];
    }
    return '';
}

function resolvePath(item: GenericItem, path: string): unknown {
    let value: unknown = item;
    for (const part of path.split('.')) {
        if (typeof value !== 'object' || value === null || !(part in value)) {
            return undefined;
        }
        value = (value as Record<string, unknown>)[part];
    }
    return value;
}

/** Helper to get nested property value safely */
export function getExtendedValue(item: GenericItem, path: string): string {
    const value = resolvePath(item, path);
    if (value === null || value === undefined) return '-';
    if (typeof value === 'number' && path.includes('commonness.value')) {
        return value.toFixed(2);
    }
    return String(value);
}

/** Helper to get boolean value for badge display */
export function getBooleanBadge(
    item: GenericItem,
    path: string,
): 'true' | 'false' | null {
    const value = resolvePath(item, path);
    if (value === true) return 'true';
    if (value === false) return 'false';
    return null;
}
