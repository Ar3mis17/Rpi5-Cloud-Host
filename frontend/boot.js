// Starts the app. This is a file of its own because the Content-Security-Policy does not
// allow scripts inside the page. Trunk puts the names of the two files into the head.
const script = document.querySelector("link[rel=modulepreload]").href;
const program = document.querySelector("meta[name=program]").content;

try {
  // The browser compiles the program while it is still arriving.
  const [{ default: start }, response] = await Promise.all([import(script), fetch(program)]);
  await start({ module_or_path: response });
} catch (error) {
  console.error(error);
  const message = document.getElementById("boot-message");
  if (message) {
    message.textContent =
      "The app could not be loaded. Check your connection and reload the page. If that does not help, update your browser.";
  }
}
