import assert from 'node:assert/strict';
import { resolve } from 'node:path';
import { parseArgs } from 'node:util';
import { NIGHTLY, selectGame, serve } from '../build.mjs';
import { Steps } from './steps.mjs';
import { Owner } from '../../scripts/check-owner.mjs';
import { ownedDirectory, ownedServer, reportCleanup } from '../../scripts/check-resources.mjs';

/** The page builds a browser check runs, by profile. */
const BUILDS = { development: ['--development'], nightly: ['--toolchain', NIGHTLY], stable: ['--toolchain', 'stable'] };
/** A profile's build of a page with its check, and the seed, if any, on every profile. */
export const pageBuild = (name, profile, seed) => [process.execPath, 'game/web/build.mjs', '--game', name, ...BUILDS[profile], '--check', ...(seed ? ['--seed', seed] : [])];

export const releases = ['nightly', 'stable'];

/** Run the requested game's releases or return the options for the host acceptance suite. */
export async function checkRequestedGame(seeds) {
  const { values: { game, toolchain, seed = '', record } } = parseArgs({ options: {
    game: { type: 'string' }, toolchain: { type: 'string' }, seed: { type: 'string' }, record: { type: 'boolean' },
  } });
  if (game === undefined) {
    assert(toolchain === undefined, 'pass --game <directory> with --toolchain');
    assert(!seed || seeds.includes(seed), 'unknown seeded failure');
    return { seed, record };
  }
  assert(!record && !seed, 'a release check takes no --record or --seed');
  await checkPage(game, {
    profiles: releases,
    toolchain,
    check: async (browser, origin) => heldDraw(await browser.newPage(), origin),
    summary: digests => ({ digests }),
  });
}

/**
 * A game's browser check, driven from its description: each profile (`--toolchain development`,
 * `nightly` or `stable`; all selected profiles by default) is built with `--check` into a directory of its
 * own (with `--seed <name>`, seeded), served, and handed to `check(browser, origin, profile)`
 * in a browser of its own; `agree(results)` then holds the profiles to one another. It prints
 * one verdict, with `summary(results)`, and exits nonzero on any failure.
 */
export async function checkPage(name, { check, profiles = Object.keys(BUILDS), toolchain, build = pageBuild, agree = () => {}, summary = () => ({}) }) {
  const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
  const argv = process.argv, option = flag => (argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : '');
  const owner = new Owner(), seed = option('--seed'), only = toolchain ?? option('--toolchain'), steps = new Steps('', owner), started = performance.now();
  const result = await owner.run(async () => {
    assert(!only || profiles.includes(only), `unknown profile ${only}; fix: pass --toolchain ${profiles.join(', --toolchain ')}`);
    const game = await selectGame(['--game', name]);
    const directory = await ownedDirectory(owner, game.own ? undefined : resolve(game.dist, 'run-')).ready;
    const selected = choose({ needs: ['gpu'] });
    assert(!selected.unavailable, selected.unavailable);
    const server = await ownedServer(owner, () => serve(0, directory)).ready;
    const origin = `http://127.0.0.1:${server.port}`, results = {};
    for (const profile of only ? [only] : profiles) {
      await steps.build(build(name, profile, seed), directory);
      const browser = await steps.launch(selected.executable, profile);
      results[profile] = await steps.group(`${profile}.check`, () => check(browser, origin, profile, directory, owner));
      await steps.close(profile);
    }
    agree(results);
    console.log(JSON.stringify({ status: 'PASS', game: name, seed, profiles: Object.keys(results), ...summary(results), elapsedMs: Math.round(performance.now() - started) }));
  });
  reportCleanup(result);
  process.exit(result.status);
}

/** Open the delivery on a bare canvas. The worker draws at startup and again at the same tick on request. */
export async function heldDraw(page, origin) {
  await page.route(`${origin}/`, route => route.fulfill({
    contentType: 'text/html', body: '<!doctype html><canvas width="640" height="360"></canvas>',
  }));
  await page.goto(`${origin}/`);
  const digest = await page.evaluate(async () => {
    const { open } = await import('./host.mjs');
    const failure = Promise.withResolvers();
    async function draw() {
      const game = await open(document.querySelector('canvas'), {
        held: true, onError: reason => failure.reject(Error(String(reason))),
      });
      const picture = await game.draw(1);
      await game.close();
      return picture?.digest;
    }
    return Promise.race([failure.promise, draw()]);
  });
  assert.match(digest ?? '', /^[0-9a-f]{64}$/, 'held draw returned no frame digest');
  return digest;
}

/** The RGBA of a region of a page's canvas as the browser shows it, from a screenshot of the element: what was presented, not what was encoded. */
export async function canvasPixels(page, box) {
  const png = await page.locator('canvas').screenshot();
  return page.evaluate(async ({ encoded, box }) => {
    const image = await createImageBitmap(new Blob([Uint8Array.from(atob(encoded), c => c.charCodeAt(0))], { type: 'image/png' }));
    const canvas = new OffscreenCanvas(image.width, image.height), context = canvas.getContext('2d');
    context.drawImage(image, 0, 0);
    return { width: image.width, height: image.height, pixels: Array.from(context.getImageData(box.x, box.y, box.width, box.height).data) };
  }, { encoded: png.toString('base64'), box });
}

/**
 * A picture `draw` returned is of something, and the canvas shows it: its report names rectangles
 * and colours, and at least `share` of the region `box` (in the screenshot's pixels) is within
 * `tolerance` of `rgb` in each channel. A frame encoded and never copied to the canvas fails here,
 * where its digest and the world's hash do not.
 */
export async function assertPresented(page, picture, { box, rgb, tolerance = 24, share = 0.5 }, label) {
  assert(picture.report.rectangles?.length > 0 && picture.report.colours?.length > 0, `${label}: the drawn report names nothing drawn`);
  const { width, height, pixels } = await canvasPixels(page, box), count = pixels.length / 4;
  let near = 0;
  for (let i = 0; i < count; i++) if (rgb.every((c, k) => Math.abs(pixels[4 * i + k] - c) <= tolerance)) near++;
  assert(near >= share * count, `${label}: ${near} of ${count} pixels of the canvas (${width} by ${height}) at ${JSON.stringify(box)} are within ${tolerance} of rgb(${rgb}), under ${share} of them; the frame drawn is not what the canvas shows`);
  return { near, count, rectangles: picture.report.rectangles.length, colours: picture.report.colours.length };
}
