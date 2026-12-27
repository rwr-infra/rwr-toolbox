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
    '/saves',
    '/data',
    '/about',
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
});
