// The way through "Upgrade from the FastAPI version" in the README, and back again.

import { execFile } from 'node:child_process';
import { appendFile, mkdir, readFile, writeFile } from 'node:fs/promises';
import path from 'node:path';
import { promisify } from 'node:util';
import { expect, sha256, test } from '../support.js';
import { Installation } from './installation.js';

test.describe.configure({ mode: 'serial' });

const API = 'http://127.0.0.1:18401/api/v1';
/** The fixture and what belongs to it are described in backend/tests/api/legacy.rs. */
const FIXTURE = path.resolve(import.meta.dirname, '../../../backend/tests/api/fixtures/fastapi.sql');
const FILES = {
  'users/1/files/590f7f14-a138-492a-a196-4c2561799a1f': Buffer.from(
    Array.from({ length: 2_097_289 }, (_, i) => (i * 7 + Math.floor(i / 251)) % 256),
  ),
  'users/1/files/0d9d3b6b-8dc3-400c-99e1-412835ebdd33': 'first version\n',
  'users/1/files/96a7f5ed-4d2a-4ae1-82c0-5ff08c7ffd52': 'second version\n',
  'users/2/files/2d250d86-4597-42a3-a79d-7bb21bf654a3': 'grace stored this below a folder of ada\n',
};
const OLD_TABLES = `SELECT (SELECT count(*) FROM users), (SELECT count(*) FROM files), version_num FROM alembic_version`;

let site;

test.beforeAll(async () => {
  site = await Installation.prepare('upgrade', {
    apiPort: 18401,
    // The former settings. Only the first three mean anything to the new version.
    settings: `POSTGRES_USER=ar3mis_app
POSTGRES_PASSWORD=the-old-password-of-the-database
POSTGRES_DB=ar3mis_cloud
SECRET_KEY=the-old-secret-key-that-signed-tokens
DATABASE_URL=postgresql+asyncpg://ar3mis_app:the-old-password-of-the-database@db:5432/ar3mis_cloud
UPLOAD_MAX_SIZE_MB=100
`,
  });
  await site.compose('up', '--detach', '--wait', 'db');
  await site.psql(await readFile(FIXTURE, 'utf8'));
  for (const [name, content] of Object.entries(FILES)) {
    const file = path.join(site.data, 'files', name);
    await mkdir(path.dirname(file), { recursive: true });
    await writeFile(file, content);
  }
  if (process.getuid() === 0) {
    await promisify(execFile)('chown', ['-R', '1000:1000', `${site.data}/files`]);
  }
});

test.afterAll(async () => {
  await site?.remove();
});

test('backups of the former scripts can be restored', async () => {
  const dump = await site.script('backup-postgres.sh');
  expect(dump, dump.output).toMatchObject({ code: 0 });
  const archive = `${site.backups}/files/files_20250101_000000.tar.gz`;
  await mkdir(path.dirname(archive), { recursive: true });
  await promisify(execFile)('tar', ['-czf', archive, '-C', `${site.data}/files`, '.']);
  // The settings are still the old ones, so the new version says which ones it needs.
  const early = await site.script('restore.sh', '--files', archive, `${site.root}/mnt/cloud/early`);
  expect(early.output).toContain('AR3MIS_JWT_SECRET');

  await appendFile(
    `${site.app}/backend/.env`,
    `AR3MIS_JWT_SECRET=${'0123456789abcdef'.repeat(4)}\nAR3MIS_PUBLIC_BASE_URL=https://cloud.localhost\n`,
  );
  const restored = await site.script('restore.sh', '--files', archive, `${site.root}/mnt/cloud/restored`);
  expect(restored, restored.output).toMatchObject({ code: 0 });
  expect(restored.output).toContain('Checked size and checksum of 4 files.');
  expect(restored.output).toContain('It is from the FastAPI version.');
});

test('accounts and files survive the upgrade', async () => {
  // The copy to go back to.
  await site.compose('stop');
  await site.asRoot('cp', '--archive', `${site.data}/postgres`, `${site.data}/postgres.before-upgrade`);

  // Starting right away changes nothing, but says what to do.
  await site.compose('up', '--detach', '--wait', 'db');
  const refused = await site.admin(['serve']);
  expect(refused.code).toBe(1);
  expect(refused.output).toContain('upgrade-legacy');

  const preview = await site.admin(['upgrade-legacy', '--verify-checksums']);
  expect(preview, preview.output).toMatchObject({ code: 0 });
  expect(preview.output).toContain('Accounts: 2. Folders: 1. Files: 4,');
  expect(preview.output).toContain('Nothing was changed');
  expect(await site.psql(OLD_TABLES)).toBe('2|5|0001_initial\n');

  const applied = await site.admin(['upgrade-legacy', '--apply', '--verify-checksums']);
  expect(applied, applied.output).toMatchObject({ code: 0 });
  expect(applied.output).toContain('The database was converted.');
  await site.compose('up', '--detach', '--wait');

  const login = await fetch(`${API}/auth/login`, {
    method: 'POST',
    headers: { 'content-type': 'application/json' },
    body: JSON.stringify({ email: 'ada@example.com', password: 'Correct-Horse-9-Battery' }),
  });
  expect(login.status).toBe(200);
  const cookie = login.headers.getSetCookie().map((value) => value.split(';')[0]).join('; ');
  const list = await (await fetch(`${API}/files?parent_id=1`, { headers: { cookie } })).json();
  const [known] = JSON.stringify(list).match(/"id":\d+[^{}]*"known\.bin"/) ?? [];
  expect(known, JSON.stringify(list)).toBeTruthy();
  const download = await fetch(`${API}/files/3/download`, { headers: { cookie } });
  expect(download.status).toBe(200);
  const content = Buffer.from(await download.arrayBuffer());
  const original = FILES['users/1/files/590f7f14-a138-492a-a196-4c2561799a1f'];
  expect(sha256(content)).toBe(sha256(original));
  console.log(`from the FastAPI version: ${content.length} bytes, SHA-256 ${sha256(content)}`);
});

test('the former database can be put back', async () => {
  await site.compose('stop');
  await site.asRoot('mv', `${site.data}/postgres`, `${site.data}/postgres.after-upgrade`);
  await site.asRoot('mv', `${site.data}/postgres.before-upgrade`, `${site.data}/postgres`);
  await site.compose('up', '--detach', '--wait', 'db');
  expect(await site.psql(OLD_TABLES)).toBe('2|5|0001_initial\n');
  expect(await site.psql(`SELECT count(*) FROM pg_tables WHERE schemaname = 'legacy_fastapi'`)).toBe('0\n');
});
