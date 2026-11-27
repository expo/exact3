import assert from 'node:assert/strict';
import { call, frames, picture } from './browser.mjs';

export async function roundChecks(browser, origin, aborts) {
  const stopped = aborts ? /E0003: the game stopped; run the development build to read why/ : /E0001: game panicked/;
  const results = [];
  const check = async (name, run) => {
    const page = await browser.newPage({ viewport: { width: 800, height: 800 } });
    try {
      await page.goto(`${origin}/check/index.html?held&rest`); await page.evaluate(() => window.game);
      const measured = await run(page); results.push({ name, status: 'PASS', measured });
    } catch (e) { results.push({ name, status: 'FAIL', reason: String(e).split('\n')[0] }); }
    finally { await page.close(); }
  };
  await check('encoder-module', async page => {
    const error = await page.evaluate(async () => {
      const { bindEncoder } = await import('/worker.mjs');
      const raw = await (await navigator.gpu.requestAdapter()).requestDevice();
      try {
        const fake = { memory: new WebAssembly.Memory({ initial: 1 }) };
        for (const k of ['frame', 'output', 'output_len', 'output_arena_len', 'output_staged']) fake[k] = () => 0;
        try { bindEncoder(raw, fake, 1); return ''; } catch (e) { return String(e); }
      } finally { raw.destroy(); }
    });
    assert.match(error, /encoder module/, 'plain functions cannot mint encoder tokens');
  });
  await check('encoder-pointer', async page => {
    const error = await page.evaluate(async () => {
      const { bindEncoder } = await import('/worker.mjs');
      const module = await WebAssembly.compileStreaming(fetch('/fixture.wasm'));
      const foreign = new WebAssembly.Instance(module).exports.session_new(1, 1n);
      const raw = await (await navigator.gpu.requestAdapter()).requestDevice();
      try { bindEncoder(raw, module, { pointer: foreign }); return ''; }
      catch (e) { return String(e); } finally { raw.destroy(); }
    });
    assert.match(error, /foreign encoder pointer/, 'caller cannot choose an encoder pointer');
  });
  await check('staged-growth', async page => {
    await page.locator('canvas').evaluate(c => { c.style.width = '408px'; c.style.height = '340px'; });
    await frames(page, 3); await call(page, 'barrier');
    await call(page, 'growNext');
    await picture(page, await call(page, 'draw', 1));
    const counts = await call(page, 'stats');
    assert(counts.grows > 0, 'allocator grows wasm memory before poll');
    return { grows: counts.grows };
  });
  await check('rate', async page => {
    await page.goto(`${origin}/check/index.html?held`); await page.evaluate(() => window.game);
    const result = await call(page, 'rate');
    assert(Math.abs(result.ticks - 120) <= 1, `elapsed clock: ${result.ticks} ticks for 240 callbacks`);
    assert.equal(result.callbacks, 240);
    assert(result.stallTicks <= result.cap, 'live backlog cap');
    return result;
  });
  await check('wake-rate', async page => {
    assert.deepEqual(await call(page, 'wakeTick'), { ticks: 1, callbacks: 2 }, 'wake waits for the first due tick');
  });
  await check('suspended-advance', async page => {
    await call(page, 'suspend', true);
    await assert.rejects(call(page, 'advance', 1), /suspended/);
  });
  for (const path of ['capture', 'blur', 'suspend']) await check(`contact-${path}`, async page => {
    await page.locator('canvas').evaluate(c => c.addEventListener('pointerdown', e => window.contact = e.pointerId));
    const box = await page.locator('canvas').boundingBox();
    await page.mouse.move(box.x + 123, box.y + 87); await page.mouse.down();
    await page.mouse.move(box.x + 124, box.y + 88);
    await call(page, 'barrier');
    const before = (await call(page, 'stats')).events.length;
    if (path === 'capture') {
      await page.evaluate(() => document.querySelector('button').setPointerCapture(window.contact));
      await page.mouse.move(box.x + 125, box.y + 90);
    } else if (path === 'blur') await page.locator('button').focus();
    else await call(page, 'suspend', true);
    await page.mouse.up();
    await page.locator('canvas').evaluate(c => c.dispatchEvent(new PointerEvent('pointerup', { pointerId: window.contact })));
    await call(page, 'barrier');
    const terminal = (await call(page, 'stats')).events.slice(before).filter(e => e.name === 'Pointer' && ['Cancel', 'Up'].includes(e[0].phase.name));
    assert.deepEqual(terminal.map(e => e[0].phase.name), ['Cancel'], `contact ${path} cancels once`);
  });
  await check('atomic-resize', async page => {
    const before = await call(page, 'draw', 1);
    for (const [width, height] of [[0.25, 544], [544, 0]]) {
      await assert.rejects(call(page, 'resizeTest', width, height, 1), /invalid|size/);
      const after = await call(page, 'draw', 1);
      assert.deepEqual(after.report.pixels, before.report.pixels);
      await picture(page, after);
    }
    await call(page, 'resizeTest', 408.25, 340.25, 1);
    assert.deepEqual((await call(page, 'draw', 1)).report.pixels, [408, 340]);
    await call(page, 'resizeTest', 408, 340, 1);
    await page.locator('canvas').evaluate(c => { c.style.width = '408px'; c.style.height = '340px'; });
    await frames(page, 3); await call(page, 'barrier');
    await picture(page, await call(page, 'draw', 1));
  });
  await check('one-session', async page => {
    const result = await page.evaluate(async () => {
      const { instance } = await WebAssembly.instantiateStreaming(fetch('/fixture.wasm'));
      return [instance.exports.session_new(1, 1n), instance.exports.session_new(1, 2n)];
    });
    assert(result[0] > 0); assert.equal(result[1], 0, 'one session per wasm instance');
  });
  await check('panic-message', async page => {
    await page.goto(`${origin}/check/index.html?held&panic=3`); await page.evaluate(() => window.game);
    await assert.rejects(call(page, 'advance', 3), stopped);
    await frames(page, 3); await assert.rejects(call(page, 'barrier'), stopped);
    assert.match(await page.locator('#status').textContent(), stopped, 'panic reported once with its delivery code and sidecar sentence');
  });
  for (const bodies of [64, 512]) await check(`arena-copies-${bodies}`, async page => {
    await page.goto(`${origin}/check/index.html?held&bodies=${bodies}`); await page.evaluate(() => window.game);
    await call(page, 'draw', 1); const before = await call(page, 'stats');
    await call(page, 'advance', 1); await call(page, 'draw', 1);
    const after = await call(page, 'stats');
    assert.equal(after.copies - before.copies, 0, 'immediate frames copy no arena');
    await call(page, 'resizeTest', 408, 340, 1); await call(page, 'draw', 1);
    const staged = await call(page, 'stats');
    assert.equal(staged.copies - after.copies, 1, 'staged frame owns one arena copy');
    assert.equal(staged.copied - after.copied, staged.arena, 'copied bytes equal the staged arena');
    return { bodies, immediateCopies: 0, stagedCopies: 1, bytes: staged.arena };
  });
  return results;
}
