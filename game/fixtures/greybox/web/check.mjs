import { assertBunVersion } from '../../../web/bun-pin.mjs';
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { call } from '../../../web/tests/browser.mjs';
import { canvasPixels, checkPage } from '../../../web/tests/page.mjs';
import { assertMessagesRun, ownedCases } from '../../../web/tests/messages.mjs';

const messages = JSON.parse(await readFile(new URL('../../../web/messages.json', import.meta.url), 'utf8'));

assertBunVersion();

/** The walk the native drive pins (`src/drive.rs`), as real keys by the tick each goes down or up: W from tick 0 to 90, then E. */
const WALK = [[0, 'down', 'KeyW'], [90, 'up', 'KeyW'], [91, 'down', 'KeyE'], [92, 'up', 'KeyE']];
/** The tick the drive ends at, and its world hash there, read from the drive's pin. */
const END = 133;
const NATIVE = (await readFile(new URL('../src/drive.rs', import.meta.url), 'utf8')).match(/PINNED: u64 = 0x([0-9a-f_]+);/)[1].replaceAll('_', '');
/** Then D from tick 133 to 163, which steps the player aside and shows the whole beacon; the tick it is sampled at. */
const ASIDE = [[133, 'down', 'KeyD'], [163, 'up', 'KeyD']], SAMPLED = 164;
/** The beacon's box on the 800 by 600 canvas at that tick, in its pixels, as the walk's own projection pins it (`tests/pick.rs`). */
const BOX = (([x, y, width, height]) => ({ x, y, width, height }))((await readFile(new URL('../tests/pick.rs', import.meta.url), 'utf8')).match(/PAGE_BOX: \[u32; 4\] = \[([\d, ]+)\];/)[1].split(',').map(Number));
/** A pixel glows when it is at least this many levels brighter lit than unlit; the glow is drawn when at least this share of the box glows (the beacon's disc fills about 0.78 of it). */
const BRIGHTER = 32, SHARE = 0.25;
/** The SHA-256 of the frame with the glow full and the beacon in view, as the engine records it for the GPU: the same on every build. A record, renewed when the engine's drawing changes; the glow's own assertion, lit against unlit, is the behaviour. */
const PINS = { digest: '642c4ba22fc557dd40b81aa7069474636dac7361affb58a559a03497e5a2c306' };
const CHECK = 'game/fixtures/greybox/web/check.mjs';
const option = flag => (process.argv.includes(flag) ? process.argv[process.argv.indexOf(flag) + 1] : '');

const text = (page, selector) => page.locator(selector).innerText();
/** The brightness (the mean of r, g and b) of each pixel of the box as the canvas shows it, with the page's HTML over the canvas hidden while it is read. */
async function brightness(page) {
  const hide = hidden => page.evaluate(hidden => { for (const e of document.querySelectorAll('#world > :not(canvas)')) e.style.visibility = hidden ? 'hidden' : ''; }, hidden);
  await hide(true);
  try {
    const { pixels } = await canvasPixels(page, BOX), out = [];
    for (let at = 0; at < pixels.length; at += 4) out.push((pixels[at] + pixels[at + 1] + pixels[at + 2]) / 3);
    return out;
  } finally {
    await hide(false);
  }
}

/** Plays the held page from its title: the walk by real keys, the count and the glow in view, a pause over the victory, Play again from it, a rebinding from the page and its refusals, the same walk unlit, F lighting the beacon, and Space on Pause. */
async function play(browser, origin, profile) {
  const page = await browser.newPage({ viewport: { width: 900, height: 760 } });
  try {
    // A software adapter is taken where the host has no other (a hardware one is taken where it has).
    await page.goto(`${origin}/index.html?held&fallback`);
    assert.equal(await text(page, 'h1'), 'Grey box', `${profile}: the title`);
    await page.click('#play');
    // The start compiles every pipeline, which a software adapter takes its time over.
    await page.waitForFunction(() => window.played || document.querySelector('#error').textContent, undefined, { timeout: 180_000 });
    assert.equal(await text(page, '#error'), '', `${profile}: the game started`);
    assert.equal(await text(page, '#beacons'), 'Beacons 0 / 1', `${profile}: the HUD before the walk`);
    let at = 0;
    const until = async tick => { if (tick > at) { const world = await call(page, 'advance', tick - at); at = tick; return world; } };
    // The keys of a script by tick from the field's first, and the world at its last.
    const keys = async (script, end) => {
      const from = at;
      for (const [tick, edge, code] of script) {
        await until(from + tick);
        await (edge === 'down' ? page.keyboard.down(code) : page.keyboard.up(code));
        await call(page, 'barrier');
      }
      return until(from + end);
    };
    await page.focus('canvas');
    const world = await keys(WALK, END);
    assert.equal(String(world.hash), NATIVE, `${profile}: the page's walk at tick ${END} differs from the native drive`);
    // A held page publishes what its HUD reads when it draws.
    await call(page, 'draw', 1);
    await page.waitForFunction(() => document.querySelector('#beacons').textContent === 'Beacons 1 / 1');
    assert(await page.locator('#won').isVisible(), `${profile}: All beacons lit is shown`);
    assert.equal(await text(page, '#won p'), 'All beacons lit');
    await keys(ASIDE.map(([tick, ...rest]) => [tick - END, ...rest]), SAMPLED - END);
    const picture = await call(page, 'draw', 1), lit = await brightness(page);
    assert(picture.report.rectangles?.length > 0, `${profile}: the drawn report names nothing drawn`);
    if (option('--frames')) await writeFile(join(option('--frames'), `greybox-${profile}.png`), await page.locator('canvas').screenshot());
    // Pause is above the victory, and pauses the won field; Play again from it starts a field that plays.
    await page.click('#pause', { timeout: 10_000 });
    assert.equal(await text(page, '#pause'), 'Resume', `${profile}: Pause names Resume`);
    await assert.rejects(call(page, 'advance', 1), /suspended/, `${profile}: a paused world ticks`);
    await page.click('#again', { timeout: 10_000 });
    await page.waitForFunction(() => document.querySelector('#beacons').textContent === 'Beacons 0 / 1');
    assert.equal(await text(page, '#pause'), 'Pause', `${profile}: Play again from a paused field leaves it paused`);
    at = (await call(page, 'state')).tick;
    // Bound again from the page: a row it cannot read and a control it does not know are refused with their fix; then act on F alone.
    await assert.rejects(call(page, 'rebind', 'act'), /fix: write an action and its control \(`act KeyF`\)/, `${profile}: a malformed row names the rows it takes`);
    await assert.rejects(call(page, 'rebind', 'act KeySpace'), /unknown physical control `KeySpace`/, `${profile}: an unknown control is named`);
    await call(page, 'rebind', 'act KeyF\njump Space\nmove KeyW KeyS KeyA KeyD\nmove ArrowUp ArrowDown ArrowLeft ArrowRight');
    // The same walk, E now bound to nothing: the beacon unlit, seen from the camera that saw it lit.
    await page.focus('canvas');
    await keys([...WALK, ...ASIDE], SAMPLED);
    await call(page, 'draw', 1);
    assert.equal(await text(page, '#beacons'), 'Beacons 0 / 1', `${profile}: E lit the beacon after act was bound to F alone`);
    const unlit = await brightness(page), glowing = lit.filter((value, i) => value - unlit[i] >= BRIGHTER).length;
    assert(glowing >= SHARE * lit.length, `${profile}: ${glowing} of the beacon's ${lit.length} pixels are ${BRIGHTER} levels brighter lit than unlit, under ${SHARE} of them: the glow is not drawn`);
    // Back beside the beacon, F lights it.
    await keys([[0, 'down', 'KeyA'], [48, 'up', 'KeyA'], [49, 'down', 'KeyF'], [50, 'up', 'KeyF']], 51);
    await call(page, 'draw', 1);
    await page.waitForFunction(() => document.querySelector('#beacons').textContent === 'Beacons 1 / 1');
    // Space on a focused Pause activates it, and again resumes.
    await page.focus('#pause');
    await page.keyboard.press('Space');
    await page.waitForFunction(() => document.querySelector('#pause').textContent === 'Resume', undefined, { timeout: 10_000 });
    await page.keyboard.press('Space');
    await page.waitForFunction(() => document.querySelector('#pause').textContent === 'Pause', undefined, { timeout: 10_000 });
    // The device messages' own drivers, which this page is the one to run.
    const devices = await ownedCases({ page }, messages, 'devices');
    assertMessagesRun(Object.fromEntries(Object.entries(messages).filter(([, m]) => m['@capability'] === 'devices')), { devices: Object.keys(devices) });
    const adapter = await page.evaluate(async () => {
      const found = await navigator.gpu.requestAdapter(), info = found?.info;
      return info ? [info.vendor, info.architecture, info.description, info.isFallbackAdapter ? '(fallback)' : ''].filter(Boolean).join(' ') : 'no adapter';
    });
    return { hash: String(world.hash), digest: picture.digest, glowing, pixels: lit.length, ranOn: `${adapter}, ${browser.version()}` };
  } finally {
    await page.close();
  }
}

await checkPage('greybox', {
  check: play,
  agree: results => {
    for (const [profile, { digest, ranOn }] of Object.entries(results)) {
      assert.equal(digest, PINS.digest, `${profile}: the glowing frame is ${digest}, not its pin ${PINS.digest}, on ${ranOn}. The digest is of the frame as the engine records it for the GPU (its commands and data, not its pixels): a change to the engine's drawing moves it (a shader's text, the renderer, what the game draws), and so may what the adapter and browser tell the page (the canvas's format and size). The glow's own assertion, lit against unlit, is the behaviour and passed; the digest is a record. Renew it once the frame is read and right (\`bun ${CHECK} --frames <dir>\`): perl -pi -e 's/${PINS.digest}/${digest}/' ${CHECK}`);
    }
  },
  summary: results => ({ results }),
});
