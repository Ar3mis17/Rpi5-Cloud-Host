import { compose } from './stack.js';

/**
 * Starts the stack from nothing and removes it afterwards. For another run against the same
 * images, set AR3MIS_E2E_BUILD=0. To look around when the tests are done, set
 * AR3MIS_E2E_KEEP=1.
 */
export default async function setup() {
  // The next command deletes the data of the project. This makes sure that it can only be
  // data of an earlier test run, whatever happens to the Compose files.
  const { services } = JSON.parse(await compose('config', '--format', 'json'));
  for (const [name, { volumes = [] }] of Object.entries(services)) {
    const mount = volumes.find(({ type }) => type !== 'volume');
    if (mount) {
      throw new Error(`${name} uses ${mount.source}. Tests only run with volumes of their own.`);
    }
  }
  await compose('down', '--volumes');

  const build = process.env.AR3MIS_E2E_BUILD === '0' ? [] : ['--build'];
  await compose('up', ...build, '--detach', '--wait');

  return async () => {
    if (process.env.AR3MIS_E2E_KEEP !== '1') await compose('down', '--volumes');
  };
}
