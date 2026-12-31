// Starts the app. This is a file of its own because the Content-Security-Policy does not
// allow scripts inside the page. Trunk puts the names of the two files into the head.
const script = document.querySelector("link[rel=modulepreload]").href;
const program = document.querySelector("meta[name=program]").content;
// Only there if vercel-build.sh was told where the server is.
const server = document.querySelector("meta[name=server]")?.content;

// Browsers that can install the app say so once, possibly before it runs. See device.rs.
addEventListener("beforeinstallprompt", (event) => (window.installOffer = event));

function say(text) {
  // The app removes this as soon as it runs.
  const message = document.getElementById("boot-message");
  if (message) message.textContent = text;
}

if (server && location.hostname.endsWith(".vercel.app")) {
  // Vercel only has the app. Everything else is at the address of the server.
  say("Opening your server… If it does not appear, this device cannot reach it, for example because Tailscale is switched off.");
  location.replace(server + location.pathname + location.search + location.hash);
} else {
  try {
    // The browser compiles the program while it is still arriving.
    const [{ default: start }, response] = await Promise.all([import(script), fetch(program)]);
    await start({ module_or_path: response });
  } catch (error) {
    console.error(error);
    say("The app could not be loaded. Check your connection and reload the page. If that does not help, update your browser.");
    // The window of an installed app has no button for this.
    document.getElementById("boot-reload")?.removeAttribute("hidden");
  }
  // The app does not depend on it, and browsers do not have it without HTTPS.
  navigator.serviceWorker?.register("/sw.js").catch(console.warn);
}
