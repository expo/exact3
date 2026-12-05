// The bar table read by `navigation/routes.js` in the browser the session tests use: each row is
// a document the Rust renderer wrote with its marks taken off, and the kernel's reading of it
// (host/web/src/document_bars_tests.rs prints both). The script marks the same headers
// `data-exact-bar` and gives the same route title as `Kernel::route_bar`, or differs as the row
// says and why.
import { test, expect } from 'bun:test';
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';

const ROOT = resolve(import.meta.dir, '../../..');
const NAME = 'host::document::bars::tests::the_renderer_marks_and_titles_each_bar_as_the_kernel_projects_it';

/** The table's rows, as the Rust test prints them. */
async function rows() {
  const run = Bun.spawn(['cargo', 'test', '-p', 'exact-web', '--lib', NAME, '--', '--exact', '--nocapture'], {
    cwd: ROOT, stdout: 'pipe', stderr: 'pipe',
  });
  const [status, stdout, stderr] = await Promise.all([run.exited, new Response(run.stdout).text(), new Response(run.stderr).text()]);
  const rows = stdout.split('\n').filter(l => l.startsWith('bar-table ')).map(l => JSON.parse(l.slice('bar-table '.length)));
  if (!rows.length) throw new Error(`no rows (status ${status}): ${stderr.slice(-2000)}`);
  return rows;
}

test('the script marks and titles each bar as the kernel projects it', async () => {
  const table = await rows();
  const server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(req) {
    const path = new URL(req.url).pathname;
    if (path.startsWith('/navigation/') && path.endsWith('.js')) {
      return new Response(readFileSync(resolve(ROOT, 'host/web', path.slice(1))), { headers: { 'content-type': 'text/javascript' } });
    }
    return new Response('<!doctype html><html><head><title>App</title></head><body><div id="exact-root"></div></body></html>', { headers: { 'content-type': 'text/html' } });
  } });
  const suite = await suiteBrowser('chromium', { timeout: 10000 });
  const wrong = [];
  try {
    for (const row of table) {
      const page = await suite.newPage();
      await page.goto(server.url.href);
      const read = await page.evaluate(async (html) => {
        const root = document.getElementById('exact-root');
        root.innerHTML = html;
        for (const el of root.querySelectorAll('[data-exact-bar]')) el.removeAttribute('data-exact-bar');
        const { markBars, routeTitle } = await import('/navigation/projection.js');
        markBars(root);
        return {
          marks: [...root.querySelectorAll('[data-exact-bar]')].map(el => el.getAttribute('data-testid')).sort(),
          title: routeTitle(root) ?? '',
        };
      }, row.html);
      await page.close();
      const same = JSON.stringify(read) === JSON.stringify({ marks: row.marks, title: row.title });
      if (same === !!row.differs) wrong.push(`${row.name}: script ${JSON.stringify(read)}, kernel ${JSON.stringify({ marks: row.marks, title: row.title })}, meant to differ: ${row.differs}`);
    }
  } finally {
    await suite.close?.();
    server.stop(true);
  }
  expect(wrong).toEqual([]);
}, 300000);
