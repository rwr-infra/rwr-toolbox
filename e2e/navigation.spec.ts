import {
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
});
