import { assertBunVersion } from '../../../web/bun-pin.mjs';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { join } from 'node:path';
import { ownedDirectory, runCommand } from '../../../scripts/check-resources.mjs';
import { call } from '../../../web/tests/browser.mjs';
import { assertPresented, checkPage } from '../../../web/tests/page.mjs';
import { histories } from '../tests/support/pins.mjs';
import { runWasm } from '../tests/wasm.mjs';

assertBunVersion();

async function check(browser, origin, profile, directory, owner) {
  const path = join(await ownedDirectory(owner).ready, 'island.save');
  await runCommand(owner, ['cargo', 'run', '--offline', '--quiet', '--manifest-path', 'game/Cargo.toml',
    '-p', 'exact-game-lantern-isle', '--example', 'isle_save', '--', path]);
  const native = new Uint8Array(await readFile(path));
  const wasm = await runWasm(await readFile(join(directory, 'fixture.wasm')));
  assert.deepEqual(wasm, native, 'native and WebAssembly tick 60 saves');
  const start = async () => {
    const page = await browser.newPage();
    await page.goto(`${origin}/index.html?held`);
    const state = () => call(page, 'state');
    const ready = await state();
    assert.equal(ready.ready, true);
    assert.deepEqual(ready.heightsUm, [375000, 1437500, 2250000, 1389927]);
    assert.equal(await page.locator('output').textContent(), 'Three lanterns on the seeded island');
    return {
      page, state, advance: n => call(page, 'advance', n), save: () => call(page, 'save'),
      load: bytes => call(page, 'load', bytes), close: () => page.close(),
    };
  };
  const endpoint = await histories(start, async ({ page, state }, mode) => {
    const landed = (await state()).heightsUm[3];
    assert.ok(Math.abs(landed - 639927) < 100, `${profile} ${mode} rest height ${landed} µm`);
    const picture = await call(page, 'draw', 1);
    assert.equal(Number(picture.report.tick), 60);
    for (const [x, y] of [[312, 254], [479, 237], [667, 218], [366, 307]]) {
      await assertPresented(page, picture, {
        box: { x, y, width: 4, height: 4 }, rgb: [255, 181, 31], tolerance: 28,
      }, `${profile} ${mode} lantern at ${x},${y}`);
    }
    const box = { x: 437, y: 236, width: 32, height: 27 };
    await assertPresented(page, picture, { box, rgb: [86, 44, 18], tolerance: 3, share: 0.2 }, `${profile} ${mode} crate brace`);
    await assertPresented(page, picture, { box, rgb: [202, 133, 58], tolerance: 3, share: 0.1 }, `${profile} ${mode} crate boards`);
  });
  assert.deepEqual(Uint8Array.from(endpoint), native, 'native and browser tick 60 saves');
}
await checkPage('lantern-isle', { check });
