// Stands in for Tailscale Funnel: takes care of HTTPS and passes everything on to programs on
// the same computer, a different one for every port. Like Tailscale, it replaces what a visitor
// claims about the own address. The tests choose the address with x-test-visitor. Runs in a
// container, see installation.js.
//
//   node tunnel.js CERTIFICATE KEY PORT:TARGET_PORT...

import { readFileSync } from 'node:fs';
import { request as forward } from 'node:http';
import { createServer } from 'node:https';

const [certificate, key, ...ports] = process.argv.slice(2);
const files = { cert: readFileSync(certificate), key: readFileSync(key) };

function pass(target, request, response) {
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
}

for (const [port, target] of ports.map((pair) => pair.split(':').map(Number))) {
  createServer(files, (request, response) => pass(target, request, response)).listen(port);
}
