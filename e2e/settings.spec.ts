import {
    assertNoEmptyLucideIcons,
    assertNoHorizontalOverflow,
    collectRuntimeErrors,
    expect,
    seedLocale,
    test,
} from './fixtures';

test.describe('Settings page', () => {
    test('renders domain-grouped sections and balanced RWRMI/REXT cards on desktop', async ({
        page,
    }) => {
        const runtime = collectRuntimeErrors(page);
        await seedLocale(page, 'en');
        await page.goto('/settings');

        await expect(page.locator('app-settings-mod-archive')).toBeVisible();
        await expect(page.locator('app-settings-rext')).toBeVisible();
        await expect(page.locator('app-settings-workshop')).toBeVisible();
        await expect(
            page.locator('app-settings-directories app-settings-game-log'),
        ).toBeVisible();

        const headings = await page
            .locator('app-settings section.panel h2')
            .allTextContents();
        const normalized = headings.map((h) => h.trim());
        expect(normalized).toContain('RWRMI Mod Archive');
        expect(normalized).toContain('REXT Plugins');
        expect(normalized).toContain('Steam Workshop');
        expect(normalized).toContain('Data Scan Directories');

        // At 1280px wide (>= 1121px breakpoint), RWRMI & REXT render in 2 columns.
        const cols = await page
            .locator('app-settings-mod-archive')
            .evaluate(
                (el) =>
                    getComputedStyle(
                        el.parentElement!,
                    ).gridTemplateColumns.split(' ').length,
            );
        expect(cols).toBe(2);

        // When OFF, shows subtle disabled hint instead of empty space.
        await expect(page.locator('app-settings-mod-archive')).toContainText(
            'Turn on "Archive on install"',
        );

        // Toggle ON without directory -> Incomplete badge + warning + ghost Unset button.
        await page
            .locator('app-settings-mod-archive input[type="checkbox"]')
            .click();
        await expect(
            page.locator('app-settings-mod-archive .tag-warn'),
        ).toHaveText('Incomplete');
        await expect(
            page.locator('app-settings-mod-archive .alert-warn'),
        ).toBeVisible();
        await expect(
            page.locator('app-settings-mod-archive button.btn-ghost'),
        ).toContainText('Unset');
        await expect(
            page.locator('app-settings-mod-archive a[href="/mods/assets"]'),
        ).toBeVisible();

        await assertNoEmptyLucideIcons(page);
        await assertNoHorizontalOverflow(page);
        runtime.assertClean();
    });

    test('syncs html lang to zh-CN and keeps CJK sans/mono fallbacks', async ({
        page,
    }) => {
        const runtime = collectRuntimeErrors(page);
        await seedLocale(page, 'zh');
        await page.goto('/settings');

        await expect(page.locator('app-settings-mod-archive')).toContainText(
            'RWRMI 模组归档',
        );
        await expect(page.locator('app-settings-rext')).toContainText(
            'REXT 插件管理',
        );
        await expect(page.locator('html')).toHaveAttribute('lang', 'zh-CN');

        const fonts = await page.evaluate(() => ({
            body: getComputedStyle(document.body).fontFamily,
            mono: getComputedStyle(
                document.querySelector('app-settings-workshop .tag-mono')!,
            ).fontFamily,
        }));
        expect(fonts.body).toMatch(/Microsoft YaHei|PingFang SC|Noto Sans SC/);
        expect(fonts.mono).toMatch(/Microsoft YaHei|PingFang SC|Noto Sans SC/);

        // Switching to English updates html[lang] live.
        await page.locator('#settings-language-select').selectOption('en');
        await expect(page.locator('html')).toHaveAttribute('lang', 'en');
        await expect(page.locator('app-settings-mod-archive')).toContainText(
            'RWRMI Mod Archive',
        );

        await assertNoEmptyLucideIcons(page);
        runtime.assertClean();
    });

    test('stacks cleanly at 800x600 minimum baseline without horizontal overflow', async ({
        page,
    }) => {
        const runtime = collectRuntimeErrors(page);
        await seedLocale(page, 'zh');
        await page.setViewportSize({ width: 800, height: 600 });
        await page.goto('/settings');

        await expect(page.locator('app-settings-mod-archive')).toBeVisible();
        const cols = await page
            .locator('app-settings-mod-archive')
            .evaluate(
                (el) =>
                    getComputedStyle(
                        el.parentElement!,
                    ).gridTemplateColumns.split(' ').length,
            );
        expect(cols).toBe(1);

        await assertNoEmptyLucideIcons(page);
        await assertNoHorizontalOverflow(page);
        runtime.assertClean();
    });
});
