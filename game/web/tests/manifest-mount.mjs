import { assertBunVersion } from '../bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, copyFile, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, dirname, resolve } from 'node:path';
const { chromium } = await import('../../../tools/browser/launch.mjs');
import { serve } from '../build.mjs';
import { Steps, limits } from './steps.mjs';

const steps = new Steps(''), root = await mkdtemp(join(tmpdir(), 'exact-manifest-mount-'));
let server, child;
try {
  const results = {};
  for (const [profile, flags] of Object.entries({ development: ['--development'], nightly: [], stable: ['--toolchain', 'stable'] })) {
    const built = join(root, 'built'), served = join(root, 'served');
    const script = `
      import { mock } from 'bun:test';
      const path = ${JSON.stringify(resolve('game/web/pages.mjs'))};
      const pages = await import(path), page = await pages.selectGame(['--game', 'easel']);
      mock.module(path, () => ({ ...pages, selectGame: async () => ({ ...page, embed: { html: page.html } }) }));
      const { build } = await import(${JSON.stringify(resolve('game/web/build.mjs'))});
      await build(['--game', 'easel', ...${JSON.stringify(flags)}]);
    `;
    await steps.step(`${profile}.build`, 'asset-backed embedding delivery', limits.build, async () => {
      child = Bun.spawn([process.execPath, '-e', script], { env: { ...process.env, GAME_WEB_DIST: built }, stdout: 'inherit', stderr: 'inherit' });
      assert.equal(await child.exited, 0); child = undefined;
    });
    const manifest = JSON.parse(await readFile(join(built, 'bridge.json')));
    assert.equal(manifest.command, undefined, 'the asset-only mount has no message bridge');
    assert(manifest.files.includes('assets/facts') && manifest.files.includes('assets/catalogue'));
    await rm(served, { recursive: true, force: true });
    for (const file of manifest.files) { assert(!file.startsWith('/') && !file.split('/').includes('..')); await mkdir(dirname(join(served, file)), { recursive: true }); await copyFile(join(built, file), join(served, file)); }
    const fetched = [];
    server = serve(0, served, path => {
      if (path === '/mount') return new Response('<!doctype html><canvas style="width:320px;height:240px"></canvas>', { headers: { 'Content-Type': 'text/html' } });
      fetched.push(path.slice(1));
    });
    const selected = chromium({ needs: ['gpu'] }); assert(!selected.unavailable, selected.unavailable);
    const browser = await steps.launch(selected.executable, profile), page = await browser.newPage();
    await page.goto(`http://127.0.0.1:${server.port}/mount`);
    assert.equal(await page.evaluate(async () => {
      const { mount } = await import('./embed.mjs');
      window.world = mount(document.querySelector('canvas'), { held: true });
      return window.world.ready;
    }), true);
    assert(fetched.includes('assets/facts') && fetched.includes('assets/catalogue'));
    assert(fetched.filter(path => path !== 'favicon.ico').every(path => manifest.files.includes(path)));
    await page.evaluate(() => window.world.close());
    await rm(join(served, 'assets/facts'));
    await page.goto(`http://127.0.0.1:${server.port}/mount`);
    const refusal = await page.evaluate(async () => {
      const { mount } = await import('./embed.mjs');
      const game = mount(document.querySelector('canvas'), { held: true });
      try { await game.ready; return 'accepted'; }
      catch (error) { return String(error); }
      finally { game.close(); }
    });
    assert.notEqual(refusal, 'accepted', 'omitting a fetched asset refuses the same mount');
    results[profile] = { listed: manifest.files.length, fetched: fetched.length, ready: true };
    await steps.close(profile); server.stop(true); server = null;
  }
  console.log(JSON.stringify({ status: 'PASS', manifestMount: results }));
} finally {
  if (child) { if (child.exitCode === null) child.kill('SIGKILL'); await child.exited; }
  if (steps.child || steps.directory) await steps.close('cleanup');
  server?.stop(true); await rm(root, { recursive: true, force: true });
}
