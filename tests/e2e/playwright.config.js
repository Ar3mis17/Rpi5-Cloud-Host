import { defineConfig, devices } from '@playwright/test';
import { BASE_URL } from './stack.js';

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
    // Otherwise Chromium cannot save files with names that are not English.
    launchOptions: { env: { ...process.env, LC_ALL: 'C.UTF-8' } },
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
    { name: 'firefox', testIgnore: 'restarts.spec.js', use: { ...devices['Desktop Firefox'] } },
    { name: 'iphone', testIgnore: 'restarts.spec.js', use: { ...devices['iPhone 15'] } },
  ],
});
