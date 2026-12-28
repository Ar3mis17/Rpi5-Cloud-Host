import { sql } from '../stack.js';
import { expect, file, sha256, test } from '../support.js';

/** Uploads a file and opens the dialog for sharing it. */
async function prepare(owner, content) {
  await owner.register();
  await owner.upload(content);
  await owner.button(`Share ${content.name}`).click();
  await expect(owner.dialog).toContainText('Only you.');
}

async function createdLink(owner) {
  await owner.button('Share').click();
  await expect(owner.dialog).toContainText('Shared. Send this link:');
  return owner.dialog.getByRole('status').getByLabel('Share link').inputValue();
}

test('with one person', async ({ visitor }) => {
  const [ada, grace, eve] = [await visitor('ada'), await visitor('grace'), await visitor('eve')];
  await grace.register();
  await eve.register();
  const plan = file('plan.pdf', 4321);
  await prepare(ada, plan);

  ada.tolerate(/status of 422/);
  await ada.field('Their email address').fill(`nobody-${ada.email}`);
  await ada.button('Share').click();
  await expect(ada.dialog).toContainText('Nobody on this server uses this email address.');
  await ada.field('Their email address').fill(grace.email);
  const link = await createdLink(ada);
  await expect(ada.dialog).toContainText(grace.email);

  await grace.goTo('Shared');
  await expect(grace.page.locator('.received')).toContainText(`from ${ada.name}`);
  const received = await grace.download(grace.button('Download plan.pdf'));
  expect(sha256(received.content)).toBe(sha256(plan.buffer));

  // The link itself is worth nothing to anybody else.
  eve.tolerate(/status of 403/);
  await eve.page.goto(link);
  await expect(eve.page.getByText('This file is shared with somebody else.')).toBeVisible();
  await expect(eve.button('Download')).toBeHidden();

  // Signed out, it leads to the file after signing in.
  await grace.goTo('My files');
  await grace.signOut();
  grace.tolerate(/status of 401/);
  const asked = [];
  grace.page.on('request', (request) => {
    const token = request.url().split('/shares/access/')[1];
    if (token) asked.push(token.split('/')[0]);
  });
  await grace.page.goto(link);
  await expect(grace.page.getByText('Sign in to open it.')).toBeVisible();
  await grace.page.getByRole('link', { name: 'Sign in' }).click();
  await grace.enterCredentials();
  await expect(grace.page.getByText('plan.pdf')).toBeVisible();
  const opened = await grace.download(grace.button('Download'));
  expect(opened.name).toBe('plan.pdf');
  expect(sha256(opened.content)).toBe(sha256(plan.buffer));
  // Never for what is in the address of the sign-in page.
  expect(new Set(asked)).toEqual(new Set([link.split('#')[1]]));

  await ada.button(`End access for ${grace.email}`).click();
  await expect(ada.dialog).toContainText('Only you.');
  grace.tolerate(/status of 404/);
  await grace.button('Download').click();
  await expect(grace.page.getByText('no longer shared')).toBeVisible();
  await grace.page.goto('/dashboard/shared');
  await expect(grace.page.getByText('Files that others share with you appear here.')).toBeVisible();
});

test('with everybody who has the link', async ({ visitor }) => {
  const [ada, guest] = [await visitor('ada'), await visitor('guest')];
  const song = file('song.mp3', 1_500_000);
  await prepare(ada, song);
  await ada.dialog.getByLabel('Anyone with the link').check();
  await ada.field('Access ends').selectOption('when I end it');
  const link = await createdLink(ada);
  // Servers and proxies never see the part after the #.
  expect(new URL(link).pathname).toBe('/share');

  const requested = [];
  guest.page.on('request', (request) => requested.push(request.url()));
  await guest.page.goto(link);
  await expect(guest.page.getByText(`shared by ${ada.name}`)).toBeVisible();
  await guest.page.getByText('Check the download').click();
  await expect(guest.page.getByText(sha256(song.buffer))).toBeVisible();
  const saved = await guest.download(guest.button('Download'));
  expect(saved.name).toBe('song.mp3');
  expect(sha256(saved.content)).toBe(sha256(song.buffer));
  expect(requested.filter((url) => /[?&]token=/.test(url))).toEqual([]);

  // The owner sees the share next to the file and in the list of all shares.
  await ada.button('Close').click();
  await expect(ada.row('song.mp3')).toContainText('Shared');
  await ada.goTo('Shared');
  await expect(ada.page.getByRole('region', { name: 'Shared by you' })).toContainText('song.mp3');
  await ada.button('End access for Anyone with the link').click();
  await expect(ada.page.getByText('Use the link button next to a file to share it.')).toBeVisible();
  guest.tolerate(/status of 404/);
  await guest.page.reload();
  await expect(guest.page.getByText('no longer shared')).toBeVisible();
});

test('only for a certain time', async ({ visitor }) => {
  const [ada, guest] = [await visitor('ada'), await visitor('guest')];
  await prepare(ada, file('offer.pdf', 100));
  await ada.dialog.getByLabel('Anyone with the link').check();
  await ada.field('Access ends').selectOption('at a certain time');
  await ada.button('Share').click();
  await expect(ada.field('Date and time')).toHaveAttribute('aria-invalid', 'true');
  ada.tolerate(/status of 422/);
  await ada.field('Date and time').fill('2020-01-01T12:00');
  await ada.button('Share').click();
  await expect(ada.dialog).toContainText('must be in the future');
  await ada.field('Date and time').fill('2099-01-01T12:00');
  const link = await createdLink(ada);
  await guest.page.goto(link);
  await expect(guest.page.getByText('Available until')).toContainText('2099');

  const token = new URL(link).hash.slice(1);
  await sql(`UPDATE shares SET expires_at = NOW() - INTERVAL '1 second' WHERE share_token = '${token}'`);
  guest.tolerate(/status of 410/);
  await guest.button('Download').click();
  await expect(guest.page.getByText('This link has expired.').first()).toBeVisible();
  await guest.page.reload();
  await expect(guest.page.getByText('This link has expired.')).toBeVisible();
  await expect(guest.button('Download')).toBeHidden();
  await ada.button('Close').click();
  await ada.goTo('Shared');
  await expect(ada.page.getByText('Expired on')).toBeVisible();
});

test('until the file is deleted', async ({ visitor }) => {
  const [ada, guest] = [await visitor('ada'), await visitor('guest')];
  await prepare(ada, file('draft.txt', 100));
  await ada.dialog.getByLabel('Anyone with the link').check();
  const link = await createdLink(ada);
  await ada.button('Close').click();
  await ada.button('Delete draft.txt').click();
  await ada.button('Move to trash').click();
  guest.tolerate(/status of 404/);
  await guest.page.goto(link);
  await expect(guest.page.getByText('no longer shared')).toBeVisible();

  // Restoring the file does not make it public again.
  await ada.goTo('Trash');
  await ada.button('Restore draft.txt').click();
  await expect(ada.page.getByText('Restored "draft.txt" to My files.')).toBeVisible();
  await guest.page.reload();
  await expect(guest.page.getByText('no longer shared')).toBeVisible();
});

test('pressing a key twice does not end two shares', async ({ visitor }) => {
  const ada = await visitor('ada');
  await prepare(ada, file('a.txt', 1));
  const endings = ada.dialog.getByRole('button', { name: 'End access for Anyone with the link' });
  await ada.dialog.getByLabel('Anyone with the link').check();
  for (const count of [1, 2]) {
    await ada.button('Share').click();
    await expect(endings).toHaveCount(count);
  }
  await endings.first().press('Enter');
  await expect(endings).toHaveCount(1);
  await expect(endings).not.toBeFocused();
});

test('the link can be copied', async ({ browserName, visitor }) => {
  const ada = await visitor('ada');
  const chromium = browserName === 'chromium';
  if (chromium) {
    await ada.page.context().grantPermissions(['clipboard-read', 'clipboard-write']);
  }
  await prepare(ada, file('a.txt', 1));
  await ada.dialog.getByLabel('Anyone with the link').check();
  const link = await createdLink(ada);
  await ada.dialog.getByRole('status').getByRole('button', { name: 'Copy link' }).click();
  await expect(ada.page.getByText('Link copied.')).toBeVisible();

  if (chromium) {
    expect(await ada.page.evaluate(() => navigator.clipboard.readText())).toBe(link);
  } else {
    // The other engines do not let a test read the clipboard, but paste.
    await ada.page.keyboard.press('Escape');
    await ada.button('New folder').click();
    await expect(ada.field('Name')).toBeFocused();
    await ada.page.keyboard.press('ControlOrMeta+V');
    await expect(ada.field('Name')).toHaveValue(link);
  }
});
