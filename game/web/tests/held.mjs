import assert from 'node:assert/strict';
import { chromium } from '../../../tools/browser/launch.mjs';
import { ownedServer } from '../../scripts/check-resources.mjs';
import { Steps } from './steps.mjs';

/** Use the build's output while it still belongs to this profile, before the next build replaces it. */
export async function checkDelivery(serve, dist, profile, adapter) {
  assert(profile && ['hardware', 'software'].includes(adapter), 'a release check takes --webgpu hardware or --webgpu software');
  const steps = new Steps(), software = adapter === 'software';
  const result = await steps.owner.run(async () => {
    const selected = chromium({ needs: ['gpu'] });
    if (selected.unavailable) throw Error(selected.unavailable);
    const server = await ownedServer(steps.owner, () => serve(0, dist)).ready;
    const browser = await steps.launch(selected.executable, profile, { software });
    return steps.group(`${profile}.webgpu`, async () => heldDraw(await browser.newPage(), `http://127.0.0.1:${server.port}`, software));
  });
  if (result.unreleased.length) console.error(JSON.stringify({ unreleased: result.unreleased }));
  if (result.status) {
    const reason = result.error?.message ?? 'check interrupted';
    const shader = reason.match(/Error while parsing WGSL: (:[\s\S]*?)\n\s*- While calling \[Device\]\.CreateShaderModule/);
    const detail = shader ? `WGSL${shader[1]}\nfix: correct the producer's WGSL` : reason.replace(/^(Error: )+/, '');
    throw Error(`${profile} WebGPU (${adapter}): ${detail}`);
  }
  return { adapter, digest: result.value };
}

/** Open the delivery on a bare canvas. The worker draws at startup and again at the same tick on request. */
export async function heldDraw(page, origin, software = false) {
  let uncaught;
  page.once('pageerror', error => { uncaught = error; });
  await page.route(`${origin}/`, route => route.fulfill({
    contentType: 'text/html', body: '<!doctype html><canvas width="640" height="360"></canvas>',
  }));
  await page.goto(`${origin}/`);
  const digest = await page.evaluate(async software => {
    if (software && !(await navigator.gpu?.requestAdapter())?.info.isFallbackAdapter) {
      throw Error('software WebGPU unavailable; fix: use Chromium with SwiftShader');
    }
    const { open } = await import('./host.mjs');
    const failure = Promise.withResolvers();
    async function draw() {
      const game = await open(document.querySelector('canvas'), {
        held: true, allowFallback: software, onError: reason => failure.reject(Error(String(reason))),
      });
      const picture = await game.draw(1);
      await game.close();
      return picture?.digest;
    }
    return Promise.race([failure.promise, draw()]);
  }, software);
  if (uncaught) throw uncaught;
  const hint = software ? ". SwiftShader needs Chromium's GPU process. Remove --disable-gpu if set." : '';
  assert.match(digest ?? '', /^[0-9a-f]{64}$/, 'held draw returned no frame digest' + hint);
  return digest;
}
