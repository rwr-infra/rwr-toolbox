import {
    IHotkeyProfile,
    IShareProfileItem,
    IHotkeyProfileCreate,
    isShareProfileItem,
} from '../models/hotkeys.models';

/** Transform profile to share format (remove id for portability) */
export function transformProfileToShare(
    profile: IHotkeyProfile,
): IShareProfileItem {
    const { id, ...profileWithoutId } = profile;
    return { type: 'profile', value: profileWithoutId };
}

/** A usable profile timestamp: a safe integer within the JS Date range */
export function toValidTimestamp(value: unknown): number | undefined {
    return typeof value === 'number' &&
        Number.isSafeInteger(value) &&
        value > 0 &&
        value <= 8_640_000_000_000_000
        ? value
        : undefined;
}

/** Transform share format back to profile create data (generate new id later) */
export function transformShareToProfile(
    shareItem: IShareProfileItem,
): IHotkeyProfileCreate & { createdAt?: number; updatedAt?: number } {
    const createdAt = toValidTimestamp(shareItem.value.createdAt);
    const updatedAt = toValidTimestamp(shareItem.value.updatedAt);

    return {
        title: shareItem.value.title,
        config: shareItem.value.config,
        ...(createdAt !== undefined ? { createdAt } : {}),
        ...(updatedAt !== undefined ? { updatedAt } : {}),
    };
}

/** Validate clipboard content as share format */
export function validateShareFormat(text: string): IShareProfileItem | null {
    try {
        const parsed = JSON.parse(text);
        return isShareProfileItem(parsed) ? parsed : null;
    } catch {
        return null;
    }
}

/** Serialize share item to JSON string for clipboard */
export function serializeShareItem(shareItem: IShareProfileItem): string {
    return JSON.stringify(shareItem, null, 2);
}
