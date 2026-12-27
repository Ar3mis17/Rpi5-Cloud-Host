// The disposable copy of the platform that the tests run against: compose.local.yaml under
// a project name of its own, with its own containers, volumes and ports.

import { execFile } from 'node:child_process';
import path from 'node:path';
import { promisify } from 'node:util';

const run = promisify(execFile);
const root = path.resolve(import.meta.dirname, '../..');

const PORT = process.env.AR3MIS_E2E_PORT ?? '18180';
const MAIL_PORT = process.env.AR3MIS_E2E_MAIL_PORT ?? '18125';
export const BASE_URL = `http://localhost:${PORT}`;
export const MAIL_URL = `http://localhost:${MAIL_PORT}`;

export async function compose(...args) {
  const files = ['compose.local.yaml', 'tests/e2e/compose.e2e.yaml'];
  const { stdout } = await run(
    'docker',
    ['compose', '--project-name', 'ar3mis-e2e', ...files.flatMap((file) => ['--file', file]), ...args],
    {
      cwd: root,
      env: { ...process.env, AR3MIS_LOCAL_PORT: PORT, AR3MIS_LOCAL_MAIL_PORT: MAIL_PORT },
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  return stdout;
}

/** Runs a query in the test database and returns the first column of every row. */
export async function sql(query) {
  const psql = ['psql', '-U', 'ar3mis_local', '-d', 'ar3mis_local', '-v', 'ON_ERROR_STOP=1', '-Atc'];
  const output = await compose('exec', '-T', 'db', ...psql, query);
  return output.split('\n').filter(Boolean);
}
