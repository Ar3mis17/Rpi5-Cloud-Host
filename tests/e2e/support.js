import { test as base, expect } from '@playwright/test';
import { createHash, randomBytes } from 'node:crypto';
import { readFile } from 'node:fs/promises';

export { expect };
export const PASSWORD = 'correct horse 1 battery';
export const CHUNK = 1024 * 1024;

export const sha256 = (content) => createHash('sha256').update(content).digest('hex');

/** A file with random content, in the form Playwright wants to have it. */
export function file(name, size, mimeType = 'application/octet-stream') {
  return { name, mimeType, buffer: randomBytes(size) };
}

/** What browsers write into the console because of Playwright, or as advice for everybody. */
const NOT_ABOUT_THE_APP = [
  // This is what Firefox calls the code of Playwright. While a test is recorded, it measures
  // pages that are still loading, and Firefox warns about that.
  '{file: "debugger eval code"',
  'Service Worker registration blocked by Playwright',
  // WebKit says what the page cannot do. It does not want to.
  'This document is not cross-origin isolated',
];

/**
 * Somebody with a browser of their own, and what they do in the app. Everything that the
 * browser complains about in its console fails the test, unless the test tolerates it.
 */
export class Visitor {
  #tolerated = [];
  complaints = [];

  constructor(page, name) {
    this.page = page;
    this.name = `${name}-${randomBytes(4).toString('hex')}`;
    this.email = `${this.name}@example.test`;
    page.on('console', (message) => {
      if (NOT_ABOUT_THE_APP.some((text) => message.text().includes(text))) return;
      if (['error', 'warning'].includes(message.type())) this.#complain(message.text());
    });
    page.on('pageerror', (error) => this.#complain(error.message));
  }

  #complain(text) {
    this.complaints.push(text);
  }

  /** The same person in another tab of the same browser. */
  async openTab() {
    const tab = new Visitor(await this.page.context().newPage(), this.name);
    return Object.assign(tab, { name: this.name, email: this.email, complaints: this.complaints });
  }

  /** Chromium reports every answer that is an error, also the ones the app expects. */
  tolerate(...patterns) {
    this.#tolerated.push(...patterns);
  }

  get unexpectedComplaints() {
    return this.complaints.filter((text) => !this.#tolerated.some((known) => known.test(text)));
  }

  // What is on the screen

  button(name) {
    return this.page.getByRole('button', { name, exact: true });
  }

  heading(name) {
    return this.page.getByRole('heading', { name, level: 1, exact: true });
  }

  field(label) {
    return this.page.getByLabel(label, { exact: true });
  }

  /** All rows of the file list, without the headings, which phones do not show. */
  get rows() {
    return this.page.locator('.items tbody').getByRole('row');
  }

  row(name) {
    return this.page.getByRole('row').filter({
      has: this.page.getByRole('cell').getByText(name, { exact: true }),
    });
  }

  get dialog() {
    return this.page.getByRole('dialog');
  }

  get usage() {
    return this.page.locator('.usage');
  }

  // Accounts

  async register() {
    await this.page.goto('/register');
    await this.field('Username').fill(this.name);
    await this.field('Email').fill(this.email);
    await this.field('Password').fill(PASSWORD);
    await this.button('Create account').click();
    await expect(this.heading('My files')).toBeVisible();
    return this;
  }

  /** On the page that is open. */
  async enterCredentials(password = PASSWORD) {
    await this.field('Email').fill(this.email);
    await this.field('Password').fill(password);
    await this.button('Sign in').click();
  }

  async signIn(password = PASSWORD) {
    await this.page.goto('/login');
    await this.enterCredentials(password);
    await expect(this.heading('My files')).toBeVisible();
  }

  async signOut() {
    await this.button('Sign out').click();
    await expect(this.heading('Sign in')).toBeVisible();
  }

  /** What the browser does when the cookie has expired. */
  async loseAccess() {
    const before = (await this.page.context().cookies('http://localhost/api/v1/auth')).length;
    await this.page.context().clearCookies({ name: 'ar3mis_access' });
    expect(await this.page.context().cookies('http://localhost/api/v1/auth')).toHaveLength(
      before - 1,
    );
  }

  // Files

  async goTo(section) {
    await this.page
      .getByRole('navigation', { name: 'Main' })
      .getByRole('link', { name: section })
      .click();
    await expect(this.heading(section)).toBeVisible();
  }

  async createFolder(name) {
    await this.button('New folder').click();
    await this.field('Name').fill(name);
    await this.button('Create folder').click();
    await expect(this.dialog).toBeHidden();
    await expect(this.row(name)).toBeVisible();
  }

  async openFolder(name) {
    await this.page.getByRole('link', { name, exact: true }).click();
    await expect(this.heading(name)).toBeVisible();
  }

  async choose(...files) {
    await this.field('Upload files').setInputFiles(files);
  }

  async upload(...files) {
    await this.choose(...files);
    await expect(this.uploads.getByRole('status')).toHaveText(/^\d+ files? stored on the server$/);
    for (const { name } of files) await expect(this.row(name)).toBeVisible();
  }

  get uploads() {
    return this.page.getByRole('region', { name: 'Uploads' });
  }

  /** Clicks on the button and returns what the browser saves. */
  async download(button) {
    const [download] = await Promise.all([this.page.waitForEvent('download'), button.click()]);
    return { name: download.suggestedFilename(), content: await readFile(await download.path()) };
  }

  /** Calls the API with the session of the browser. */
  async api(method, path, data) {
    const { request } = this.page.context();
    const session = await (await request.get('/api/v1/auth/session')).json();
    const response = await request.fetch(`/api/v1${path}`, {
      method,
      data,
      headers: { 'x-csrf-token': session.csrf_token ?? '' },
    });
    expect(response.ok(), await response.text()).toBe(true);
    return response.status() === 204 ? null : response.json();
  }
}

/**
 * Playwright loses some pages in Firefox and WebKit if they come with this header, and then
 * waits for them forever. The production tests check the header. This cannot be used together
 * with sw.js.
 */
async function withoutOpenerPolicy(context) {
  await context.route(
    (url) => !url.pathname.startsWith('/api/') && !url.pathname.includes('.'),
    async (route) => {
      // Browsers accept a compression that Playwright cannot unpack.
      const request = { ...route.request().headers(), 'accept-encoding': 'identity' };
      const response = await route.fetch({ headers: request });
      const { 'cross-origin-opener-policy': _, ...headers } = response.headers();
      await route.fulfill({ response, headers });
    },
  );
}

export const test = base.extend({
  /** Opens another browser window, with nothing in common with the ones before. */
  visitor: async ({ browser, serviceWorkers }, use) => {
    const visitors = [];
    await use(async (name, options) => {
      const context = await browser.newContext(options);
      const isChromium = browser.browserType().name() === 'chromium';
      if (!isChromium && serviceWorkers === 'block') await withoutOpenerPolicy(context);
      const visitor = new Visitor(await context.newPage(), name);
      visitors.push(visitor);
      return visitor;
    });
    for (const visitor of visitors) {
      expect.soft(visitor.unexpectedComplaints, `console of ${visitor.name}`).toEqual([]);
      await visitor.page.context().close();
    }
  },
});
