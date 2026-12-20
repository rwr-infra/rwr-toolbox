/**
 * Narrow an unknown value to a plain object record (non-null, non-array).
 */
export function isRecord(value: unknown): value is Record<string, unknown> {
    return typeof value === 'object' && value !== null && !Array.isArray(value);
}
