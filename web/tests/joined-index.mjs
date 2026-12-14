import assert from 'node:assert/strict';
import {join} from 'node:path';
import {suiteBrowser} from '../../tools/browser/launch.mjs';

const [original, shifted, reply, probe] = process.argv.slice(2);
const handler = probe === 'handler';
const anchor = handler ? '})(indices[0]);' : 'String(indices[1])';
const browser = await suiteBrowser('chromium');

async function read(directory) {
  const page = await browser.newPage();
  const errors = [];
  let captures = 0, requests = 0;
  page.on('pageerror', error => errors.push(error.message));
  try {
    await page.route('**/*', async route => {
      const url = new URL(route.request().url());
      if (url.href === 'https://requests.example/notes') {
        requests++;
        return route.fulfill({contentType:'application/json', body:reply});
      }
      const html = url.pathname === '/';
      if (url.origin !== 'http://127.0.0.1' || !(html || /^\/regions\/[\w-]+\.js$/.test(url.pathname))) return route.abort();
      const body = await Bun.file(join(directory, html ? 'index.html' : url.pathname.slice(1))).text();
      captures += body.split(anchor).length - 1;
      return route.fulfill({contentType:html ? 'text/html' : 'text/javascript', body});
    });
    await page.goto('http://127.0.0.1/');
    if (handler) await page.getByTestId('row-2').click();
    const values = {};
    for (const id of handler ? ['chosen'] : ['index-1','index-2']) {
      values[id] = await page.getByTestId(id).textContent();
    }
    assert.deepEqual(errors, []);
    assert.equal(requests, 1);
    if (directory === original) assert.equal(captures, 1);
    return values;
  } finally {
    await page.close();
  }
}

try {
  console.log(JSON.stringify([await read(original), await read(shifted)]));
} finally {
  await browser.browser.close();
}
