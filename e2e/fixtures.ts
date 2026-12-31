import { test as base, expect, type Page } from '@playwright/test';

interface ConsoleCollector {
    assertClean: () => void;
}

/**
 * Install a minimal deterministic `window.__TAURI_INTERNALS__` stub so
 * services invoking Tauri commands/stores don't throw `reading 'invoke'`
 * inside standalone Chromium/Edge E2E runs.
 */
export interface MockTauriOptions {
    storeOverrides?: Record<string, unknown>;
    commandOverrides?: Record<string, unknown>;
}

export async function mockTauriRuntime(
    page: Page,
    options: MockTauriOptions = {},
): Promise<void> {
    await page.addInitScript((opts: MockTauriOptions) => {
        let nextRid = 1;
        const pathToRid = new Map<string, number>();
        const storeData = new Map<number, Record<string, unknown>>();
        const storeOverrides = opts.storeOverrides ?? {};
        const commandOverrides = opts.commandOverrides ?? {};
        const clipboardWrites: string[] = [];
        (
            window as unknown as { __e2eClipboardWrites: string[] }
        ).__e2eClipboardWrites = clipboardWrites;
        let callbackId = 1;
        const callbacks = new Map<number, (event: unknown) => void>();

        const handleInvoke = async (
            cmd: string,
            args: Record<string, unknown> = {},
        ): Promise<unknown> => {
            if (Object.hasOwn(commandOverrides, cmd)) {
                return commandOverrides[cmd];
            }
            switch (cmd) {
                case 'plugin:store|load': {
                    const path = String(args['path'] ?? 'default');
                    let rid = pathToRid.get(path);
                    if (rid === undefined) {
                        rid = nextRid++;
                        pathToRid.set(path, rid);
                        storeData.set(rid, {});
                    }
                    return rid;
                }
                case 'plugin:store|get_store': {
                    const path = String(args['path'] ?? 'default');
                    return pathToRid.get(path) ?? null;
                }
                case 'plugin:store|get': {
                    const rid = Number(args['rid'] ?? 1);
                    const key = String(args['key'] ?? '');
                    if (Object.hasOwn(storeOverrides, key)) {
                        return [storeOverrides[key], true];
                    }
                    const bucket = storeData.get(rid);
                    const has = bucket ? Object.hasOwn(bucket, key) : false;
                    return [has ? bucket![key] : null, has];
                }
                case 'plugin:store|set': {
                    const rid = Number(args['rid'] ?? 1);
                    const key = String(args['key'] ?? '');
                    const bucket = storeData.get(rid) ?? {};
                    bucket[key] = args['value'];
                    storeData.set(rid, bucket);
                    return null;
                }
                case 'plugin:store|save':
                case 'plugin:store|reload':
                case 'plugin:store|clear':
                case 'plugin:store|reset':
                case 'plugin:store|delete':
                case 'plugin:event|unlisten':
                case 'plugin:window|internal_on_mouseup':
                    return null;
                case 'plugin:store|keys': {
                    const rid = Number(args['rid'] ?? 1);
                    return Object.keys(storeData.get(rid) ?? {});
                }
                case 'plugin:store|values': {
                    const rid = Number(args['rid'] ?? 1);
                    return Object.values(storeData.get(rid) ?? {});
                }
                case 'plugin:store|entries': {
                    const rid = Number(args['rid'] ?? 1);
                    return Object.entries(storeData.get(rid) ?? {});
                }
                case 'plugin:store|length': {
                    const rid = Number(args['rid'] ?? 1);
                    return Object.keys(storeData.get(rid) ?? {}).length;
                }
                case 'plugin:store|has': {
                    const rid = Number(args['rid'] ?? 1);
                    const key = String(args['key'] ?? '');
                    return Object.hasOwn(storeData.get(rid) ?? {}, key);
                }
                case 'plugin:window|theme':
                    return 'light';
                case 'plugin:app|version':
                    return '0.8.1';
                case 'plugin:event|listen':
                    return callbackId++;
                case 'plugin:resources|close':
                    return null;
                case 'get_theme_preference':
                case 'set_theme_preference':
                    return null;
                case 'get_system_theme':
                    return { themeType: 'light', isAutoDetect: true };
                case 'get_changelog':
                    return '# Changelog\n\n## [0.8.1] - 2026-12-31\n### Fixed\n\n- **E2E Fixture**: changelog entry\n';
                case 'proxy_fetch': {
                    const url = String(args['url'] ?? '');
                    if (url.includes('view_players')) {
                        return '<table><tr><th>Rank</th><th>Name</th><th>Kills</th><th>Deaths</th><th>Score</th><th>K/D</th><th>Time Played</th><th>Longest Kill Streak</th><th>Targets Destroyed</th><th>Vehicles Destroyed</th><th>Soldiers Healed</th><th>Teamkills</th><th>Distance Moved</th><th>Shots Fired</th><th>Throwables Thrown</th><th>XP</th></tr><tr><td>1</td><td>E2E_Player</td><td>10</td><td>2</td><td>100</td><td>5.00</td><td>1h</td><td>5</td><td>1</td><td>0</td><td>0</td><td>0</td><td>1km</td><td>50</td><td>1</td><td>1200</td></tr></table>';
                    }
                    if (url.includes('get_server_list')) {
                        return '<result><server_list><server><name>E2E Test Server</name><address>127.0.0.1</address><port>1234</port><map_id>media/packages/vanilla/maps/map3</map_id><current_players>4</current_players><max_players>32</max_players><mode>COOP</mode><country>US</country><dedicated>1</dedicated></server></server_list></result>';
                    }
                    throw new Error(
                        `Unexpected proxy_fetch URL in E2E: ${url}`,
                    );
                }
                case 'ping_server':
                    return 42;
                case 'read_local_saves':
                    return {
                        rootPath: 'C:/Saves',
                        exists: true,
                        summary: null,
                        saves: [
                            {
                                folderName: 'E2E_LOCAL1.save',
                                folderPath: 'C:/Saves/E2E_LOCAL1.save',
                                saveType: 'custom',
                                modifiedMs: Date.parse(
                                    'Sat Dec 26 17:14:59 2026',
                                ),
                                totalSizeBytes: 2048,
                                hasSplatMap: false,
                                header: {
                                    version: '1.90',
                                    datetime: 'Sat Dec 26 17:14:59 2026',
                                    factionId: 0,
                                    factionName: 'Greenbelts',
                                    mapPath: 'media/packages/vanilla/maps/map3',
                                    mapName: 'map3',
                                    occupiedBases: 2,
                                    rank: 1.5,
                                    totalPlayingTimeSecs: 0,
                                    maxSoldiers: 250,
                                    localUsername: 'Tester',
                                    localSoldierName: 'Alpha',
                                },
                                person: null,
                                metagame: null,
                                profileUsername: 'Tester',
                                profileStats: {
                                    kills: 12,
                                    deaths: 3,
                                    timePlayedSecs: 3600,
                                    playerKills: 0,
                                    teamkills: 0,
                                    longestKillStreak: 4,
                                    targetsDestroyed: 2,
                                    vehiclesDestroyed: 1,
                                    soldiersHealed: 0,
                                    timesGotHealed: 1,
                                    distanceMoved: 250,
                                    shotsFired: 100,
                                    throwablesThrown: 1,
                                    rankProgression: 1.5,
                                },
                            },
                        ],
                    };
                case 'detect_rwr_install':
                case 'detect_game_install_directories':
                case 'list_mod_archives':
                case 'rwrmi_scan_workshop':
                case 'discover_workshop_media':
                case 'read_extra_scan_directories':
                    return [];
                case 'rext_scan':
                    return {
                        core: null,
                        plugins: [],
                        enabled: [],
                        available: [],
                        incompatible: [],
                        warnings: [],
                    };
                case 'rext_package_preview':
                    return null;
                case 'read_profiles':
                    return JSON.stringify({
                        version: 1,
                        activeProfileId: 'default',
                        profiles: [],
                    });
                case 'trigger_version_check':
                case 'check_for_updates':
                case 'check_version_update':
                    return {
                        currentVersion: '0.8.1',
                        availableVersion: null,
                        isAvailable: false,
                        releaseUrl: null,
                        lastChecked: String(Date.now()),
                        error: null,
                    };
                case 'plugin:clipboard-manager|write_text':
                    clipboardWrites.push(String(args['text'] ?? ''));
                    return null;
                case 'plugin:dialog|open':
                case 'plugin:opener|open_path':
                case 'steam_launch_rwr':
                    return null;
                default:
                    throw new Error(`Unexpected Tauri command in E2E: ${cmd}`);
            }
        };

        (window as unknown as Record<string, unknown>)['isTauri'] = true;
        (window as unknown as Record<string, unknown>)['__TAURI_INTERNALS__'] =
            {
                metadata: {
                    currentWindow: { label: 'main' },
                    currentWebview: { label: 'main', windowLabel: 'main' },
                },
                invoke: handleInvoke,
                transformCallback(callback: (event: unknown) => void) {
                    const id = callbackId++;
                    callbacks.set(id, callback);
                    return id;
                },
                unregisterCallback(id: number) {
                    callbacks.delete(id);
                },
                convertFileSrc(filePath: string) {
                    return filePath;
                },
            };
    }, options);
}

/**
 * Collect fatal runtime errors (`pageerror`, missing Lucide icons, Angular
 * `NG0*` errors, unexpected JS errors).
 */
export function collectRuntimeErrors(page: Page): ConsoleCollector {
    const errors: string[] = [];

    page.on('pageerror', (err) => {
        errors.push(`pageerror: ${err.message}`);
    });
    page.on('console', (msg) => {
        if (msg.type() !== 'error') return;
        const text = msg.text();
        // Allowlist only expected browser-mode favicon/font absences.
        if (/favicon\.ico/i.test(text)) {
            return;
        }
        errors.push(`console.error: ${text}`);
    });

    return {
        assertClean() {
            expect(
                errors,
                `Unexpected runtime errors:\n${errors.join('\n')}`,
            ).toEqual([]);
        },
    };
}

/** Assert every rendered Lucide SVG host has child primitives. */
export async function assertNoEmptyLucideIcons(page: Page): Promise<void> {
    const empty = await page.evaluate(() => {
        const svgs = [
            ...document.querySelectorAll('svg[lucideIcon], svg.lucide'),
        ];
        return svgs
            .filter((svg) => svg.children.length === 0)
            .map((svg) => svg.outerHTML.slice(0, 100));
    });
    expect(empty, `Empty Lucide icons found: ${empty.join(', ')}`).toEqual([]);
}

/** Assert neither the document nor the main scroll container overflows horizontally. */
export async function assertNoHorizontalOverflow(page: Page): Promise<void> {
    const overflow = await page.evaluate(() => {
        const docOverflow =
            document.documentElement.scrollWidth >
            document.documentElement.clientWidth + 1;
        const main = document.querySelector<HTMLElement>('[data-main-scroll]');
        const mainOverflow = main
            ? main.scrollWidth > main.clientWidth + 1
            : false;
        return {
            docOverflow,
            docSw: document.documentElement.scrollWidth,
            docCw: document.documentElement.clientWidth,
            mainOverflow,
            mainSw: main?.scrollWidth ?? 0,
            mainCw: main?.clientWidth ?? 0,
        };
    });
    expect(
        overflow.docOverflow,
        `Document overflow: ${JSON.stringify(overflow)}`,
    ).toBe(false);
    expect(
        overflow.mainOverflow,
        `Main container overflow: ${JSON.stringify(overflow)}`,
    ).toBe(false);
}

/** Assert the outer document never grows taller than the viewport and shell ancestors stay un-scrolled. */
export async function assertNoDocumentVerticalOverflow(
    page: Page,
): Promise<void> {
    const footer = page.locator('app-root main > footer');
    await expect(footer).toBeVisible();
    const overflow = await page.evaluate(() => {
        const footerEl = document.querySelector('app-root main > footer');
        const shellEl = document.querySelector('app-root > div.flex');
        const mainEl = document.querySelector('app-root main');
        return {
            scrollH: document.documentElement.scrollHeight,
            clientH: document.documentElement.clientHeight,
            scrollY: window.scrollY,
            shellScrollTop: shellEl?.scrollTop ?? 0,
            mainScrollTop: mainEl?.scrollTop ?? 0,
            footerBottom: footerEl
                ? Math.round(footerEl.getBoundingClientRect().bottom)
                : null,
            winH: window.innerHeight,
        };
    });
    expect(
        overflow.scrollH <= overflow.clientH + 1,
        `Document vertical overflow: ${JSON.stringify(overflow)}`,
    ).toBe(true);
    expect(overflow.scrollY, 'Outer document must not scroll').toBe(0);
    expect(overflow.shellScrollTop, 'App shell must not scroll').toBe(0);
    expect(overflow.mainScrollTop, 'Main element must not scroll').toBe(0);
    expect(
        overflow.footerBottom,
        'Shell footer must exist',
    ).not.toBeNull();
    expect(
        Math.abs(overflow.footerBottom! - overflow.winH) <= 1,
        `Footer must stay pinned to viewport bottom: ${JSON.stringify(overflow)}`,
    ).toBe(true);
}

/** Seed UI locale before Angular boots. */
export async function seedLocale(
    page: Page,
    locale: 'en' | 'zh',
): Promise<void> {
    await page.addInitScript((value) => {
        localStorage.setItem('locale', value);
    }, locale);
}

export const test = base.extend<{ tauriMockOptions: MockTauriOptions }>({
    tauriMockOptions: [{}, { option: true }],
    page: async ({ page, tauriMockOptions }, use) => {
        await mockTauriRuntime(page, tauriMockOptions);
        await use(page);
    },
});
export { expect };
