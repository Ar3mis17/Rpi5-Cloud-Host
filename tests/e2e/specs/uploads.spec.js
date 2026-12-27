import { truncate, writeFile } from 'node:fs/promises';
import { compose } from '../stack.js';
import { CHUNK, expect, file, sha256, test } from '../support.js';

test('files come back exactly as they were', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  const files = [
    file('Übersicht "final" 100% & #1.txt', 5000, 'text/plain'),
    file('写真 📷.jpg', CHUNK, 'image/jpeg'),
    file('page.html', 100, 'text/html'),
    file('no extension', CHUNK + 1),
    file('empty.txt', 0, 'text/plain'),
  ];
  await ada.upload(...files);
  await expect(ada.uploads.getByRole('status')).toHaveText('5 files stored on the server');
  for (const { name, buffer } of files) {
    const saved = await ada.download(ada.button(`Download ${name}`));
    // Browsers replace what is a problem on some computers, Firefox also the percent sign.
    const saveable = (text) => text.replaceAll(/["%]/g, '_');
    expect(saveable(saved.name)).toBe(saveable(name));
    expect(sha256(saved.content)).toBe(sha256(buffer));
  }
});

test('a taken name is noticed and both files can be kept', async ({ visitor }) => {
  const ada = await visitor('ada');
  ada.tolerate(/status of 409/);
  await ada.register();
  const [first, second] = [file('photo.jpg', 1000), file('photo.jpg', 2000)];
  await ada.upload(first);
  await ada.button('Clear finished').click();
  await ada.choose(second);
  await expect(ada.uploads).toContainText('There already is an item with this name');
  await ada.button('Keep both').click();
  await expect(ada.row('photo (1).jpg')).toBeVisible();
  for (const [name, { buffer }] of [
    ['photo.jpg', first],
    ['photo (1).jpg', second],
  ]) {
    const saved = await ada.download(ada.button(`Download ${name}`));
    expect(sha256(saved.content)).toBe(sha256(buffer));
  }
});

test('pause, resume and cancel', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  // Holds the second chunk back, so that there is time to press the buttons.
  let release;
  let held = new Promise((resolve) => (release = resolve));
  await ada.page.route(/chunk_number=2\b/, async (route) => {
    await held;
    await route.continue().catch(() => {});
  });
  ada.tolerate(/net::ERR_/);
  const video = file('video.mp4', 3 * CHUNK);
  await ada.choose(video);
  await expect(ada.uploads).toContainText('1.0 MB of 3.0 MB');
  await ada.button('Pause the upload of video.mp4').click();
  await expect(ada.uploads).toContainText('1.0 MB of 3.0 MB · Paused');
  release();
  await ada.button('Resume the upload of video.mp4').click();
  await expect(ada.row('video.mp4')).toBeVisible();
  const saved = await ada.download(ada.button('Download video.mp4'));
  expect(sha256(saved.content)).toBe(sha256(video.buffer));

  held = new Promise(() => {});
  await ada.choose(file('other.mp4', 3 * CHUNK));
  await expect(ada.uploads).toContainText('1.0 MB of 3.0 MB');
  await ada.button('Cancel the upload of other.mp4').click();
  await expect(ada.uploads).not.toContainText('other.mp4');
  await ada.page.reload();
  await expect(ada.usage).toContainText('3.0 MB of');
  await expect(ada.usage).not.toContainText('reserved');
  await expect(ada.uploads).toBeHidden();
  await expect(ada.row('other.mp4')).toBeHidden();
});

test('a long upload outlives the access token', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  ada.tolerate(/status of 401/);
  // Without its cookie, the browser sends a complete chunk before it learns that it has to
  // renew the session. The upload must not mistake this for a lost connection.
  const phases = [];
  await ada.page.exposeFunction('recordPhase', (text) => phases.push(text));
  await ada.page.evaluate(() => {
    new MutationObserver(() => {
      const upload = document.querySelector('.uploads .description .muted');
      if (upload) window.recordPhase(upload.textContent);
    }).observe(document.body, { childList: true, characterData: true, subtree: true });
  });
  let losses = 0;
  await ada.page.route(/chunk_number=[24]\b/, async (route) => {
    // Only the first attempt: the second one comes with the new token.
    if (losses < Number(/chunk_number=(\d)/.exec(route.request().url())[1]) / 2) {
      losses += 1;
      await ada.loseAccess();
    }
    await route.continue();
  });
  const original = file('backup.tar', 5 * CHUNK + 1);
  await ada.upload(original);
  expect(losses).toBe(2);
  expect(phases.filter((text) => text.includes('Connection lost'))).toEqual([]);
  const saved = await ada.download(ada.button('Download backup.tar'));
  expect(sha256(saved.content)).toBe(sha256(original.buffer));
});

test('what does not fit is refused before it is sent', async ({ visitor }, testInfo) => {
  const ada = await visitor('ada');
  await ada.register();
  await compose('exec', '-T', 'api', 'ar3mis-cloud', 'set-quota', '--email', ada.email, '--quota-gb', '1');
  const path = testInfo.outputPath('huge.img');
  await writeFile(path, '');
  await truncate(path, 1.5 * 1024 ** 3);
  ada.tolerate(/status of 413/);
  const chunks = [];
  ada.page.on('request', (request) => {
    if (request.url().includes('chunk_number')) chunks.push(request.url());
  });
  await ada.field('Upload files').setInputFiles(path);
  await expect(ada.uploads).toContainText(
    'This file needs 1.5 GB, but only 1 GB of your storage are free.',
  );
  expect(chunks).toEqual([]);
  await ada.button('Cancel the upload of huge.img').click();
  await expect(ada.uploads).toBeHidden();
});

test('files can be dropped into a folder', async ({ visitor }) => {
  const ada = await visitor('ada');
  await ada.register();
  await ada.createFolder('Inbox');
  await ada.openFolder('Inbox');
  const data = await ada.page.evaluateHandle(() => {
    const transfer = new DataTransfer();
    transfer.items.add(new File(['dropped'], 'dropped.txt', { type: 'text/plain' }));
    return transfer;
  });
  await ada.page.locator('.folder').dispatchEvent('drop', { dataTransfer: data });
  await expect(ada.row('dropped.txt')).toBeVisible();
  const saved = await ada.download(ada.button('Download dropped.txt'));
  expect(saved.content.toString()).toBe('dropped');
});
