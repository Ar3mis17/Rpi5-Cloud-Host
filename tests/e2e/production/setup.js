import { Installation } from './installation.js';

/**
 * Builds the images once, before the time limits of the tests apply: the first time, this
 * takes several minutes. To use the images of the run before, set AR3MIS_E2E_BUILD=0.
 */
export default async function setup() {
  if (process.env.AR3MIS_E2E_BUILD === '0') return;
  const site = await Installation.prepare('build', { apiPort: 18402 });
  try {
    await site.build();
  } finally {
    await site.remove();
  }
}
