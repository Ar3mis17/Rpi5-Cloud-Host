// The browser runs this next to the app, and also when the app is not open. It does two things:
//
// - When the server cannot be reached, it answers with a page that says so and offers to try
//   again. A window of an installed app has no button for that.
// - It takes files that the user shares with the installed app, see share_target in manifest.json,
//   and keeps them until the app asks for them.
//
// It stores nothing, neither the app nor files, so there is never an old version of anything.
// Browsers do not forget this program when the file is deleted. To get rid of it, replace it with
// one that calls registration.unregister().

const RECEIVE = "/receive-files";
/** Tells the app that there is something to ask for, see device.rs. */
const APP_WITH_FILES = "/dashboard?incoming=files";
/** How long the server may take to answer. Without a limit, browsers wait for minutes. */
const PATIENCE = 15_000;
/** How long files are kept for the app. After five minutes, browsers stop this program. */
const KEEP = 4 * 60_000;
/** What Caddy answers when it cannot reach whatever is behind it. */
const GATEWAY_ERRORS = [502, 503, 504];

/** What was shared last: a promise of the files, and a function to call when the app has them. */
let shared = null;

addEventListener("install", () => skipWaiting());
addEventListener("activate", (event) => event.waitUntil(clients.claim()));

addEventListener("fetch", (event) => {
  const { method, mode, url } = event.request;
  const { pathname } = new URL(url);
  // Everything that is not a page goes to the server as if this program did not exist.
  if (mode !== "navigate" || /^\/(api\/|api$|health$)/.test(pathname)) return;
  if (method === "GET") event.respondWith(page(event.request));
  if (method === "POST" && pathname === RECEIVE) {
    keep(event);
    event.respondWith(Response.redirect(APP_WITH_FILES, 303));
  }
});

async function page(request) {
  let timer;
  const tooLong = new Promise((resolve) => (timer = setTimeout(resolve, PATIENCE)));
  try {
    const response = await Promise.race([fetch(request), tooLong]);
    if (response && !GATEWAY_ERRORS.includes(response.status)) return response;
  } catch {
    // There is no connection.
  } finally {
    clearTimeout(timer);
  }
  return new Response(UNREACHABLE, {
    status: 503,
    headers: {
      "Content-Type": "text/html; charset=utf-8",
      // Browsers look for an icon, also if the page does not mention one.
      "Content-Security-Policy": "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'",
    },
  });
}

function keep(event) {
  const files = event.request.formData().then((form) => form.getAll("files"));
  const tooLate = new Promise((resolve) => setTimeout(resolve, KEEP, []));
  const handedOver = new Promise((done) => {
    // For the app, files that do not arrive are the same as none.
    shared = { files: Promise.race([files, tooLate]).catch(() => []), done };
  });
  // Without this, the browser may stop the program as soon as it has opened the app.
  event.waitUntil(Promise.race([handedOver, tooLate]));
}

addEventListener("message", (event) => {
  if (event.data === "incoming-files") event.waitUntil(handOver(event.ports[0]));
});

/** Answers with the files, or with an empty list if there are none any more. */
async function handOver(app) {
  const mine = shared;
  shared = null;
  app.postMessage((await mine?.files) ?? []);
  mine?.done();
}

const UNREACHABLE = `<!DOCTYPE html>
<html lang="en">
  <head>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <meta name="theme-color" content="#f3f8fc" media="(prefers-color-scheme: light)" />
    <meta name="theme-color" content="#0b1520" media="(prefers-color-scheme: dark)" />
    <title>Ar3mis Cloud cannot be reached</title>
    <style>
      :root { color-scheme: light dark; --page: #f3f8fc; --text: #0f1f2e; --primary: #0274b3; --on-primary: #ffffff; }
      @media (prefers-color-scheme: dark) {
        :root { --page: #0b1520; --text: #e8f0f7; --primary: #38bdf8; --on-primary: #06263a; }
      }
      body {
        max-width: 30rem;
        margin: 20vh auto 0;
        padding: 1rem;
        background: var(--page);
        color: var(--text);
        font: 1rem/1.5 system-ui, -apple-system, "Segoe UI", Roboto, "Noto Sans", sans-serif;
        text-align: center;
      }
      h1 { font-size: 1.5rem; line-height: 1.25; }
      a {
        display: inline-block;
        margin-top: 0.5rem;
        padding: 0.625rem 1.25rem;
        border-radius: 0.5rem;
        background: var(--primary);
        color: var(--on-primary);
        font-weight: 600;
        text-decoration: none;
      }
      a:focus-visible { outline: 3px solid var(--primary); outline-offset: 2px; }
    </style>
  </head>
  <body>
    <h1>Ar3mis Cloud cannot be reached</h1>
    <p>Check that this device is online. If you use Tailscale, it has to be switched on.</p>
    <p>If that does not help, the server may not be running.</p>
    <p><a href="">Try again</a></p>
  </body>
</html>
`;
