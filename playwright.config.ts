import crypto from 'node:crypto';
import os from 'node:os';
import path from 'node:path';
import { defineConfig } from '@playwright/test';

const port = Number(process.env.PW_PORT || 4173);
const baseURL = `http://127.0.0.1:${port}`;
const checkoutHash = crypto
    .createHash('sha1')
    .update(process.cwd())
    .digest('hex')
    .slice(0, 8);
// On Windows, reuse pre-installed Edge so E2E runs without downloading Chromium.
// Set PW_CHANNEL= to use Playwright's bundled Chromium (e.g. in Linux CI).
const channel =
    process.env.PW_CHANNEL !== undefined
        ? process.env.PW_CHANNEL || undefined
        : process.platform === 'win32'
          ? 'msedge'
          : undefined;

export default defineConfig({
    testDir: './e2e',
    outputDir: path.join(
        os.tmpdir(),
        `rwr-toolbox-pw-results-${checkoutHash}-${port}-${process.pid}`,
    ),
    fullyParallel: true,
    forbidOnly: !!process.env.CI,
    retries: process.env.CI ? 1 : 0,
    reporter: [['list']],
    timeout: 30_000,
    expect: {
        timeout: 8_000,
    },
    use: {
        baseURL,
        channel,
        viewport: { width: 1280, height: 800 },
        trace: 'retain-on-failure',
    },
    webServer: {
        command: 'node e2e/static-server.mjs',
        url: baseURL,
        reuseExistingServer: false,
        timeout: 15_000,
    },
});
