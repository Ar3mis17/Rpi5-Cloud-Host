// The way of one file through everything that can go wrong on a real server: the connection
// breaks, the API restarts, the browser is closed and all containers are replaced.

import { compose, sql } from '../stack.js';
import { CHUNK, expect, file, sha256, test } from '../support.js';

const BROKEN_CONNECTION = [/net::ERR_/, /status of 502/];

const ALL_BUT_THE_FIRST_CHUNK = /\/chunk\?chunk_number=(?!1\b)/;

async function breakAfterFirstChunk(page) {
  await page.route(ALL_BUT_THE_FIRST_CHUNK, (route) => route.abort('connectionreset'));
}

function countChunks(page) {
  const sent = [];
  page.on('request', (request) => {
    const number = new URL(request.url()).searchParams.get('chunk_number');
    if (number) sent.push(Number(number));
  });
  return sent;
}

async function storedFile(name) {
  const [row] = await sql(
    `SELECT owner_id || '/files/' || storage_key || ' ' || size_bytes || ' ' || checksum
     FROM files WHERE name = '${name}'`,
  );
  const [path, size, checksum] = row.split(' ');
  const command = `stat -c %s "$1" && sha256sum "$1"`;
  const output = await compose('exec', '-T', 'api', 'sh', '-c', command, '-', `/data/users/${path}`);
  const [sizeOnDisk, checksumOnDisk] = output.split(/\s+/);
  return {
    database: { size: Number(size), sha256: checksum },
    disk: { size: Number(sizeOnDisk), sha256: checksumOnDisk },
  };
}

test('a file survives an interrupted upload and restarts of everything', async ({ visitor }, testInfo) => {
  const ada = await visitor('ada');
  ada.tolerate(...BROKEN_CONNECTION);
  await ada.register();
  await ada.createFolder('Projects');
  await ada.openFolder('Projects');
  await ada.createFolder('Pi 5');
  await ada.openFolder('Pi 5');

  const original = file(`fixture-${testInfo.testId}.bin`, 2 * CHUNK + 137);
  const expected = { size: 2 * CHUNK + 137, sha256: sha256(original.buffer) };
  await breakAfterFirstChunk(ada.page);
  await ada.choose(original);
  await expect(ada.uploads).toContainText('1.0 MB of 2.0 MB · Connection lost, trying again…');
  await expect(ada.row(original.name)).toBeHidden();

  await compose('stop', 'api');
  const sentAfterRestart = countChunks(ada.page);
  await ada.page.unroute(ALL_BUT_THE_FIRST_CHUNK);
  await expect(ada.uploads).toContainText('Connection lost');
  await compose('up', '--detach', '--wait', 'api');

  // It goes on by itself, with what is missing.
  await expect(ada.uploads.getByRole('status')).toHaveText('1 file stored on the server', {
    timeout: 60_000,
  });
  await expect(ada.row(original.name)).toBeVisible();
  expect([...new Set(sentAfterRestart)]).toEqual([2, 3]);
  expect(await storedFile(original.name)).toEqual({ database: expected, disk: expected });
  await ada.signOut();

  // Not only restarted: new containers, with nothing left of the old ones but the volumes.
  await compose('down');
  await compose('up', '--detach', '--wait');

  await ada.signIn();
  await ada.openFolder('Projects');
  await ada.openFolder('Pi 5');
  const saved = await ada.download(ada.button(`Download ${original.name}`));
  expect(saved.name).toBe(original.name);
  expect({ size: saved.content.length, sha256: sha256(saved.content) }).toEqual(expected);
  expect(await storedFile(original.name)).toEqual({ database: expected, disk: expected });

  testInfo.annotations.push({ type: 'SHA-256', description: expected.sha256 });
  console.log(`original, stored and downloaded: ${expected.size} bytes, SHA-256 ${expected.sha256}`);
});

test('an upload continues in a new window after the servers restarted', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(...BROKEN_CONNECTION);
  await ada.register();
  const original = file('holiday.bin', 2 * CHUNK + 137);
  await breakAfterFirstChunk(ada.page);
  await ada.choose(original);
  await expect(ada.uploads).toContainText('Connection lost');
  await ada.page.close();
  await compose('restart', 'db', 'api');
  await compose('up', '--detach', '--wait');

  // Browsers do not remember files. Choosing it again is enough.
  ada.page = await ada.page.context().newPage();
  const sent = countChunks(ada.page);
  await ada.page.goto('/dashboard');
  await expect(ada.uploads).toContainText('1.0 MB of 2.0 MB · Choose the file again to continue');
  await expect(ada.usage).toContainText('2.0 MB reserved for unfinished uploads');

  // Not every file with the right name and size is the right one.
  await ada.field('Choose file').setInputFiles(file('holiday.bin', 2 * CHUNK + 137));
  await expect(ada.page.getByText('is not the file that was uploaded before')).toBeVisible();
  await expect(ada.uploads).toContainText('Choose the file again');
  expect(sent).toEqual([]);

  await ada.field('Choose file').setInputFiles(original);
  await expect(ada.uploads.getByRole('status')).toHaveText('1 file stored on the server');
  expect(sent).toEqual([2, 3]);
  const saved = await ada.download(ada.button('Download holiday.bin'));
  expect(sha256(saved.content)).toBe(sha256(original.buffer));
  await expect(ada.usage).not.toContainText('reserved');
});
