import { defineConfig, devices } from '@playwright/test';
import { BASE_URL } from './stack.js';

// Otherwise Chromium cannot save files with names that are not English.
const env = { ...process.env, LC_ALL: 'C.UTF-8' };

// Outside Chromium, tests cannot interfere with requests while sw.js is running. app.spec.js does
// not do that and runs with it.
const serviceWorkers = 'block';

export default defineConfig({
  testDir: 'specs',
  globalSetup: './setup.js',
  outputDir: 'test-results',
  fullyParallel: true,
  forbidOnly: Boolean(process.env.CI),
  workers: 3,
  timeout: 45_000,
  expect: { timeout: 10_000 },
  reporter: [['list'], ['html', { open: 'never' }]],
  use: {
    baseURL: BASE_URL,
    actionTimeout: 10_000,
    launchOptions: { env },
    screenshot: 'only-on-failure',
    trace: 'retain-on-failure',
  },
  projects: [
    // Stops the servers in between, so nothing else can run at the same time.
    { name: 'restarts', testMatch: 'restarts.spec.js', workers: 1, timeout: 120_000 },
    {
      name: 'desktop',
      testIgnore: 'restarts.spec.js',
      use: { viewport: { width: 1280, height: 800 } },
    },
    { name: 'phone', testIgnore: 'restarts.spec.js', use: { ...devices['Pixel 7'] } },
    // The other two engines. Safari uses WebKit, on iPhones as well.
    {
      name: 'firefox',
      testIgnore: 'restarts.spec.js',
      use: {
        ...devices['Desktop Firefox'],
        serviceWorkers,
        // Firefox suggests addresses that were entered before, in a list below the field. If it
        // opens just before a click, it gets the click instead of the button behind it.
        launchOptions: { env, firefoxUserPrefs: { 'browser.formfill.enable': false } },
      },
    },
    { name: 'iphone', testIgnore: 'restarts.spec.js', use: { ...devices['iPhone 15'], serviceWorkers } },
  ],
});
