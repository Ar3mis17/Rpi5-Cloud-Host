// What makes the website an app that can be installed: its description, sw.js, and the files that
// other apps share with it.

import { mkdtemp, rm } from 'node:fs/promises';
import { connect, createServer } from 'node:net';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { CHUNK, Visitor, expect, file, sha256, test } from '../support.js';

test.use({ serviceWorkers: 'allow' });

/** The browser starts sw.js after the first visit. */
async function open(visitor, path = '/') {
  await visitor.page.goto(path);
  await expect(visitor.page.getByRole('heading', { level: 1 })).toBeVisible();
  await visitor.page.evaluate(() => navigator.serviceWorker.ready);
}

/**
 * Does what the Share menu does: it opens the app with a form that has the files in it. A text
 * takes the place of something that is not a file any more.
 */
async function share(visitor, ...files) {
  const action = new URL('/receive-files', visitor.page.url()).href;
  await visitor.page.goto('about:blank');
  await visitor.page.setContent(`
    <form action="${action}" method="post" enctype="multipart/form-data" accept-charset="utf-8">
      <input type="file" name="files" multiple />
      ${files.filter((text) => typeof text === 'string').map((text) => `<input name="files" value="${text}" />`)}
      <button>Share</button>
    </form>`);
  await visitor.page.locator('input[type=file]').setInputFiles(files.filter(({ buffer }) => buffer));
  await visitor.button('Share').click();
}

const incoming = (visitor) => visitor.page.getByRole('region', { name: /^\d+ files? to upload$/ });
const messages = (visitor) => visitor.page.getByRole('log', { name: 'Messages' });
const installation = (visitor) => visitor.page.getByRole('region', { name: 'App for this device' });

test('browsers have what they need to install the app', async ({ visitor }) => {
  const ada = await visitor('ada');
  await open(ada);
  const hrefOf = (rel) => ada.page.locator(`link[rel=${rel}]`).getAttribute('href');
  const manifest = await (await ada.page.request.get(await hrefOf('manifest'))).json();
  expect(manifest).toMatchObject({ name: 'Ar3mis Cloud', display: 'standalone', start_url: '/dashboard' });

  const icons = [...manifest.icons, { src: await hrefOf('apple-touch-icon'), sizes: '180x180' }];
  for (const { src, sizes } of icons) {
    const size = await ada.page.evaluate(async (src) => {
      const image = new Image();
      image.src = src;
      await image.decode();
      return `${image.naturalWidth}x${image.naturalHeight}`;
    }, src);
    expect(size, src).toBe(sizes);
  }
});

test('the installed app has a window of its own', async ({ playwright, browserName, baseURL }) => {
  test.skip(browserName !== 'chromium', 'Playwright cannot install apps in other browsers.');
  // Chromium does not install anything from private windows, which all other tests use, and
  // neither does the smaller version of it that runs them.
  const profile = await mkdtemp(path.join(tmpdir(), 'ar3mis-e2e-'));
  const context = await playwright.chromium.launchPersistentContext(profile, { channel: 'chromium', baseURL });
  try {
    const ada = new Visitor(context.pages()[0], 'ada');
    await ada.register();
    await ada.goTo('Settings');
    await expect(installation(ada).getByRole('button', { name: 'Install' })).toBeVisible();

    const browser = await context.newCDPSession(ada.page);
    const { errors, manifest } = await browser.send('Page.getAppManifest');
    expect(errors).toEqual([]);
    expect(manifest.shareTarget.files).toEqual([{ name: 'files', accepts: ['*/*'] }]);
    expect(await browser.send('Page.getInstallabilityErrors')).toEqual({ installabilityErrors: [] });

    const app = { manifestId: new URL('/', baseURL).href };
    await browser.send('PWA.install', app);
    await browser.send('PWA.changeAppUserSettings', { ...app, displayMode: 'standalone' });
    const [page] = await Promise.all([context.waitForEvent('page'), browser.send('PWA.launch', app)]);
    const window = new Visitor(page, 'ada');
    await expect(window.heading('My files')).toBeVisible();
    await window.goTo('Settings');
    await expect(installation(window)).toContainText('The app is installed on this device.');
    expect([...ada.unexpectedComplaints, ...window.unexpectedComplaints]).toEqual([]);
  } finally {
    await context.close();
    await rm(profile, { recursive: true });
  }
});

test('the settings offer to install the app', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.goTo('Settings');
  const card = installation(ada);
  await expect(card).toContainText('Open the menu of your browser');

  // What browsers do when they are ready, except that they would show a dialog of their own.
  const offer = () =>
    ada.page.evaluate(() => {
      const offer = new Event('beforeinstallprompt', { cancelable: true });
      offer.prompt = async () => (window.installed = (window.installed ?? 0) + 1);
      window.dispatchEvent(offer);
    });
  await offer();
  await card.getByRole('button', { name: 'Install' }).click();
  await expect(card).toContainText('Open the menu of your browser');
  expect(await ada.page.evaluate(() => window.installed)).toBe(1);

  // Also if the page was not open yet at that moment.
  await ada.goTo('My files');
  await offer();
  await ada.goTo('Settings');
  await card.getByRole('button', { name: 'Install' }).click();
  expect(await ada.page.evaluate(() => window.installed)).toBe(2);

  await ada.page.evaluate(() => window.dispatchEvent(new Event('appinstalled')));
  await expect(card).toContainText('The app is installed on this device.');
});

test('shared files are uploaded to the folder that the user opens', async ({ visitor, browserName }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.createFolder('Holidays');
  await open(ada, '/dashboard/settings');
  // WebKit cannot read forms with names in all languages. That does not matter outside this test,
  // because Safari does not have websites in its Share menu.
  const name = browserName === 'webkit' ? 'Übersicht.txt' : 'Übersicht 写真.txt';
  const files = [
    file('beach.jpg', CHUNK + 5, 'image/jpeg'),
    file(name, 100, 'text/plain'),
    file('empty.txt', 0, 'text/plain'),
    file('video.mp4', 2 * CHUNK, 'video/mp4'),
  ];
  await share(ada, ...files);
  await expect(ada.heading('My files')).toBeVisible();
  await expect(incoming(ada)).toContainText('4 files to upload');
  await expect(incoming(ada)).toContainText(`beach.jpg, ${name}, empty.txt and 1 more · 3.0 MB`);
  await expect(ada.page).toHaveURL('/dashboard');

  // Nothing is uploaded before the user says so: they may come from a website.
  await ada.openFolder('Holidays');
  await expect(ada.uploads).toBeHidden();
  await ada.button('Upload to Holidays').click();
  await expect(incoming(ada)).toBeHidden();
  await expect(ada.uploads.getByRole('status')).toHaveText('4 files stored on the server');
  for (const { name, buffer } of files) {
    const saved = await ada.download(ada.button(`Download ${name}`));
    expect(sha256(saved.content), name).toBe(sha256(buffer));
  }

  // They were for this visit only.
  await ada.page.reload();
  await expect(ada.row('beach.jpg')).toBeVisible();
  await expect(incoming(ada)).toBeHidden();
  await expect(messages(ada)).toBeEmpty();
});

test('shared files wait for the user to sign in, but not for the next one', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.signOut();
  await open(ada);
  await share(ada, file('private.txt', 10));
  await expect(ada.heading('Sign in')).toBeVisible();
  await ada.enterCredentials();
  await expect(incoming(ada)).toContainText('1 file to upload');

  await ada.signOut();
  await ada.enterCredentials();
  await expect(ada.heading('My files')).toBeVisible();
  await expect(incoming(ada)).toBeHidden();

  await share(ada, file('mistake.txt', 10));
  await ada.button('Discard').click();
  await expect(incoming(ada)).toBeHidden();
  await expect(ada.page.getByText('Nothing here yet')).toBeVisible();
  await expect(ada.uploads).toBeHidden();
});

test('the app says when shared files got lost', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  // Browsers forget sw.js when the user deletes the data of the website. The files then go to the
  // web server, which has no use for them.
  const { request } = ada.page.context();
  const files = { multipart: { files: file('photo.jpg', 1000) }, maxRedirects: 0 };
  const answer = await request.post('/receive-files', files);
  expect(answer.status()).toBe(303);
  await ada.page.goto(answer.headers().location);
  await expect(messages(ada)).toContainText('The shared files did not arrive. Please share them again.');
  await expect(incoming(ada)).toBeHidden();
  await expect(ada.page).toHaveURL('/dashboard');

  // If only some of them arrive, nobody would notice which ones are missing.
  await open(ada);
  await share(ada, file('photo.jpg', 1000), 'another photo');
  await expect(messages(ada)).toContainText('The shared files did not arrive. Please share them again.');
  await expect(incoming(ada)).toBeHidden();
});

test('without a connection there is a page that says so', async ({ visitor, baseURL }) => {
  const line = await connection(baseURL);
  try {
    const ada = await visitor('ada', { baseURL: line.address });
    ada.tolerate(/Failed to load resource/);
    await open(ada, '/login');
    const tryAgain = ada.page.getByRole('link', { name: 'Try again' });

    for (const problem of ['broken', 'nothing behind Caddy', 'silent']) {
      line.set(problem);
      // The app gives a silent server 15 seconds.
      const patience = { timeout: 25_000 };
      const loaded = ada.page.waitForEvent('domcontentloaded', patience);
      await (problem === 'broken' ? ada.page.reload() : tryAgain.click(patience));
      await loaded;
      await expect(ada.heading('Ar3mis Cloud cannot be reached'), problem).toBeVisible();
    }
    // Its own style sheet has to be allowed.
    await expect(tryAgain).toHaveCSS('text-decoration-line', 'none');

    line.set('working');
    await tryAgain.click();
    await expect(ada.heading('Sign in')).toBeVisible();
  } finally {
    line.close();
  }
});

test('files that are shared without a connection are not lost', async ({ visitor, baseURL }) => {
  const line = await connection(baseURL);
  try {
    const ada = await visitor('ada');
    ada.tolerate(/Failed to load resource/);
    await ada.register();
    await open(ada, line.address);
    line.set('broken');
    await share(ada, file('photo.jpg', 1000));
    await expect(ada.heading('Ar3mis Cloud cannot be reached')).toBeVisible();
    line.set('working');
    await ada.page.getByRole('link', { name: 'Try again' }).click();
    await expect(incoming(ada)).toContainText('photo.jpg · 1000 bytes');
  } finally {
    line.close();
  }
});

/**
 * Another address of the servers, with a connection that a test can disturb without disturbing the
 * other tests. Sessions are valid there as well, but the API does not accept changes from there.
 */
async function connection(baseURL) {
  let state = 'working';
  const sockets = new Set();
  const closeAll = () => sockets.forEach((socket) => socket.destroy());
  const server = createServer((socket) => {
    sockets.add(socket);
    socket.on('error', () => {}).on('close', () => sockets.delete(socket));
    if (state === 'broken') socket.destroy();
    if (state === 'nothing behind Caddy') {
      socket.end('HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n');
    }
    if (state === 'working') {
      const { hostname, port } = new URL(baseURL);
      const servers = connect(port, hostname).on('error', () => socket.destroy());
      socket.on('close', () => servers.destroy()).pipe(servers).pipe(socket);
    }
  });
  await new Promise((resolve) => server.listen(0, 'localhost', resolve));
  return {
    address: `http://localhost:${server.address().port}`,
    set(next) {
      state = next;
      closeAll();
    },
    close() {
      server.close();
      closeAll();
    },
  };
}
