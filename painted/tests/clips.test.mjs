import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { chromium } from '../../tools/browser/launch.mjs';
import { chromium as playwright } from 'playwright-core';

const work = process.argv[2];
const failures = [], pages = new Map();
const server = Bun.serve({
  hostname: '127.0.0.1',
  port: 0,
  fetch(req) {
    return new Response(pages.get(new URL(req.url).pathname), {
      headers: { 'Content-Type': 'text/html; charset=utf-8' },
    });
  },
});
const browser = await playwright.launch({ executablePath: chromium().executable, headless: true });
try {
  for (const [name, clips] of JSON.parse(readFileSync(resolve(work, 'cases.json')))) {
    try {
      pages.set(`/${name}`, readFileSync(resolve(work, name, 'index.html'), 'utf8'));
      const page = await browser.newPage({ viewport: { width: 390, height: 844 } });
      page.on('pageerror', error => console.error(error.message));
      try {
        await page.goto(`${server.url}${name}`, { waitUntil: 'load' });
        for (const [id, expected] of clips) {
          const actual = await page.evaluate(id => {
            const n = document.querySelector(`[data-testid="${id}"]`), r = n.getBoundingClientRect();
            return [r.x + n.clientLeft, r.y + n.clientTop, n.clientWidth, n.clientHeight];
          }, id);
          actual.forEach((value, i) => {
            if (!Number.isFinite(value) || Math.abs(value - expected[i]) > 0.01) {
              failures.push(`${name} ${id}[${i}]: browser=${value}, scene=${expected[i]}`);
            }
          });
        }
        console.log(`${name}: checked padding box against ClipRect within 0.01 px`);
      } finally {
        await page.close();
      }
    } catch (error) {
      failures.push(error.message);
    }
  }
} finally {
  await browser.close();
  server.stop(true);
}
assert.deepEqual(failures, []);
