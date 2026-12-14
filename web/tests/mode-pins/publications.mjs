import { expect } from 'bun:test';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';

export function modePublications(prebuilt) {
  const published = new Map();
  const directory = prebuilt ?? mkdtempSync(join(tmpdir(), 'exact-mode-pins-'));
  const server = Bun.serve({
    hostname: '127.0.0.1', port: 0,
    async fetch(request) {
      const { pathname: path, searchParams } = new URL(request.url);
      if (path === '/away') return new Response('<link rel="icon" href="data:,">Left the app', { headers: { 'content-type': 'text/html' } });
      const fixture = searchParams.get('fixture') ?? request.headers.get('x-mode-fixture') ?? '';
      const entry = join(directory, fixture, path);
      const asset = Bun.file(entry);
      const file = !path.endsWith('/') && await asset.exists() ? asset : Bun.file(join(entry, 'index.html'));
      return await file.exists() ? new Response(file, { headers: { 'cache-control': 'no-store' } }) : new Response('Missing fixture', { status: 404 });
    },
  });

  function publish(filter, ignored = true, target = ['--test', 'mode_pins']) {
    if (prebuilt && ignored) return;
    if (!published.has(filter)) {
      const flags = ignored ? ['--', '--ignored'] : [];
      const cargo = Bun.spawn(['cargo', 'test', '-p', 'exact-static-web', ...target, filter, ...flags], {
        env: { ...process.env, CARGO_INCREMENTAL: '0', EXACT_MODE_PINS_OUT: directory },
        stdout: 'inherit', stderr: 'inherit',
      });
      published.set(filter, cargo.exited.then(code => expect(code).toBe(0)));
    }
    return published.get(filter);
  }

  function close() {
    server.stop(true);
    if (!prebuilt) rmSync(directory, { recursive: true, force: true });
  }
  return { directory, server, publish, close };
}

export async function inBrowsers(run) {
  const failures = [];
  for (const name of ['chromium', 'firefox']) {
    const browser = await suiteBrowser(name, name === 'chromium' ? { needs: ['bfcache'] } : {});
    try {
      await run(browser, name);
    } catch (error) {
      failures.push(name + ': ' + error.stack);
    } finally {
      await browser.close();
    }
  }
  expect(failures).toEqual([]);
}
