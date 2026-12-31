// The way through the README: installing, using, backing up, restoring.

import { readdir, readFile, rename, stat, writeFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import path from 'node:path';
import { CHUNK, expect, file, PASSWORD, sha256, test } from '../support.js';
import { HOST, Installation, networkHasSettled } from './installation.js';

test.describe.configure({ mode: 'serial' });

/** Everything the tests need to know about each other. */
let site;
const photo = file('Garden 🌻 2025.bin', 2 * CHUNK + 137);
const API = 'http://127.0.0.1:18400';

test.beforeAll(async () => {
  site = await Installation.prepare('production', { apiPort: 18400 });
});

test.afterAll(async () => {
  await site?.remove();
});

async function health() {
  const response = await fetch(`${API}/health`);
  return { code: response.status, ...(await response.json()) };
}

/** Somebody whose account was created on the server. */
async function known(visitor, name) {
  await networkHasSettled();
  const person = await visitor(name);
  Object.assign(person, { name, email: `${name}@example.test` });
  return person;
}

test('starts with nothing but the settings filled in', async () => {
  const before = await site.script('preflight.sh');
  // In the test, everything is on one disk.
  const problems = before.output.split('\n').filter((line) => line.startsWith('FAILED'));
  expect(problems.filter((line) => !line.includes('is on the system disk'))).toEqual([]);

  await site.compose('up', '--detach', '--wait');
  expect(await health()).toMatchObject({
    code: 200,
    status: 'healthy',
    database: 'connected',
    storage: 'writable',
  });
  for (const name of ['ada', 'grace']) {
    const created = await site.admin(
      ['create-user', '--username', name, '--email', `${name}@example.test`],
      `${PASSWORD}\n`,
    );
    expect(created.output).toContain(`Created the account of ${name}`);
  }

  // Only this computer can reach the API, and nothing can reach the database.
  const { services } = JSON.parse(await site.compose('config', '--format', 'json'));
  expect(services.api.ports.map(({ host_ip }) => host_ip)).toEqual(['127.0.0.1']);
  expect(services.db.ports).toBeUndefined();
});

test('Caddy brings the app from Vercel and the API together', async () => {
  await site.startCaddy();

  const page = await site.get('/');
  expect(page.status).toBe(200);
  expect(page.headers).toMatchObject({
    'content-type': 'text/html; charset=utf-8',
    'cross-origin-opener-policy': 'same-origin',
    'x-content-type-options': 'nosniff',
    'strict-transport-security': 'max-age=31536000',
  });
  expect(page.headers['content-security-policy']).toContain("default-src 'none'");
  const [program] = page.body.match(/\/frontend-[0-9a-f]+_bg\.wasm/);
  expect((await site.get(program)).headers).toMatchObject({
    'content-type': 'application/wasm',
    'cache-control': 'public, max-age=31536000, immutable',
  });

  for (const address of ['/login', '/dashboard/files/123?page=2', '/share']) {
    expect(await site.get(address), address).toMatchObject({ status: 200, body: page.body });
  }
  // What browsers need to install the app.
  for (const [address, type] of [
    ['/manifest.json', 'application/json; charset=utf-8'],
    ['/sw.js', 'application/javascript; charset=utf-8'],
    ['/icons/512.png', 'image/png'],
  ]) {
    const { status, headers } = await site.get(address);
    expect({ status, type: headers['content-type'] }, address).toEqual({ status: 200, type });
  }
  expect(await site.get('/receive-files', { method: 'POST', body: 'a photo' })).toMatchObject({
    status: 303,
    headers: { location: '/dashboard?incoming=files' },
  });
  // A file that does not exist must not turn into a page, and neither must an API error.
  expect((await site.get('/frontend-0000000000000000.js')).status).toBe(404);
  for (const address of ['/api', '/api/v1/unknown', '/api/v1/files']) {
    const answer = await site.get(address);
    expect(answer.status, address).toBe(address === '/api/v1/files' ? 401 : 404);
    expect(JSON.parse(answer.body), address).toHaveProperty('error');
  }
  for (const address of ['/health', '/api/v1/health']) {
    expect(JSON.parse((await site.get(address)).body), address).toMatchObject({ status: 'healthy' });
  }

  const insecure = await site.get('/dashboard', { port: 80 });
  expect(insecure).toMatchObject({ status: 308, headers: { location: 'https://cloud.localhost/dashboard' } });
});

test('a file goes from one person to another over HTTPS', async ({ visitor }) => {
  const [ada, guest] = [await known(visitor, 'ada'), await visitor('guest')];
  await ada.signIn();
  const cookies = await ada.page.context().cookies();
  expect(cookies.length).toBeGreaterThan(0);
  for (const cookie of cookies) {
    expect(cookie).toMatchObject({ secure: true, httpOnly: true, sameSite: 'Strict' });
  }
  await ada.createFolder('Pictures');
  await ada.openFolder('Pictures');
  await ada.createFolder('Summer');
  await ada.openFolder('Summer');
  await ada.upload(photo);
  // The address leads here again.
  await ada.page.reload();
  await expect(ada.row(photo.name)).toBeVisible();

  await ada.button(`Share ${photo.name}`).click();
  await ada.dialog.getByLabel('Anyone with the link').check();
  await ada.button('Share').click();
  const link = await ada.dialog.getByRole('status').getByLabel('Share link').inputValue();
  expect(link).toMatch(/^https:\/\/cloud\.localhost\/share#/);

  await guest.page.goto(link);
  const saved = await guest.download(guest.button('Download'));
  expect(saved.name).toBe(photo.name);
  expect(sha256(saved.content)).toBe(sha256(photo.buffer));

  // The log says what happened, but nobody can use it to sign in or to open the share.
  const log = await site.accessLog();
  expect(log).toContain('/api/v1/shares/access/REDACTED/download');
  expect(log).not.toContain(link.split('#')[1]);
  for (const { value } of cookies) expect(log).not.toContain(value);
});

test('says what is wrong while the database is away', async () => {
  const healthy = await site.script('health-check.sh');
  expect(healthy.output).toMatch(/^OK +api /m);
  expect(healthy.output).toMatch(/^OK +caddy +https:\/\/cloud\.localhost$/m);
  expect(healthy.output).toMatch(/^FAILED +backup +there is none/m);

  await site.compose('stop', 'db');
  expect(await health()).toMatchObject({ code: 503, status: 'unhealthy', database: 'disconnected' });
  expect((await site.get('/health')).status).toBe(503);
  const broken = await site.script('health-check.sh');
  expect(broken.code).toBe(1);
  expect(broken.output).toMatch(/^FAILED +api +cannot reach the database$/m);

  await site.compose('up', '--detach', '--wait');
  expect((await health()).status).toBe('healthy');
});

test('a backup brings back what was lost since', async ({ visitor }) => {
  const first = await site.script('backup-all.sh');
  expect(first, first.output).toMatchObject({ code: 0 });
  // Unchanged files are not stored a second time.
  await new Promise((resolve) => setTimeout(resolve, 1100));
  const second = await site.script('backup-all.sh');
  expect(second.output).toContain('(0 MB new)');
  const snapshots = (await readdir(`${site.backups}/files`)).filter((name) => name !== 'latest').sort();
  expect(snapshots).toHaveLength(2);
  const [key] = await site.psql(`SELECT storage_key FROM files WHERE name = '${photo.name}'`).then((out) => out.split('\n'));
  const [older, newer] = await Promise.all(
    snapshots.map((name) => stat(`${site.backups}/files/${name}/users/1/files/${key}`)),
  );
  expect(older.ino).toBe(newer.ino);
  expect((await site.script('health-check.sh')).output).toMatch(/^OK +backup +0 hours old$/m);

  // The accident, and something new that is not in the backup.
  const ada = await known(visitor, 'ada');
  await ada.signIn();
  await ada.upload(file('later.bin', 1000));
  await ada.button('Delete Pictures').click();
  await ada.button('Move to trash').click();
  await expect(ada.row('Pictures')).toBeHidden();
  await ada.goTo('Trash');
  await ada.button('Delete Pictures for good').click();
  await ada.button('Delete for good').click();
  await expect(ada.page.getByText('Pictures', { exact: true })).toBeHidden();

  // A copy with a single wrong byte is noticed.
  const damaged = `${site.root}/damaged`;
  await site.script('restore.sh', `${site.root}/mnt/cloud/first`);
  const object = `users/1/files/${key}`;
  await rename(`${site.root}/mnt/cloud/first/files`, damaged);
  const content = await readFile(path.join(damaged, object));
  content[CHUNK] ^= 1;
  await writeFile(path.join(damaged, object), content);
  const refused = await site.script('restore.sh', '--files', damaged, `${site.root}/mnt/cloud/second`);
  expect(refused.code).toBe(1);
  expect(refused.output).toContain('is not complete');

  const restored = `${site.root}/mnt/cloud/restored`;
  const result = await site.script('restore.sh', restored);
  expect(result, result.output).toMatchObject({ code: 0 });
  // Never over something that exists.
  expect((await site.script('restore.sh', restored)).output).toContain('already exists');

  await site.compose('down');
  await rename(site.data, `${site.data}.damaged`);
  await rename(restored, site.data);
  await site.compose('up', '--detach', '--wait');

  await networkHasSettled();
  await ada.page.context().clearCookies();
  await ada.signIn();
  await expect(ada.row('later.bin')).toBeHidden();
  await ada.openFolder('Pictures');
  await ada.openFolder('Summer');
  const saved = await ada.download(ada.button(`Download ${photo.name}`));
  expect(saved.name).toBe(photo.name);
  expect({ size: saved.content.length, sha256: sha256(saved.content) }).toEqual({
    size: photo.buffer.length,
    sha256: sha256(photo.buffer),
  });
  console.log(`original and restored: ${saved.content.length} bytes, SHA-256 ${sha256(saved.content)}`);
});

test('the app can also come from this computer', async ({ visitor }) => {
  await site.startCaddy({ AR3MIS_FRONTEND: 'local', AR3MIS_VERCEL_URL: 'http://unused.invalid' });
  const page = await site.get('/dashboard/shared');
  expect(page).toMatchObject({
    status: 200,
    headers: { 'cross-origin-opener-policy': 'same-origin', 'x-content-type-options': 'nosniff' },
  });
  expect((await site.get('/frontend-0000000000000000.js')).status).toBe(404);
  expect((await site.get('/manifest.json')).headers['content-type']).toBe('application/json');
  expect(await site.get('/receive-files', { method: 'POST', body: 'a photo' })).toMatchObject({
    status: 303,
    headers: { location: '/dashboard?incoming=files' },
  });
  const grace = await known(visitor, 'grace');
  await grace.signIn();
});

test.describe('behind a tunnel', () => {
  const address = `https://${HOST}:8443`;
  test.use({ baseURL: address });

  test('works next to another app with the same name', async ({ visitor }) => {
    await site.set('AR3MIS_PUBLIC_BASE_URL', address, 'backend/.env');
    await site.compose('up', '--detach', '--wait');
    await site.startCaddy(
      { AR3MIS_HTTPS: 'tunnel', AR3MIS_SITE_ADDRESS: 'http://:8090' },
      {
        'pihole.caddy': 'http://:80 {\n\trespond "the page of Pi-hole"\n}\n',
        // The tunnel leads to this one at the usual port.
        'neighbour.caddy': `http://:3001 {
          header Set-Cookie "neighbour=signed-in; Path=/; Secure; HttpOnly"
          respond "another app"
        }`,
      },
    );
    // Other websites are only there for the own network, and Caddy only for the tunnel.
    expect((await site.direct('/admin')).output).toBe('the page of Pi-hole');
    expect((await site.get('/admin', { port: 8443 })).body).toContain('<!DOCTYPE html>');
    expect((await site.direct(':8090/health')).code).not.toBe(0);
    // Browsers would apply this to the other app as well, and to everything else on this computer.
    for (const page of ['/', '/health', '/api/v1/unknown']) {
      const { headers } = await site.get(page, { port: 8443 });
      expect(headers).not.toHaveProperty('strict-transport-security');
    }

    const [ada, guest] = [await known(visitor, 'ada'), await visitor('guest')];
    await ada.page.goto(`https://${HOST}/`);
    await expect(ada.page.getByText('another app')).toBeVisible();
    await ada.signIn();
    const sent = file('through the tunnel.bin', CHUNK + 11);
    await ada.upload(sent);
    await ada.button(`Share ${sent.name}`).click();
    await ada.dialog.getByLabel('Anyone with the link').check();
    await ada.button('Share').click();
    const link = await ada.dialog.getByRole('status').getByLabel('Share link').inputValue();
    expect(link.split('#')[0]).toBe(`${address}/share`);
    await guest.page.goto(link);
    const saved = await guest.download(guest.button('Download'));
    expect(sha256(saved.content)).toBe(sha256(sent.buffer));

    // Browsers do not tell ports apart when they send cookies, only paths.
    const cookies = await ada.page.context().cookies();
    const own = cookies.filter(({ name }) => name !== 'neighbour');
    expect(own.length).toBe(cookies.length - 1);
    for (const cookie of own) {
      expect(cookie).toMatchObject({ secure: true, httpOnly: true, sameSite: 'Strict' });
      expect(cookie.path).toMatch(/^\/api\/v1/);
    }

    // Somebody who guesses passwords only locks out the own address, whatever they claim it is.
    const guess = (from, claimed) =>
      site.get('/api/v1/auth/login', {
        port: 8443,
        method: 'POST',
        headers: {
          'content-type': 'application/json',
          'x-test-visitor': from,
          'x-forwarded-for': claimed,
        },
        body: JSON.stringify({ email: 'ada@example.test', password: 'wrong' }),
      });
    const answers = [];
    for (let i = 0; i < 11; i += 1) {
      answers.push((await guess('198.51.100.7', `192.0.2.${i}`)).status);
    }
    expect(answers[0]).toBe(401);
    expect(answers.at(-1)).toBe(429);
    expect((await guess('198.51.100.8', '198.51.100.7')).status).toBe(401);
  });

  test('the health check asks Caddy without the tunnel', async () => {
    await site.set('AR3MIS_CADDY_ADDRESS', 'http://127.0.0.1:18481');
    const caddy = async () => (await site.script('health-check.sh')).output.match(/^.* caddy .*$/m)[0];
    expect(await caddy()).toMatch(/^FAILED +caddy +http:\/\/127\.0\.0\.1:18481: ./);

    // Caddy is in a container here, where only the tunnel can reach it.
    const server = createServer(async (request, response) => {
      const { body } = await site.get(request.url, { port: 8443 });
      response.end(request.headers.host === `${HOST}:8443` ? body : 'unknown name');
    });
    await new Promise((resolve) => server.listen(18481, '127.0.0.1', resolve));
    try {
      expect(await caddy()).toMatch(/^OK +caddy +http:\/\/127\.0\.0\.1:18481, for https:\/\/cloud\.localhost:8443$/);
    } finally {
      server.close();
    }
  });
});
