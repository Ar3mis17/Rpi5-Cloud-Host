import { MAIL_URL } from '../stack.js';
import { expect, file, PASSWORD, test } from '../support.js';

const NEW_PASSWORD = 'another long passphrase 2';
const LINK_SENT = 'If this address belongs to an account, an email with a reset link is on its way.';

test('register, sign out and sign in with the email address', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(/status of 401/);
  await ada.page.goto('/');
  await expect(ada.heading('Sign in')).toBeVisible();
  await ada.page.getByRole('link', { name: 'Create an account' }).click();
  await ada.field('Username').fill(ada.name);
  await ada.field('Email').fill('not an address');
  await ada.field('Password').fill('short');
  await ada.button('Create account').click();
  // Nothing was sent yet. Both problems are shown, and the first one has the focus.
  await expect(ada.field('Email')).toHaveAttribute('aria-invalid', 'true');
  await expect(ada.field('Password')).toHaveAttribute('aria-invalid', 'true');
  await expect(ada.field('Email')).toBeFocused();
  await ada.field('Email').fill(ada.email);
  await ada.field('Password').fill(PASSWORD);
  await ada.button('Create account').click();
  await expect(ada.heading('My files')).toBeVisible();

  await ada.page.reload();
  await expect(ada.heading('My files')).toBeVisible();
  await ada.signOut();
  await ada.page.goto('/dashboard');
  await expect(ada.heading('Sign in')).toBeVisible();

  await ada.enterCredentials('not the password');
  await expect(ada.page.getByRole('alert')).toContainText('The email address or password is not correct');
  await expect(ada.page).toHaveURL(/\/login/);
  ada.email = ada.email.toUpperCase();
  await ada.enterCredentials();
  await expect(ada.heading('My files')).toBeVisible();
  await expect(ada.page.locator('.user')).toHaveText(ada.name);
});

test('without a server the app says so and can try again', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(/status of 40[14]/);
  // This is how Vercel answers, where only the app is.
  await ada.page.route('**/api/**', (route) => {
    route.fulfill({ status: 404, contentType: 'text/plain', body: 'The page could not be found' });
  });
  await ada.page.goto('/');
  await expect(ada.page.getByRole('alert')).toContainText('no Ar3mis Cloud server at this address');
  await expect(ada.page).toHaveTitle('Ar3mis Cloud');

  await ada.page.unroute('**/api/**');
  await ada.button('Try again').click();
  await expect(ada.heading('Sign in')).toBeVisible();
  await expect(ada.page).toHaveTitle('Sign in · Ar3mis Cloud');
});

test('the address of Vercel leads to the server', async ({ visitor, baseURL }) => {
  // The pages are replaced below, which does not work for those that sw.js fetches.
  const ada = await visitor('ada', { serviceWorkers: 'block' });
  // Firefox announces that it deletes the data of pages that only lead somewhere else. There is none.
  ada.tolerate(/classified as a bounce tracker/);
  await ada.register();
  await ada.createFolder('Photos');
  await ada.openFolder('Photos');
  const folder = new URL(ada.page.url());

  // The page as vercel-build.sh prepares it with AR3MIS_SERVER_URL. The server gets it from Vercel
  // as well, and there it only starts the app.
  const isPrepared = (url) => url.hostname.endsWith('.vercel.app') || url.href === folder.href;
  await ada.page.route(isPrepared, async (route) => {
    const { pathname } = new URL(route.request().url());
    const response = await ada.page.request.get(pathname, { headers: { 'accept-encoding': 'identity' } });
    const { 'cross-origin-opener-policy': _, ...headers } = response.headers();
    let body = await response.body();
    if (headers['content-type'].startsWith('text/html')) {
      body = body.toString().replace('<head>', `<head><meta name="server" content="${baseURL}">`);
    }
    await route.fulfill({ response, headers, body });
  });
  await ada.page.goto(`https://ar3mis.vercel.app${folder.pathname}`, { waitUntil: 'commit' });
  await expect(ada.page).toHaveURL(folder.href);
  await expect(ada.heading('Photos')).toBeVisible();
  await expect(ada.page.locator('meta[name=server]')).toHaveAttribute('content', baseURL);
});

test('signing in leads to the address that was asked for', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const { id } = await ada.api('POST', '/files/folder', { name: 'Deep', parent_id: null });
  await ada.signOut();
  await ada.page.goto(`/dashboard/folder/${id}?page=1`);
  await ada.enterCredentials();
  await expect(ada.heading('Deep')).toBeVisible();
  await expect(ada.page).toHaveURL(`/dashboard/folder/${id}?page=1`);
});

test('the session is renewed without anybody noticing', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.loseAccess();
  await ada.page.reload();
  await expect(ada.heading('My files')).toBeVisible();

  // While something is being done, with several requests at the same time.
  ada.tolerate(/status of 401/);
  let renewals = 0;
  ada.page.on('request', (request) => {
    if (request.url().endsWith('/auth/refresh')) renewals += 1;
  });
  await ada.loseAccess();
  await ada.createFolder('Still here');
  expect(renewals).toBe(1);

  // Downloads are done by the browser and not by the app, which has to take care of this.
  const notes = file('notes.txt', 100);
  await ada.upload(notes);
  await ada.loseAccess();
  const saved = await ada.download(ada.button('Download notes.txt'));
  expect(saved.content.equals(notes.buffer)).toBe(true);
});

test('signing in or out applies to all tabs, but does not disturb a form', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const tab = await ada.openTab();
  // Every time, the other tabs ask the server who is signed in now.
  const hasAsked = () => tab.page.waitForResponse('**/auth/session');

  await tab.page.goto('/forgot-password');
  await tab.field('Email').fill(ada.email);
  await Promise.all([hasAsked(), ada.signOut()]);
  await tab.page.route('**/auth/forgot-password', async (route) => {
    await Promise.all([hasAsked(), ada.signIn()]);
    await route.continue();
  });
  await tab.button('Send reset link').click();
  await expect(tab.page.getByRole('status')).toHaveText(LINK_SENT);

  await tab.page.goto('/dashboard');
  await expect(tab.heading('My files')).toBeVisible();
  await ada.signOut();
  await expect(tab.heading('Sign in')).toBeVisible();
  await ada.signIn();
  await expect(tab.heading('My files')).toBeVisible();
});

test('changing the password signs out everywhere else', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const phone = await visitor('ada');
  Object.assign(phone, { name: ada.name, email: ada.email });
  await phone.signIn();

  await ada.goTo('Settings');
  await expect(ada.page.locator('.session')).toHaveCount(2);
  ada.tolerate(/status of (400|401|403|422)/);
  await ada.field('Current password').fill('not the password');
  await ada.field('New password').fill(NEW_PASSWORD);
  await ada.button('Change password').click();
  await expect(ada.field('Current password')).toHaveAttribute('aria-invalid', 'true');
  await ada.field('Current password').fill(PASSWORD);
  await ada.button('Change password').click();
  await expect(ada.page.getByText('Your password has been changed')).toBeVisible();
  await ada.page.reload();
  await expect(ada.page.locator('.session')).toHaveCount(1);

  phone.tolerate(/status of 401/);
  await phone.goTo('Trash').catch(() => {});
  await expect(phone.heading('Sign in')).toBeVisible();
  await phone.enterCredentials(PASSWORD);
  await expect(phone.page.getByRole('alert')).toContainText('The email address or password is not correct');
  await phone.enterCredentials(NEW_PASSWORD);
  await expect(phone.page.locator('.user')).toHaveText(ada.name);
});

test('a lost device can be signed out', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const lost = await visitor('ada');
  Object.assign(lost, { name: ada.name, email: ada.email });
  await lost.signIn();

  await ada.goTo('Settings');
  const other = ada.page.locator('.session').filter({ hasNotText: 'This device' });
  await other.getByRole('button').click();
  await expect(ada.page.getByText('The device is signed out.')).toBeVisible();
  await expect(ada.page.locator('.session')).toHaveCount(1);

  lost.tolerate(/status of 401/);
  await lost.page.reload();
  await expect(lost.heading('Sign in')).toBeVisible();
});

test('name and address can be changed', async ({ visitor }) => {
  const ada = await visitor('ada');
  const grace = await visitor('grace');
  await ada.register();
  await grace.register();
  await ada.goTo('Settings');
  const account = ada.page.getByRole('region', { name: 'Account' });

  ada.tolerate(/status of 409/);
  await account.getByLabel('Username').fill(grace.name);
  await account.getByRole('button', { name: 'Save' }).click();
  await expect(account.getByLabel('Username')).toHaveAttribute('aria-invalid', 'true');

  ada.name += '-new';
  ada.email = `new-${ada.email}`;
  await account.getByLabel('Username').fill(ada.name);
  await account.getByLabel('Email').fill(ada.email);
  await account.getByLabel('Password', { exact: true }).fill(PASSWORD);
  await account.getByRole('button', { name: 'Save' }).click();
  await expect(ada.page.getByText('Your account has been updated.')).toBeVisible();
  await expect(ada.page.locator('.user')).toHaveText(ada.name);
  await ada.signOut();
  await ada.signIn();
});

test('a forgotten password is replaced with the link from the email', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.signOut();
  await ada.page.getByRole('link', { name: 'Forgot your password?' }).click();

  // The answer does not tell whether there is such an account.
  for (const address of [`nobody-${ada.email}`, ada.email]) {
    await ada.page.goto('/forgot-password');
    await ada.field('Email').fill(address);
    await ada.button('Send reset link').click();
    await expect(ada.page.getByRole('status')).toHaveText(LINK_SENT);
  }

  const link = await linkFromMail(ada.page.request, ada.email);
  await ada.page.goto(link);
  await ada.field('New password').fill(NEW_PASSWORD);
  await ada.button('Change password').click();
  await expect(ada.page.getByText('Your password has been changed.')).toBeVisible();
  await ada.signIn(NEW_PASSWORD);
  await ada.signOut();

  ada.tolerate(/status of (400|401|404|410)/);
  await ada.page.goto(link);
  await ada.field('New password').fill('yet another passphrase 3');
  await ada.button('Change password').click();
  await expect(ada.page.getByRole('alert')).toContainText('link');
  await ada.page.goto('/login');
  await ada.enterCredentials(PASSWORD);
  await expect(ada.page.getByRole('alert')).toContainText('The email address or password is not correct');
});

async function linkFromMail(request, address) {
  let message;
  await expect(async () => {
    const query = encodeURIComponent(`to:${address}`);
    const found = await (await request.get(`${MAIL_URL}/api/v1/search?query=${query}`)).json();
    expect(found.messages).toHaveLength(1);
    message = await (await request.get(`${MAIL_URL}/api/v1/message/${found.messages[0].ID}`)).json();
  }).toPass();
  return message.Text.match(/http:\S+/)[0];
}
