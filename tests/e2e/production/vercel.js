// Stands in for Vercel: serves a directory according to a vercel.json, which the package that
// Vercel uses itself translates into routes. Runs in a container without anything else, see
// installation.js.
//
//   node vercel.js VERCEL.JSON DIRECTORY PORT

import { getTransformedRoutes } from '@vercel/routing-utils';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import path from 'node:path';

const [config, directory, port] = process.argv.slice(2);
const { headers, redirects, rewrites } = JSON.parse(await readFile(config, 'utf8'));
const { routes, error } = getTransformedRoutes({ headers, redirects, rewrites });
if (error) throw new Error(error.message);

const TYPES = {
  '.css': 'text/css; charset=utf-8',
  '.html': 'text/html; charset=utf-8',
  '.js': 'application/javascript; charset=utf-8',
  '.json': 'application/json; charset=utf-8',
  '.png': 'image/png',
  '.svg': 'image/svg+xml',
  '.wasm': 'application/wasm',
};

async function file(pathname) {
  const name = pathname.endsWith('/') ? `${pathname}index.html` : pathname;
  try {
    const content = await readFile(path.join(directory, path.normalize(name)));
    return { content, type: TYPES[path.extname(name)] ?? 'application/octet-stream' };
  } catch {
    return null;
  }
}

async function answer(request) {
  const { pathname } = new URL(request.url, 'http://localhost');
  // Vercel only knows its own names, and has no business with the session.
  if (request.headers.host !== 'localhost') return { status: 404, text: 'DEPLOYMENT_NOT_FOUND' };
  if (request.headers.cookie) return { status: 500, text: 'The proxy sent cookies.' };

  const collected = {};
  for (const route of routes) {
    if (route.handle === 'filesystem') {
      const found = await file(pathname);
      if (found) return { status: 200, headers: collected, ...found };
    } else if (route.src && new RegExp(route.src).test(pathname)) {
      Object.assign(collected, route.headers);
      if (route.status) return { status: route.status, headers: collected, text: 'Redirecting...' };
      const found = route.dest && (await file(route.dest));
      if (found) return { status: 200, headers: collected, ...found };
    }
  }
  return { status: 404, headers: collected, text: 'The page could not be found\n\nNOT_FOUND\n' };
}

createServer(async (request, response) => {
  const { status, headers: own = {}, text, content = text, type = 'text/plain' } = await answer(request);
  response.writeHead(status, {
    ...own,
    'content-type': type,
    server: 'Vercel',
    'strict-transport-security': 'max-age=63072000; includeSubDomains; preload',
  });
  response.end(request.method === 'HEAD' ? undefined : content);
}).listen(Number(port));
