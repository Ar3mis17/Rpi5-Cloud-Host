// Starts the app. This is a file of its own because the Content-Security-Policy does not
// allow scripts inside the page. Trunk has put links to the program into the head.
const address = (selector) => document.querySelector(selector).href;

try {
  const program = await import(address("link[rel=modulepreload]"));
  await program.default({ module_or_path: address("link[rel=preload][as=fetch]") });
} catch (error) {
  console.error(error);
  const message = document.getElementById("boot-message");
  if (message) {
    message.textContent =
      "The app could not be loaded. Check your connection and reload the page. If that does not help, update your browser.";
  }
}
