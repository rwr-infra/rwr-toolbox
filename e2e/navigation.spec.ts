import {
    assertNoDocumentVerticalOverflow,
    assertNoEmptyLucideIcons,
    assertNoHorizontalOverflow,
    collectRuntimeErrors,
    expect,
    seedLocale,
    test,
} from './fixtures';

const topLevelRoutes = [
    '/dashboard',
    '/servers',
    '/players',
    '/hotkeys',
    '/saves',
    '/data',
    '/about',
];

const nestedModRoutes = [
    { path: '/mods/install', selector: 'app-install', viaInstallTab: false },
    { path: '/mods/bundle', selector: 'app-bundle', viaInstallTab: true },
    { path: '/mods/assets', selector: 'app-assets', viaInstallTab: true },
    { path: '/mods/rext', selector: 'app-rext', viaInstallTab: false },
];

test.describe('Core navigation smoke', () => {
    for (const route of topLevelRoutes) {
        test(`${route} renders page header and icons cleanly at 800x600`, async ({
            page,
        }) => {
            const runtime = collectRuntimeErrors(page);
            await seedLocale(page, 'en');
            await page.setViewportSize({ width: 800, height: 600 });
            await page.goto(route);

            await expect(page).toHaveURL(new RegExp(`${route}$`));
            await expect(page.locator('app-page-header h1')).toBeVisible();
            if (route === '/dashboard') {
                await expect(page.locator('app-dashboard')).toBeVisible();
                await expect(page.locator('app-page-header h1')).toContainText(
                    'Dashboard',
                );
            } else if (route === '/data') {
                await expect(page.locator('app-local')).toBeVisible();
            } else if (route === '/servers') {
                await expect(page.locator('app-servers')).toContainText(
                    'E2E Test Server',
                );
            } else if (route === '/players') {
                await expect(page.locator('app-players')).toContainText(
                    'E2E_Player',
                );
                await expect(page.locator('app-players')).toContainText('5.00');
            } else if (route === '/about') {
                await expect(page.locator('app-about')).toContainText(
                    'E2E Fixture',
                );
            } else if (route === '/saves') {
                await page.locator('tbody tr').first().click();
                await expect(
                    page.locator(
                        'app-label-value[labelKey="saves.detail.datetime"]',
                    ),
                ).toContainText('12/26/2026, 17:14:59');
                await expect(
                    page.locator('aside[role="dialog"]'),
                ).toBeVisible();
                await expect(
                    page.locator(
                        'app-label-value[labelKey="saves.detail.datetime"] span[title]',
                    ),
                ).toHaveAttribute('title', 'Sat Dec 26 17:14:59 2026');
                await assertNoHorizontalOverflow(page);
                await page.keyboard.press('Escape');
                await expect(page.locator('aside[role="dialog"]')).toBeHidden();
            }
            await assertNoEmptyLucideIcons(page);
            await assertNoHorizontalOverflow(page);
            runtime.assertClean();
        });
    }

    for (const modRoute of nestedModRoutes) {
        test(`${modRoute.path} renders page header and icons cleanly at 800x600`, async ({
            page,
        }) => {
            const runtime = collectRuntimeErrors(page);
            await seedLocale(page, 'en');
            await page.setViewportSize({ width: 800, height: 600 });
            await page.goto('/dashboard');

            if (modRoute.viaInstallTab) {
                await page.locator('aside a[href="/mods/install"]').click();
                await expect(page).toHaveURL(/\/mods\/install$/);
                await page
                    .locator(`app-mods-layout a[href="${modRoute.path}"]`)
                    .click();
            } else {
                await page.locator(`aside a[href="${modRoute.path}"]`).click();
            }

            await expect(page).toHaveURL(new RegExp(`${modRoute.path}$`));
            await expect(page.locator(modRoute.selector)).toBeVisible();
            await expect(page.locator('app-page-header h1')).toBeVisible();
            await assertNoEmptyLucideIcons(page);
            await assertNoHorizontalOverflow(page);
            runtime.assertClean();
        });
    }

    test.describe('configured /mods/rext', () => {
        const packagePath =
            'F:\\SteamLibrary\\steamapps\\workshop\\content\\270150\\3865621283\\CapturePanel-0.1.0.rextpkg';

        test.use({
            tauriMockOptions: {
                storeOverrides: {
                    app_settings: {
                        language: 'en',
                        theme: 'dark',
                        gameInstallDirectory:
                            'F:\\SteamLibrary\\steamapps\\common\\RunningWithRifles',
                        workshopScanEnabled: true,
                        disabledWorkshopItems: [],
                        scanDirectories: [],
                        apiEndpoint: 'http://rwr.runningwithrifles.com',
                        pingTimeout: 5000,
                        steamLaunchBoolParams: [],
                        steamLaunchKeyValueParams: [],
                        steamLaunchCustomTokens: [],
                        rextBackupLimit: 10,
                        rextWorkshopDirectories: [],
                        favorites: [],
                        serverColumnVisibility: [],
                        playerColumnVisibility: [],
                    },
                },
                commandOverrides: {
                    validate_game_install_directory: {
                        valid: true,
                        errorCode: null,
                        message: '',
                        packageCount: 1,
                    },
                    rext_scan: {
                        core: {
                            status: 'active',
                            name: 'RExtCore',
                            version: '2.1.0',
                            rextcoreCompatVersion: '1.1.0',
                            brokenReasons: [],
                            description: { en: 'Core runtime for REXT.' },
                        },
                        plugins: [],
                        enabled: [],
                        available: [
                            {
                                name: 'CapturePanel',
                                version: '0.1.0',
                                kind: 'plugin',
                                rextcoreCompatVersion: '1.1.0',
                                path: packagePath,
                                entryDll: 'CapturePanel.dll',
                                description: {
                                    en: 'Read-only capture-point overlay panel.',
                                },
                                modifiedMs: 1,
                                compatible: true,
                                needsUpdate: false,
                                workshopItemId: '3865621283',
                                dependencies: [],
                            },
                        ],
                        incompatible: [],
                        warnings: [],
                    },
                },
            },
        });

        test('renders package rows, filename, and keyboard-operable copy-path control at 800x600', async ({
            page,
        }) => {
            const runtime = collectRuntimeErrors(page);
            await seedLocale(page, 'en');
            await page.setViewportSize({ width: 800, height: 600 });
            await page.goto('/dashboard');
            await page.locator('aside a[href="/mods/rext"]').click();

            await expect(page).toHaveURL(/\/mods\/rext$/);
            const panel = page.locator('app-rext-available-panel');
            await expect(panel).toContainText('CapturePanel');
            await expect(panel).toContainText('#3865621283');
            await expect(panel).toContainText('CapturePanel-0.1.0.rextpkg');
            await expect(panel).toContainText(
                'Read-only capture-point overlay panel.',
            );

            // Walk sequential keyboard focus from checkbox -> Copy Path -> Enter.
            const checkbox = panel.locator('input[aria-label="CapturePanel"]');
            const copyBtn = panel.getByRole('button', {
                name: 'Copy full path for CapturePanel',
            });
            await checkbox.focus();
            await page.keyboard.press('Tab');
            await expect(copyBtn).toBeFocused();
            await page.keyboard.press('Enter');

            await expect
                .poll(() =>
                    page.evaluate(
                        () =>
                            (
                                window as unknown as {
                                    __e2eClipboardWrites: string[];
                                }
                            ).__e2eClipboardWrites,
                    ),
                )
                .toEqual([packagePath]);
            await expect(panel.locator('[role="status"]')).toContainText(
                'Path copied',
            );

            await assertNoEmptyLucideIcons(page);
            await assertNoHorizontalOverflow(page);
            await assertNoDocumentVerticalOverflow(page);
            runtime.assertClean();
        });
    });

    test.describe('long /mods/rext list outer scroll regression', () => {
        test.use({
            tauriMockOptions: {
                storeOverrides: {
                    app_settings: {
                        language: 'en',
                        theme: 'light',
                        gameInstallDirectory:
                            'F:\\SteamLibrary\\steamapps\\common\\RunningWithRifles',
                        workshopScanEnabled: true,
                        disabledWorkshopItems: [],
                        scanDirectories: [],
                        apiEndpoint: 'http://rwr.runningwithrifles.com',
                        pingTimeout: 5000,
                        steamLaunchBoolParams: [],
                        steamLaunchKeyValueParams: [],
                        steamLaunchCustomTokens: [],
                        rextBackupLimit: 10,
                        rextWorkshopDirectories: [],
                        favorites: [],
                        serverColumnVisibility: [],
                        playerColumnVisibility: [],
                    },
                },
                commandOverrides: {
                    validate_game_install_directory: {
                        valid: true,
                        errorCode: null,
                        message: '',
                        packageCount: 1,
                    },
                    rext_scan: {
                        core: {
                            status: 'active',
                            name: 'RExtCore',
                            version: '2.2.0',
                            rextcoreCompatVersion: '1.1.0',
                            brokenReasons: [],
                            description: {
                                en: 'Core module of the RExt plugin ecosystem. It validates the game environment, provides shared interfaces, and loads enabled sub-plugins.',
                            },
                        },
                        plugins: Array.from({ length: 8 }, (_, i) => ({
                            name: `Plugin${i + 1}`,
                            version: '1.1.2',
                            status: i < 5 ? 'enabled' : 'installed',
                            order: i < 5 ? i + 1 : null,
                            description: {
                                en: 'Adds enhanced interfaces and utilities such as advanced inventory, chat logging, quick reconnect, battle clock, and player management tools.',
                            },
                            brokenReasons: [],
                        })),
                        enabled: [
                            'Plugin1',
                            'Plugin2',
                            'Plugin3',
                            'Plugin4',
                            'Plugin5',
                        ],
                        available: Array.from({ length: 4 }, (_, i) => ({
                            name: i === 0 ? 'Plugin1' : `Avail${i + 1}`,
                            version: i === 0 ? '2.0.0' : '1.0.0',
                            kind: 'plugin',
                            rextcoreCompatVersion: '1.1.0',
                            path: `F:\\SteamLibrary\\steamapps\\workshop\\content\\270150\\386562128${i}\\${i === 0 ? 'Plugin1-2.0.0' : `Avail${i + 1}-1.0.0`}.rextpkg`,
                            entryDll: `${i === 0 ? 'Plugin1' : `Avail${i + 1}`}.dll`,
                            description: {
                                en: 'Live capture-point panel with 360 degree bearing arrows, contested-base alerts, auto scaling, and 8-way anchor.',
                            },
                            modifiedMs: 1,
                            compatible: true,
                            needsUpdate: i === 0,
                            workshopItemId: `386562128${i}`,
                            dependencies: [],
                        })),
                        incompatible: [],
                        warnings: [],
                    },
                },
            },
        });

        test('keeps sr-only live region contained with no outer vertical scrollbar or blank footer gap', async ({
            page,
        }) => {
            const runtime = collectRuntimeErrors(page);
            await seedLocale(page, 'en');
            await page.emulateMedia({ reducedMotion: 'reduce' });
            await page.setViewportSize({ width: 1045, height: 540 });
            await page.goto('/dashboard');
            await page.locator('aside summary').first().click();
            await page.locator('aside a[href="/mods/rext"]').click();

            const panel = page.locator('app-rext-available-panel');
            await expect(panel).toContainText('Avail4');

            // Live region must stay anchored inside its panel, never escaping to BODY.
            const srContained = await page.evaluate(() => {
                const sr = document.querySelector(
                    'app-rext-available-panel p.sr-only',
                );
                return (
                    sr instanceof HTMLElement &&
                    sr.offsetParent instanceof HTMLElement &&
                    sr.offsetParent.closest('app-rext-available-panel') !== null
                );
            });
            expect(srContained).toBe(true);

            // Exercise the real onJumpToAvailable() scrollIntoView() path.
            const jumpBtn = page.getByRole('button', {
                name: 'Jump to packages',
            });
            await expect(jumpBtn).toBeVisible();
            await jumpBtn.click();
            await expect
                .poll(() =>
                    page.evaluate(
                        () =>
                            document.querySelector('[data-main-scroll]')
                                ?.scrollTop ?? 0,
                    ),
                )
                .toBeGreaterThan(0);

            // Attempt to scroll the outer document and verify shell/main/footer stay pinned.
            await page.evaluate(() => window.scrollTo(0, 9999));
            await assertNoDocumentVerticalOverflow(page);
            await assertNoHorizontalOverflow(page);
            runtime.assertClean();
        });
    });

    test('settings <-> mods/assets onboarding round-trip explicitly names RWRMI', async ({
        page,
    }) => {
        const runtime = collectRuntimeErrors(page);
        await seedLocale(page, 'en');
        await page.setViewportSize({ width: 800, height: 600 });

        // App uses <base href="./"> for Tauri asset resolution, so nested routes
        // like /mods/assets are navigated via the Angular router from a top-level entry.
        await page.goto('/settings');
        await page
            .locator('app-settings-mod-archive a[href="/mods/assets"]')
            .click();

        await expect(page).toHaveURL(/\/mods\/assets$/);
        await expect(page.locator('app-page-header h1')).toBeVisible();
        await expect(page.locator('app-empty-state')).toContainText(
            'RWRMI Mod Archive Not Enabled',
        );
        await assertNoEmptyLucideIcons(page);
        await assertNoHorizontalOverflow(page);

        await page
            .locator('app-empty-state button[routerLink="/settings"]')
            .click();
        await expect(page).toHaveURL(/\/settings$/);
        await expect(page.locator('app-settings-mod-archive')).toBeVisible();
        runtime.assertClean();
    });

    test('keeps the highlighted command palette item inside the scroll viewport on arrow navigation', async ({
        page,
    }) => {
        const runtime = collectRuntimeErrors(page);
        await seedLocale(page, 'en');
        await page.setViewportSize({ width: 800, height: 600 });
        await page.goto('/dashboard');
        await expect(page.locator('app-dashboard')).toBeVisible();

        await page.keyboard.press('Control+k');
        const input = page.locator('#app-palette-input');
        const list = page.locator('#app-palette-list');
        await expect(input).toBeFocused();
        await expect(list).toBeVisible();

        const itemCount = await list.locator('button').count();
        expect(itemCount).toBeGreaterThan(1);
        expect(
            await list.evaluate((el) => el.scrollHeight > el.clientHeight),
        ).toBe(true);

        const assertActiveVisible = async (expectedIndex: number) => {
            let lastScrollTop = 0;
            await expect
                .poll(async () => {
                    const state = await list.evaluate((el) => {
                        const buttons = Array.from(
                            el.querySelectorAll('button'),
                        );
                        const activeIndex = buttons.findIndex((b) =>
                            b.classList.contains('palette-item-active'),
                        );
                        if (activeIndex < 0) return null;
                        const lr = el.getBoundingClientRect();
                        const ar =
                            buttons[activeIndex].getBoundingClientRect();
                        return {
                            activeIndex,
                            topOk: ar.top >= lr.top - 1,
                            bottomOk: ar.bottom <= lr.bottom + 1,
                            scrollTop: el.scrollTop,
                        };
                    });
                    if (!state) return null;
                    lastScrollTop = state.scrollTop;
                    return {
                        activeIndex: state.activeIndex,
                        topOk: state.topOk,
                        bottomOk: state.bottomOk,
                    };
                })
                .toEqual({
                    activeIndex: expectedIndex,
                    topOk: true,
                    bottomOk: true,
                });
            return lastScrollTop;
        };

        // Hover the first item, then wrap upward with a stationary pointer;
        // programmatic scrolling must not hijack keyboard selection.
        await list.locator('button').first().hover();
        await assertActiveVisible(0);
        await input.press('ArrowUp');
        expect(await assertActiveVisible(itemCount - 1)).toBeGreaterThan(0);

        // Wrap back to the first item via ArrowDown.
        await input.press('ArrowDown');
        expect(await assertActiveVisible(0)).toBe(0);

        // Walk down to the last item verifying every index stays visible.
        for (let i = 1; i < itemCount; i++) {
            await input.press('ArrowDown');
            await assertActiveVisible(i);
        }
        expect(await assertActiveVisible(itemCount - 1)).toBeGreaterThan(0);

        // Step up through the entire list verifying every index stays visible.
        for (let i = itemCount - 2; i >= 0; i--) {
            await input.press('ArrowUp');
            await assertActiveVisible(i);
        }
        expect(await assertActiveVisible(0)).toBe(0);

        // Scroll to the bottom, then filter to a known subset and assert reset.
        await input.press('ArrowUp');
        expect(await assertActiveVisible(itemCount - 1)).toBeGreaterThan(0);
        await input.fill('settings');
        await expect
            .poll(() => list.locator('button').count())
            .toBeGreaterThan(0);
        expect(await list.locator('button').count()).toBeLessThan(itemCount);
        expect(await assertActiveVisible(0)).toBe(0);

        // Empty query result -> clear restores full list at top with index 0.
        await input.fill('zzz-no-palette-match');
        await expect(list.locator('button')).toHaveCount(0);
        await input.fill('');
        await expect(list.locator('button')).toHaveCount(itemCount);
        expect(await assertActiveVisible(0)).toBe(0);

        runtime.assertClean();
    });

    for (const theme of ['light', 'dark'] as const) {
        const gameDir = 'F:/Games/RWR';
        const workshopDir =
            'F:/SteamLibrary/steamapps/workshop/content/270150/2472983611';
        const mkWeapon = (
            id: string,
            key: string,
            name: string,
            packageName: string,
            sourceDirectory: string,
        ) => ({
            id,
            key,
            name,
            tag: 'assault',
            magazineSize: 30,
            killProbability: 0.4,
            retriggerTime: 0.1,
            stances: [],
            packageName,
            sourceDirectory,
            filePath: `${sourceDirectory}/media/packages/${packageName}/weapons/${key}.weapon`,
            suppressed: false,
            canRespawnWith: true,
            inStock: true,
        });

        test.describe(`/data package filter (${theme})`, () => {
            test.use({
                tauriMockOptions: {
                    storeOverrides: {
                        app_settings: {
                            apiEndpoint: 'global',
                            gameInstallDirectory: gameDir,
                            gameInstallDirectorySource: 'manual',
                            workshopScanEnabled: true,
                            disabledWorkshopItems: [],
                            rextWorkshopDirectories: [],
                            rextBackupLimit: 20,
                            favorites: [],
                            scanDirectories: [],
                            pingTimeout: 5000,
                            steamLaunchBoolParams: {},
                            steamLaunchKeyValueParams: {},
                            steamLaunchCustomTokens: [],
                            serverColumnVisibility: {},
                            playerColumnVisibility: {},
                        },
                        scan_directories: [gameDir],
                    },
                    commandOverrides: {
                        get_theme_preference: {
                            themeType: theme,
                            autoDetectedTheme: theme,
                        },
                        get_system_theme: {
                            themeType: theme,
                            isAutoDetect: false,
                        },
                        validate_game_install_directory: {
                            valid: true,
                            errorCode: null,
                            details: null,
                            packageCount: 1,
                        },
                        validate_directory: {
                            valid: true,
                            errorCode: null,
                            details: null,
                            packageCount: 1,
                        },
                        discover_workshop_media: [
                            {
                                workshopItemId: '2472983611',
                                rootDir: workshopDir,
                                packageCount: 1,
                                totalWeaponCount: 1,
                                totalItemCount: 0,
                                totalMapCount: 0,
                                totalFileCount: 1,
                                totalSizeBytes: 1024,
                                packages: [
                                    {
                                        packageName: 'ModAlpha',
                                        path: `${workshopDir}/media/packages/ModAlpha`,
                                        weaponCount: 1,
                                        itemCount: 0,
                                        mapCount: 0,
                                        fileCount: 1,
                                        sizeBytes: 1024,
                                        hasConfig: true,
                                    },
                                ],
                            },
                        ],
                        scan_weapons_collect: {
                            weapons: [
                                mkWeapon(
                                    'w-1',
                                    'ak47',
                                    'AK-47',
                                    'vanilla',
                                    gameDir,
                                ),
                                mkWeapon(
                                    'w-2',
                                    'm4a1',
                                    'M4A1 Mod',
                                    'ModAlpha',
                                    workshopDir,
                                ),
                            ],
                            errors: [],
                        },
                        scan_items_collect: { items: [], errors: [] },
                    },
                },
            });

            test('keeps trigger label legible when packages are selected', async ({
                page,
            }) => {
                const runtime = collectRuntimeErrors(page);
                await seedLocale(page, 'en');
                await page.setViewportSize({ width: 1024, height: 768 });
                await page.goto('/dashboard');
                await expect(page.locator('html')).toHaveAttribute(
                    'data-theme',
                    theme,
                );
                await page.locator('aside a[href="/data"]').click();
                await expect(page.locator('app-weapons')).toBeVisible();

                const trigger = page
                    .locator(
                        'app-package-multi-select button[aria-haspopup="listbox"]',
                    )
                    .first();
                await expect(trigger).toBeVisible();

                // Flush two animation frames so newly triggered CSS transitions
                // start, await their completion, then measure settled contrast.
                const measureSettledContrast = () =>
                    trigger.evaluate(async (el) => {
                        await new Promise<void>((r) =>
                            requestAnimationFrame(() =>
                                requestAnimationFrame(() => r()),
                            ),
                        );
                        await Promise.all(
                            el
                                .getAnimations()
                                .map((a) => a.finished.catch(() => undefined)),
                        );
                        const style = getComputedStyle(el);
                        const probe = document.createElement('canvas');
                        probe.width = probe.height = 1;
                        const ctx = probe.getContext('2d')!;
                        const toRgb = (
                            css: string,
                        ): [number, number, number] => {
                            ctx.clearRect(0, 0, 1, 1);
                            ctx.fillStyle = '#000';
                            ctx.fillStyle = css;
                            ctx.fillRect(0, 0, 1, 1);
                            const [r, g, b] = ctx.getImageData(0, 0, 1, 1).data;
                            return [r, g, b];
                        };
                        const lum = ([r, g, b]: [number, number, number]) => {
                            const ch = (v: number) => {
                                const s = v / 255;
                                return s <= 0.03928
                                    ? s / 12.92
                                    : Math.pow((s + 0.055) / 1.055, 2.4);
                            };
                            return (
                                0.2126 * ch(r) +
                                0.7152 * ch(g) +
                                0.0722 * ch(b)
                            );
                        };
                        const l1 = lum(toRgb(style.color));
                        const l2 = lum(toRgb(style.backgroundColor));
                        return (
                            (Math.max(l1, l2) + 0.05) /
                            (Math.min(l1, l2) + 0.05)
                        );
                    });

                await trigger.click();
                await page.getByRole('listbox').getByText('ModAlpha').click();
                await expect(trigger).toContainText('ModAlpha');
                await expect(trigger).toHaveClass(/\bbtn-primary\b/);
                expect(
                    await measureSettledContrast(),
                ).toBeGreaterThanOrEqual(4.5);

                // Clear selection and confirm unselected surface stays legible too.
                await page
                    .getByRole('listbox')
                    .getByRole('button', { name: /clear/i })
                    .click();
                await expect(trigger).toContainText(/all packages/i);
                await expect(trigger).not.toHaveClass(/\bbtn-primary\b/);
                expect(
                    await measureSettledContrast(),
                ).toBeGreaterThanOrEqual(4.5);

                runtime.assertClean();
            });
        });
    }
});
