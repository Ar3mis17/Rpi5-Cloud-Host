// An installation like the one on the Raspberry Pi: compose.yaml, the scripts and the Caddy
// configuration as they are, but in a temporary directory, with ports and names of its own.
// Nothing of a real installation on the same computer is read, used or changed.

import { spawn } from 'node:child_process';
import { randomBytes } from 'node:crypto';
import { existsSync } from 'node:fs';
import { appendFile, chmod, chown, copyFile, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import os from 'node:os';
import path from 'node:path';

const REPOSITORY = path.resolve(import.meta.dirname, '../../..');
/** The finished app. Written by the setup, see build(). */
const APP = path.join(REPOSITORY, 'tests/e2e/.app');
/** The version on the Raspberry Pi. */
const CADDY_IMAGE = process.env.AR3MIS_E2E_CADDY_IMAGE ?? 'caddy:2.8.4-alpine';
const POSTGRES_IMAGE = 'postgres:17-bookworm';
const NODE_IMAGE = 'node:24-alpine';
/** Where the containers expect the modules of the tests. */
const TESTS = '/tests';

export const HOST = 'cloud.localhost';
export const HTTPS_PORT = 18443;
/** Where the ports of that name are on this computer. */
export const PORTS = { 80: 18480, 443: HTTPS_PORT, 8443: 18444 };

// Settings from the shell must not get into the test.
const environment = Object.fromEntries(
  Object.entries(process.env).filter(([name]) => !/^(AR3MIS|COMPOSE|POSTGRES)_/.test(name)),
);

/** Runs a program and returns what it wrote. Does not fail if the program does. */
function run(command, args, { cwd, input = '' } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, { cwd, env: environment });
    const output = [];
    child.stdout.on('data', (data) => output.push(data));
    child.stderr.on('data', (data) => output.push(data));
    child.on('error', reject);
    child.on('close', (code) => resolve({ code, output: Buffer.concat(output).toString() }));
    child.stdin.on('error', () => {}).end(input);
  });
}

/**
 * Docker changes the network of this computer whenever it starts or removes something. With
 * IPv6, the last change comes up to two seconds later. At each of them, Chromium drops the
 * requests that are running over HTTP/2, so this has to be over before a page is used.
 */
export function networkHasSettled() {
  return new Promise((resolve) => setTimeout(resolve, 3000));
}

async function succeed(command, args, options) {
  const { code, output } = await run(command, args, options);
  if (code !== 0) throw new Error(`${command} ${args.join(' ')} failed with ${code}:\n${output}`);
  return output;
}

export class Installation {
  constructor(name, root) {
    this.name = `ar3mis-${name}-test`;
    this.root = root;
    this.app = path.join(root, 'opt/ar3mis-cloud');
    this.data = path.join(root, 'mnt/cloud/ar3mis-cloud');
    this.backups = path.join(root, 'mnt/cloud/backups');
    this.caddy = path.join(root, 'caddy');
  }

  /** What has to be there before anything is started. `settings` replaces backend/.env. */
  static async prepare(name, { apiPort, settings }) {
    const root = await mkdtemp(path.join(os.tmpdir(), `ar3mis-${name}-`));
    await chmod(root, 0o755);
    const site = new Installation(name, root);
    await site.removeContainers();

    // Everything that a clone would have, and changes that are not committed yet.
    const listed = ['ls-files', '-z', '--cached', '--others', '--exclude-standard'];
    const files = (await succeed('git', listed, { cwd: REPOSITORY })).split('\0');
    for (const file of files.filter((file) => file && existsSync(path.join(REPOSITORY, file)))) {
      await mkdir(path.dirname(path.join(site.app, file)), { recursive: true });
      await copyFile(path.join(REPOSITORY, file), path.join(site.app, file));
    }

    // Root can give the files to the user that the API normally has, others only to themselves.
    const [uid, gid] = process.getuid() === 0 ? [1000, 1000] : [process.getuid(), process.getgid()];
    for (const directory of [`${site.data}/postgres`, `${site.data}/files`, site.backups]) {
      await mkdir(directory, { recursive: true });
    }
    await chown(`${site.data}/files`, uid, gid);

    const template = await readFile(path.join(site.app, 'backend/.env.example'), 'utf8');
    await writeFile(path.join(site.app, 'backend/.env'), settings ?? fillIn(template), { mode: 0o600 });
    await writeFile(
      path.join(site.app, '.env'),
      `COMPOSE_PROJECT_NAME=${site.name}
AR3MIS_DB_CONTAINER=${site.name}-db
AR3MIS_API_CONTAINER=${site.name}-api
AR3MIS_API_TAG=test
AR3MIS_API_PORT=${apiPort}
AR3MIS_UID=${uid}
AR3MIS_GID=${gid}
AR3MIS_DATA_DIR=${site.data}
AR3MIS_BACKUP_DIR=${site.backups}
AR3MIS_CADDY_ADDRESS=127.0.0.1:${HTTPS_PORT}
AR3MIS_CADDY_CA=${root}/root.crt
`,
    );

    const { services } = JSON.parse(await site.compose('config', '--format', 'json'));
    for (const { volumes = [] } of Object.values(services)) {
      for (const { source } of volumes) {
        if (!source.startsWith(`${root}/`)) throw new Error(`The test would use ${source}`);
      }
    }
    return site;
  }

  compose(...args) {
    return succeed('docker', ['compose', ...args], { cwd: this.app });
  }

  /** An administration command as in the README. */
  admin(args, input) {
    return run('docker', ['compose', 'run', '--rm', '--no-TTY', 'api', ...args], {
      cwd: this.app,
      input,
    });
  }

  script(name, ...args) {
    return run(path.join(this.app, 'scripts', name), args, { cwd: this.app });
  }

  /**
   * What the README does with sudo. The files of the database belong to a user that only
   * exists in its container, so whoever runs the tests may not even read them.
   */
  asRoot(...command) {
    const container = ['run', '--rm', '--volume', `${this.root}:${this.root}`, POSTGRES_IMAGE];
    return succeed('docker', [...container, ...command]);
  }

  psql(input) {
    const command = 'exec psql -U "$POSTGRES_USER" -d "$POSTGRES_DB" -qAt -v ON_ERROR_STOP=1';
    return succeed('docker', ['exec', '-i', `${this.name}-db`, 'sh', '-c', command], { input });
  }

  /** Builds what the tests install, with the commands from the README. */
  async build() {
    await this.compose('build', 'api');
    await rm(APP, { recursive: true, force: true });
    const app = ['build', '--file', 'docker/web.Dockerfile', '--target', 'files', '--output', APP, '.'];
    await succeed('docker', app, { cwd: this.app });
  }

  /**
   * Caddy with the configuration for the Raspberry Pi, and the stand-in for Vercel. `sites` are
   * other websites on the same computer, by the name of their file.
   */
  async startCaddy(settings = {}, sites = {}) {
    await this.removeWebServers();
    await rm(`${this.root}/sites`, { recursive: true, force: true });
    await mkdir(`${this.root}/sites`);
    for (const [name, content] of Object.entries(sites)) {
      await writeFile(`${this.root}/sites/${name}`, content);
    }
    const values = {
      AR3MIS_SITE_ADDRESS: `https://${HOST}`,
      AR3MIS_TLS: 'internal',
      AR3MIS_VERCEL_URL: 'http://localhost:3000',
      AR3MIS_API_UPSTREAM: `${this.name}-api:8000`,
      ...settings,
    };
    const file = path.join(this.root, 'ar3mis.env');
    await writeFile(file, Object.entries(values).map((pair) => `${pair.join('=')}\n`).join(''));
    await succeed('docker', [
      ...['run', '--detach', '--name', `${this.name}-caddy`, '--env-file', file],
      ...['--network', `${this.name}_ar3mis-cloud-internal`],
      ...Object.entries(PORTS).flatMap(([port, here]) => ['--publish', `127.0.0.1:${here}:${port}`]),
      ...['--volume', `${this.app}/caddy/config/Caddyfile:/etc/caddy/Caddyfile:ro`],
      ...['--volume', `${this.app}/caddy/config/app.caddy:/etc/caddy/app.caddy:ro`],
      ...['--volume', `${this.root}/sites:/etc/caddy/sites:ro`],
      ...['--volume', `${APP}:/var/www/ar3mis-cloud:ro`],
      ...['--tmpfs', '/var/caddy', '--tmpfs', '/var/log/caddy'],
      CADDY_IMAGE,
    ]);
    await succeed('docker', [
      ...['run', '--detach', '--name', `${this.name}-vercel`],
      ...['--network', `container:${this.name}-caddy`],
      ...['--volume', `${REPOSITORY}/tests/e2e:${TESTS}:ro`, '--volume', `${APP}:/app:ro`],
      ...['--volume', `${this.app}/frontend/vercel.json:/vercel.json:ro`],
      ...[NODE_IMAGE, 'node', `${TESTS}/production/vercel.js`, '/vercel.json', '/app', '3000'],
    ]);
    const isTunnel = settings.AR3MIS_HTTPS === 'tunnel';
    if (isTunnel) await this.startTunnel();
    const isReady = async () => {
      if (isTunnel) return (await this.get('/', { port: 8443 })).status === 200;
      const authority = '/var/caddy/pki/authorities/local/root.crt';
      const { code, output } = await run('docker', ['exec', `${this.name}-caddy`, 'cat', authority]);
      if (code !== 0) return false;
      await writeFile(`${this.root}/root.crt`, output);
      return (await this.get('/')).status === 200;
    };
    const deadline = Date.now() + 20_000;
    while (!(await isReady())) {
      if (Date.now() > deadline) {
        throw new Error((await this.logs('caddy')) + (await this.logs('vercel')));
      }
      await new Promise((resolve) => setTimeout(resolve, 200));
    }
  }

  /** With another app at the usual port of the same name, and Caddy at a second one. */
  async startTunnel() {
    const [certificate, key] = [`${this.root}/root.crt`, `${this.root}/tunnel.key`];
    await succeed('openssl', [
      ...['req', '-x509', '-newkey', 'rsa:2048', '-nodes', '-days', '2', '-subj', `/CN=${HOST}`],
      ...['-addext', `subjectAltName=DNS:${HOST}`, '-keyout', key, '-out', certificate],
    ]);
    await chmod(key, 0o644);
    await succeed('docker', [
      ...['run', '--detach', '--name', `${this.name}-tunnel`],
      ...['--network', `container:${this.name}-caddy`],
      ...['--volume', `${REPOSITORY}/tests/e2e:${TESTS}:ro`, '--volume', `${this.root}:/tunnel:ro`],
      ...[NODE_IMAGE, 'node', `${TESTS}/production/tunnel.js`],
      ...['/tunnel/root.crt', '/tunnel/tunnel.key', '443:3001', '8443:8090'],
    ]);
  }

  removeWebServers() {
    const names = ['tunnel', 'vercel', 'caddy'].map((part) => `${this.name}-${part}`);
    return succeed('docker', ['rm', '--force', ...names]);
  }

  /** What another container in the same network gets from Caddy, without the tunnel. */
  direct(address) {
    const command = ['wget', '-q', '-T', '3', '-O', '-', `http://${this.name}-caddy${address}`];
    const network = `${this.name}_ar3mis-cloud-internal`;
    return run('docker', ['run', '--rm', '--network', network, CADDY_IMAGE, ...command]);
  }

  async logs(part) {
    return (await run('docker', ['logs', `${this.name}-${part}`])).output;
  }

  accessLog() {
    return succeed('docker', ['exec', `${this.name}-caddy`, 'cat', '/var/log/caddy/access.log']);
  }

  /** A request through Caddy, with a certificate that has to be valid. */
  async get(address, { port = 443, method = 'GET', headers = {}, body } = {}) {
    const url = new URL(address, port === 80 ? `http://${HOST}` : `https://${HOST}:${port}`);
    const { output } = await run('curl', [
      ...['--silent', '--show-error', '--include', '--max-time', '15', '--http1.1'],
      ...['--noproxy', '*'],
      ...(method === 'HEAD' ? ['--head'] : ['--request', method]),
      ...['--cacert', `${this.root}/root.crt`, '--connect-to', `::127.0.0.1:${PORTS[port]}`],
      ...Object.entries(headers).flatMap((header) => ['--header', header.join(': ')]),
      ...(body === undefined ? [] : ['--data-binary', body]),
      url.href,
    ]);
    const [head, ...content] = output.split('\r\n\r\n');
    const [status, ...lines] = head.split('\r\n');
    const received = new Headers(
      lines.map((line) => [line.slice(0, line.indexOf(':')), line.slice(line.indexOf(':') + 1)]),
    );
    return {
      status: Number(status.split(' ')[1]),
      // One that is there twice gets both values here, so it is noticed.
      headers: Object.fromEntries(received),
      body: content.join('\r\n\r\n'),
    };
  }

  async set(name, value, file = '.env') {
    await appendFile(path.join(this.app, file), `${name}=${value}\n`);
  }

  async removeContainers() {
    const names = ['tunnel', 'vercel', 'caddy', 'api', 'db'].map((part) => `${this.name}-${part}`);
    await succeed('docker', ['rm', '--force', '--volumes', ...names]);
    await run('docker', ['network', 'rm', `${this.name}_ar3mis-cloud-internal`]);
  }

  async remove() {
    if (process.env.AR3MIS_E2E_KEEP === '1') {
      console.log(`${this.name} is still running. Its files are in ${this.root}`);
      return;
    }
    await this.removeContainers();
    await this.asRoot('rm', '-rf', `${this.root}/mnt`);
    await rm(this.root, { recursive: true });
  }
}

/** The settings as the README says, with what only the owner of the server can know. */
function fillIn(template) {
  const values = {
    POSTGRES_PASSWORD: randomBytes(32).toString('hex'),
    AR3MIS_JWT_SECRET: randomBytes(32).toString('hex'),
    AR3MIS_PUBLIC_BASE_URL: `https://${HOST}`,
  };
  for (const [name, value] of Object.entries(values)) {
    const line = new RegExp(`^${name}=.*$`, 'm');
    if (!line.test(template)) throw new Error(`${name} is missing in backend/.env.example`);
    template = template.replace(line, `${name}=${value}`);
  }
  // Small, so that a small file has several chunks.
  return `${template}\nAR3MIS_UPLOAD_CHUNK_SIZE_MB=1\n`;
}
