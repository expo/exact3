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
async function buildPage(name, dir, args) {
  await steps.step(`${name}.build`, 'asset-backed embedding delivery', limits.build, async () => {
    child = Bun.spawn([process.execPath, ...args], {
      env: { ...process.env, GAME_WEB_DIST: dir }, stdout: 'inherit', stderr: 'inherit',
    });
    assert.equal(await child.exited, 0);
    child = undefined;
  });
}

// A sibling page adds HUD messages to the game that owns the look rows.
// Its session rejects a bake stamped with the sibling's description.
async function gardenHud(dir) {
  await buildPage('garden', dir, ['game/web/build.mjs', '--game', 'plant-life-contract-web', '--development']);
  const schema = await import(join(dir, 'schema.mjs'));
  const { encode, decode } = await import(join(dir, 'wire.mjs'));
  const { instance: { exports: wasm } } = await WebAssembly.instantiate(await readFile(join(dir, 'fixture.wasm')), {});
  const session = wasm.session_new(0, 1n);
  const put = bytes => {
    const at = wasm.allocate(session, bytes.length);
    new Uint8Array(wasm.memory.buffer, at, bytes.length).set(bytes);
  };
  try {
    const facts = await readFile(join(dir, 'assets/facts')), header = Buffer.alloc(16);
    header.writeUInt32LE(1);
    header.writeBigUInt64LE(wasm.pictures_facts(session), 4);
    header.writeUInt32LE(facts.length, 12);
    const args = { paused: false, placement: { name: 'World' }, seeded: { name: 'None' } };
    put(Buffer.concat([header, facts, encode(args, schema.argumentsShape), encode(schema.seed, 'U64')]));
    assert.equal(wasm.make(session), 0, 'the session accepts the baked description');
    put(await readFile(join(dir, 'looks')));
    assert.equal(wasm.looks(session), 0, 'the development look rows match the session');
    assert.equal(wasm.bridge_take(session, wasm.bridge_new(session, true)), 0);
    const bytes = new Uint8Array(wasm.memory.buffer, wasm.output(session), wasm.output_len(session));
    const hud = decode(bytes, schema.bridgeWire).find(row => row.name === 'hud_json');
    assert.equal(JSON.parse(decode(Uint8Array.from(hud.payload), schema.publications.hud_json)).coins, 20);
  } finally {
    wasm.session_free(session);
  }
}

try {
  await gardenHud(join(root, 'garden'));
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
    await buildPage(profile, built, ['-e', script]);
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
