import { compose } from '../stack.js';
import { expect, file, test } from '../support.js';

test('the servers answer under one address', async ({ request, visitor }) => {
  for (const path of ['/health', '/api/v1/health']) {
    const health = await request.get(path);
    expect(health.status()).toBe(200);
    expect(await health.json()).toMatchObject({ status: 'healthy', database: 'connected' });
  }
  await compose('exec', '-T', 'api', 'ar3mis-cloud', 'healthcheck');

  // An unknown address of the API is an error, and never a page of the app.
  const unknown = await request.get('/api/v1/nothing');
  expect(unknown.status()).toBe(404);
  expect(unknown.headers()['content-type']).toBe('application/json');
  expect((await request.get('/frontend-0123456789abcdef_bg.wasm')).status()).toBe(404);

  const ada = await visitor('ada');
  const programs = [];
  ada.page.on('request', (request) => {
    if (request.url().endsWith('.wasm')) programs.push(request.url());
  });
  const wasm = ada.page.waitForResponse(/\.wasm$/);
  await ada.page.goto('/not/a/page');
  await expect(ada.heading('Page not found')).toBeVisible();
  expect((await wasm).headers()['content-type']).toBe('application/wasm');
  expect(programs, 'loaded once').toHaveLength(1);
});

test('the page says when the app does not load', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(/./);
  const problems = [
    (route) => route.abort(),
    (route) => route.fulfill({ status: 404, body: 'Not found' }),
    (route) => route.fulfill({ contentType: 'text/html', body: '<!DOCTYPE html><p>Another page' }),
  ];
  for (const problem of problems) {
    await ada.page.route(/\.wasm$/, problem);
    await ada.page.goto('/');
    await expect(ada.page.getByRole('status')).toContainText('The app could not be loaded.');
    await ada.page.unroute(/\.wasm$/);
  }
  await ada.page.getByRole('link', { name: 'Reload the page' }).click();
  await expect(ada.heading('Sign in')).toBeVisible();
});

test('returning to the app shows what has changed on other devices', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  // The page does not take part in this.
  const createElsewhere = (name) => ada.api('POST', '/files/folder', { name, parent_id: null });
  // Pages of a test are always visible, so nobody can return to them.
  const comeBack = () =>
    ada.page.evaluate(() => document.dispatchEvent(new Event('visibilitychange', { bubbles: true })));
  await createElsewhere('From the phone');
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();
  await comeBack();
  await expect(ada.row('From the phone')).toBeVisible();

  // Devices that have just been switched on do not have a connection yet.
  ada.tolerate(/Failed to load resource/);
  const quota = '**/api/v1/files/quota';
  await ada.page.route(quota, (route) => route.abort());
  await createElsewhere('From the tablet');
  await Promise.all([ada.page.waitForEvent('requestfailed'), comeBack()]);
  await ada.page.unroute(quota);
  await expect(ada.row('From the phone')).toBeVisible();
  await expect(ada.row('From the tablet')).toBeVisible();
});

test('folders in folders', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();
  await ada.createFolder('Work');
  await ada.openFolder('Work');
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();
  await ada.createFolder('2026');
  await ada.openFolder('2026');
  await ada.createFolder('December');
  await ada.openFolder('December');

  // The address belongs to the folder, so reloading and the buttons of the browser work.
  await ada.page.reload();
  await expect(ada.heading('December')).toBeVisible();
  await ada.page.goBack();
  await expect(ada.heading('2026')).toBeVisible();
  await expect(ada.row('December')).toBeVisible();
  await ada.page.goForward();
  await expect(ada.heading('December')).toBeVisible();
  const above = ada.page.getByRole('navigation', { name: 'Folders above this one' });
  await expect(above.getByRole('link')).toHaveText(['My files', 'Work', '2026']);
  await above.getByRole('link', { name: 'Work' }).click();
  await expect(ada.heading('Work')).toBeVisible();
  await above.getByRole('link', { name: 'My files' }).click();
  await expect(ada.heading('My files')).toBeVisible();
  // What is inside of a folder does not show up at the top as well.
  await expect(ada.rows).toHaveCount(1);
});

test('names have to be valid and unique', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(/status of 409/);
  await ada.register();
  await ada.createFolder('Photos');
  await ada.button('New folder').click();
  await ada.button('Create folder').click();
  await expect(ada.field('Name')).toHaveAttribute('aria-invalid', 'true');
  await ada.field('Name').fill('a/b');
  await ada.button('Create folder').click();
  await expect(ada.field('Name')).toHaveAttribute('aria-invalid', 'true');
  await ada.field('Name').fill('Photos');
  await ada.button('Create folder').click();
  await expect(ada.dialog).toContainText('There already is an item named "Photos"');
  await ada.field('Name').fill('Photos 2');
  await ada.button('Create folder').click();
  await expect(ada.row('Photos 2')).toBeVisible();
});

test('rename, move, delete, restore and remove', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.createFolder('Archive');
  await ada.upload(file('report.pdf', 300_000), file('notes.txt', 200_000));
  await expect(ada.usage).toContainText('488 KB of');
  await ada.button('Clear finished').click();

  // Only the part before the extension is selected, so typing keeps the type.
  await ada.button('Rename report.pdf').click();
  await expect(ada.field('New name')).toBeFocused();
  await ada.page.keyboard.type('Report 2026');
  await ada.button('Rename').click();
  await expect(ada.row('Report 2026.pdf')).toBeVisible();
  await expect(ada.row('report.pdf')).toBeHidden();

  await ada.button('Move Report 2026.pdf').click();
  await expect(ada.button('It is already here')).toBeVisible();
  await ada.dialog.getByRole('button', { name: 'Archive' }).click();
  await ada.button('Move here').click();
  await expect(ada.row('Report 2026.pdf')).toBeHidden();
  await ada.openFolder('Archive');
  await expect(ada.row('Report 2026.pdf')).toBeVisible();

  // Back to the top.
  await ada.button('Move Report 2026.pdf').click();
  await ada.dialog.getByRole('button', { name: 'Back to My files' }).click();
  await ada.button('Move here').click();
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();
  await ada.goTo('My files');
  await expect(ada.row('Report 2026.pdf')).toBeVisible();

  // A folder cannot be moved into itself, so it is not offered.
  await ada.button('Move Archive').click();
  await expect(ada.dialog).toContainText('No other folders here.');
  await ada.button('Cancel').click();

  await ada.button('Delete notes.txt').click();
  await ada.button('Cancel').click();
  await expect(ada.row('notes.txt')).toBeVisible();
  await ada.button('Delete notes.txt').click();
  await ada.button('Move to trash').click();
  await expect(ada.row('notes.txt')).toBeHidden();
  await ada.page.reload();
  await expect(ada.row('Report 2026.pdf')).toBeVisible();
  await expect(ada.row('notes.txt')).toBeHidden();
  await expect(ada.usage).toContainText('488 KB of');
  await expect(ada.usage).toContainText('195 KB of it in the trash');

  await ada.goTo('Trash');
  await ada.button('Restore notes.txt').click();
  await expect(ada.page.getByText('The trash is empty')).toBeVisible();
  await ada.goTo('My files');
  await expect(ada.row('notes.txt')).toBeVisible();

  await ada.button('Delete notes.txt').click();
  await ada.button('Move to trash').click();
  await ada.goTo('Trash');
  await ada.button('Delete notes.txt for good').click();
  await ada.button('Delete for good').click();
  await expect(ada.page.getByText('The trash is empty')).toBeVisible();
  await expect(ada.usage).toContainText('293 KB of');
  await ada.page.reload();
  await expect(ada.usage).toContainText('293 KB of');
  await expect(ada.usage).not.toContainText('in the trash');
});

test('a deleted folder comes back with everything inside', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.createFolder('Trip');
  await ada.openFolder('Trip');
  await ada.upload(file('ticket.pdf', 1000));
  await ada.createFolder('Photos');
  await ada.goTo('My files');
  await ada.button('Delete Trip').click();
  await ada.button('Move to trash').click();
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();

  await ada.goTo('Trash');
  await expect(ada.page.locator('.trashed')).toHaveCount(1);
  await expect(ada.page.locator('.trashed')).toContainText('Folder with 2 items');
  await ada.button('Restore Trip').click();
  await ada.goTo('My files');
  await ada.openFolder('Trip');
  await expect(ada.row('ticket.pdf')).toBeVisible();
  await expect(ada.row('Photos')).toBeVisible();

  await ada.goTo('My files');
  await ada.button('Delete Trip').click();
  await ada.button('Move to trash').click();
  await ada.goTo('Trash');
  await ada.button('Empty trash').click();
  await ada.dialog.getByRole('button', { name: 'Empty trash' }).click();
  await expect(ada.page.getByText('The trash is empty')).toBeVisible();
  await expect(ada.usage).toContainText('0 bytes of');
});

test('long lists have pages', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  for (let number = 1; number <= 52; number += 1) {
    await ada.api('POST', '/files/folder', { name: `Folder ${number}`, parent_id: null });
  }
  await ada.page.reload();
  const pages = ada.page.getByRole('navigation', { name: 'Pages' });
  await expect(pages).toContainText('Page 1 of 2 · 52 items');
  await expect(ada.rows).toHaveCount(50);
  await expect(ada.row('Folder 1')).toBeVisible();
  await pages.getByRole('link', { name: 'Next' }).click();
  await expect(pages).toContainText('Page 2 of 2');
  await expect(ada.rows).toHaveCount(2);
  await ada.page.reload();
  await expect(pages).toContainText('Page 2 of 2');

  // The last page disappears together with its last item.
  for (const name of await ada.rows.getByRole('link').allInnerTexts()) {
    await ada.button(`Delete ${name}`).click();
    await ada.button('Move to trash').click();
    await expect(ada.row(name)).toBeHidden();
  }
  await expect(ada.rows).toHaveCount(50);
});

test('the keyboard is enough', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const { keyboard } = ada.page;
  await ada.button('New folder').focus();
  await keyboard.press('Enter');
  await expect(ada.field('Name')).toBeFocused();

  // The focus stays in the dialog and returns to where it came from.
  for (let step = 0; step < 6; step += 1) {
    await keyboard.press('Tab');
    const inDialog = await ada.page.evaluate(
      () => document.activeElement === document.body || !!document.activeElement.closest('dialog'),
    );
    expect(inDialog).toBe(true);
  }
  await keyboard.press('Escape');
  await expect(ada.dialog).toBeHidden();
  await expect(ada.button('New folder')).toBeFocused();

  await keyboard.press('Enter');
  await expect(ada.field('Name')).toBeFocused();
  await keyboard.type('From the keyboard');
  await keyboard.press('Enter');
  await expect(ada.row('From the keyboard')).toBeVisible();
  await expect(ada.button('New folder')).toBeFocused();
});

test('a button always belongs to the same file', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.upload(file('m.txt', 10));
  await ada.button('Delete m.txt').focus();
  // An upload that finishes puts another file above it, and then even more appears there.
  await ada.upload(file('a.txt', 10));
  await expect(ada.button('Delete m.txt')).toBeFocused();
  for (const name of ['One', 'Two']) await ada.api('POST', '/files/folder', { name });
  await ada.upload(file('b.txt', 10));
  await expect(ada.rows).toHaveCount(5);
  await expect(ada.button('Delete m.txt')).toBeFocused();

  const { keyboard } = ada.page;
  await ada.button('Rename m.txt').focus();
  await keyboard.press('Enter');
  await expect(ada.field('New name')).toBeFocused();
  await ada.field('New name').fill('n.txt');
  await keyboard.press('Enter');
  await expect(ada.row('n.txt')).toBeVisible();
  await expect(ada.button('Rename n.txt')).toBeFocused();
});

test('a button keeps the focus while its row moves, however slow the browser is', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.upload(file('m.txt', 10));
  // A busy computer shows the page less often.
  await ada.page.evaluate(() => {
    const waiting = [];
    window.requestAnimationFrame = (react) => waiting.push(react);
    window.showPage = () => waiting.splice(0).forEach((react) => react(performance.now()));
  });
  // Until it does so again, the list changes twice, and the user goes on in between.
  await ada.heading('My files').focus();
  await ada.upload(file('a.txt', 10));
  await ada.button('Delete m.txt').focus();
  for (const name of ['One', 'Two']) await ada.api('POST', '/files/folder', { name });
  await ada.upload(file('b.txt', 10));
  await expect(ada.rows).toHaveCount(5);
  await ada.page.evaluate(() => window.showPage());
  await expect(ada.button('Delete m.txt')).toBeFocused();
});

test('long names do not break the page', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const name = `${'A very long name for the scan of an electricity bill '.repeat(4)}.pdf`;
  await ada.upload(file(name, 10), file(`${'w'.repeat(200)}.txt`, 10));
  for (const section of ['My files', 'Shared', 'Trash', 'Settings']) {
    await ada.goTo(section);
    await expectNoSidewaysScrolling(ada.page);
  }
  await ada.goTo('My files');
  for (const action of ['Share', 'Rename', 'Move', 'Delete']) {
    await ada.button(`${action} ${name}`).click();
    await expect(ada.dialog).toBeInViewport();
    await expectNoSidewaysScrolling(ada.page);
    await ada.page.keyboard.press('Escape');
    await expect(ada.dialog).toBeHidden();
  }
});

async function expectNoSidewaysScrolling(page) {
  const excess = await page.evaluate(() => {
    const { scrollWidth, clientWidth } = document.documentElement;
    return scrollWidth - clientWidth;
  });
  expect(excess).toBe(0);
}

test('files of others do not exist', async ({ visitor }) => {
  const ada = await visitor('ada');
  const grace = await visitor('grace');
  await ada.register();
  await grace.register();
  const folder = await ada.api('POST', '/files/folder', { name: 'Private', parent_id: null });
  await grace.page.goto(`/dashboard/folder/${folder.id}`);
  grace.tolerate(/status of 404/);
  await expect(grace.page.getByRole('alert')).toContainText('This folder does not exist');
  await expect(grace.button('Upload files')).toBeHidden();
  await grace.goTo('My files');
  await expect(grace.page.getByText('Nothing here yet')).toBeVisible();
});
