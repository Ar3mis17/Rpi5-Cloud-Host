// Stands in for Tailscale Funnel: takes care of HTTPS and passes everything on to Caddy on the
// same computer. Like Tailscale, it replaces what a visitor claims about the own address.
// The tests choose the address with x-test-visitor. Runs in a container, see installation.js.
//
//   node tunnel.js CERTIFICATE KEY PORT TARGET_PORT

import { readFileSync } from 'node:fs';
import { request as forward } from 'node:http';
import { createServer } from 'node:https';

const [cert, key, port, target] = process.argv.slice(2);

createServer({ cert: readFileSync(cert), key: readFileSync(key) }, (request, response) => {
  const { 'x-test-visitor': visitor = '203.0.113.1', ...headers } = request.headers;
  Object.assign(headers, {
    'x-forwarded-for': visitor,
    'x-forwarded-host': headers.host,
    'x-forwarded-proto': 'https',
  });
  const options = { host: '127.0.0.1', port: target, method: request.method, path: request.url, headers };
  const passed = forward(options, (answer) => {
    response.writeHead(answer.statusCode, answer.headers);
    answer.pipe(response);
  });
  passed.on('error', () => response.destroy());
  request.pipe(passed);
}).listen(Number(port));
