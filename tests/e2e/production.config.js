import { defineConfig } from '@playwright/test';
import { HOST, PORTS } from './production/installation.js';

/** Tests of what is installed on the Raspberry Pi. See production/installation.js. */
export default defineConfig({
  testDir: 'production',
  globalSetup: './production/setup.js',
  outputDir: 'test-results-production',
  forbidOnly: Boolean(process.env.CI),
  // The tests in a file continue where the one before has ended. The files take turns as well,
  // because of what networkHasSettled() is for.
  fullyParallel: false,
  workers: 1,
  timeout: 180_000,
  expect: { timeout: 15_000 },
  reporter: [['list'], ['html', { open: 'never', outputFolder: 'playwright-report-production' }]],
  use: {
    baseURL: `https://${HOST}`,
    // Caddy signs its certificate itself here. installation.js checks it, the browser does not.
    ignoreHTTPSErrors: true,
    actionTimeout: 15_000,
    launchOptions: {
      args: [
        // The setting above does not apply to sw.js.
        '--ignore-certificate-errors',
        `--host-resolver-rules=${Object.entries(PORTS)
          .map(([port, here]) => `MAP ${HOST}:${port} 127.0.0.1:${here}`)
          .join(', ')}`,
      ],
      env: { ...process.env, LC_ALL: 'C.UTF-8' },
    },
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
});
