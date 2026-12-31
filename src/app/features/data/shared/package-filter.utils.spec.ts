import { describe, expect, it } from 'vitest';
import {
    buildPackageOptions,
    extractWorkshopItemId,
    getPackageKey,
    getPackageScopedEntityKey,
    normalizePathKey,
} from './package-filter.utils';

describe('package-filter.utils', () => {
    it('normalizes slashes, trailing separators, and Windows casing', () => {
        expect(normalizePathKey('F:\\SteamLibrary\\steamapps\\common\\RWR\\')).toBe(
            'f:/steamlibrary/steamapps/common/rwr',
        );
        expect(
            getPackageKey(
                'F:\\SteamLibrary\\steamapps\\common\\RWR\\',
                'vanilla',
            ),
        ).toBe(
            getPackageKey(
                'f:/SteamLibrary/steamapps/common/RWR',
                'vanilla',
            ),
        );
        expect(normalizePathKey('/home/user/Mods/')).toBe('/home/user/Mods');
        expect(normalizePathKey('/home/user/mods/')).toBe('/home/user/mods');
        expect(normalizePathKey('/home/user/Mods')).not.toBe(
            normalizePathKey('/home/user/mods'),
        );
    });

    it('extracts Steam Workshop item IDs from Windows and POSIX paths', () => {
        expect(
            extractWorkshopItemId(
                'F:\\SteamLibrary\\steamapps\\workshop\\content\\270150\\2513537759',
            ),
        ).toBe('2513537759');
        expect(
            extractWorkshopItemId(
                '/home/user/.steam/steam/steamapps/workshop/content/270150/677995637/',
            ),
        ).toBe('677995637');
        expect(
            extractWorkshopItemId('F:/SteamLibrary/steamapps/common/RWR'),
        ).toBeNull();
    });

    it('keeps identical weapon keys distinct across different packages and Workshop items', () => {
        const vanilla = {
            id: '1',
            key: 'ak47',
            packageName: 'vanilla',
            sourceDirectory: 'F:/SteamLibrary/steamapps/common/RWR',
        };
        const ws1 = {
            id: '2',
            key: 'ak47',
            packageName: 'Running_with_the_Dead',
            sourceDirectory:
                'F:/SteamLibrary/steamapps/workshop/content/270150/2472983611',
        };
        const ws2 = {
            id: '3',
            key: 'ak47',
            packageName: 'Running_with_the_Dead',
            sourceDirectory:
                'F:/SteamLibrary/steamapps/workshop/content/270150/677995637',
        };

        const keys = new Set([
            getPackageScopedEntityKey(vanilla),
            getPackageScopedEntityKey(ws1),
            getPackageScopedEntityKey(ws2),
        ]);
        expect(keys.size).toBe(3);
    });

    it('groups duplicate package folder names separately and sorts base game first', () => {
        const gameDir = 'F:\\SteamLibrary\\steamapps\\common\\RWR\\';
        const records = [
            {
                id: 'a',
                key: 'ak47',
                packageName: 'Running_with_the_Dead',
                sourceDirectory:
                    'F:/SteamLibrary/steamapps/workshop/content/270150/677995637',
            },
            {
                id: 'b',
                key: 'm16',
                packageName: 'vanilla',
                sourceDirectory: 'F:/SteamLibrary/steamapps/common/RWR',
            },
            {
                id: 'c',
                key: 'ak47',
                packageName: 'vanilla',
                sourceDirectory: 'F:/SteamLibrary/steamapps/common/RWR',
            },
            {
                id: 'd',
                key: 'ak47',
                packageName: 'Running_with_the_Dead',
                sourceDirectory:
                    'F:/SteamLibrary/steamapps/workshop/content/270150/2472983611',
            },
        ];

        const opts = buildPackageOptions(records, gameDir);
        expect(opts.length).toBe(3);
        expect(opts[0]).toMatchObject({
            packageName: 'vanilla',
            isBaseGame: true,
            isWorkshop: false,
            count: 2,
        });
        expect(opts[1]).toMatchObject({
            packageName: 'Running_with_the_Dead',
            isWorkshop: true,
            workshopItemId: '2472983611',
            sourceLabel: '#2472983611',
            count: 1,
        });
        expect(opts[2]).toMatchObject({
            packageName: 'Running_with_the_Dead',
            isWorkshop: true,
            workshopItemId: '677995637',
            sourceLabel: '#677995637',
            count: 1,
        });
    });
});
