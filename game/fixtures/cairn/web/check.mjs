import { assertBunVersion } from '../../../web/bun-pin.mjs';
import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { call } from '../../../web/tests/browser.mjs';
import { assertPresented, checkPage } from '../../../web/tests/page.mjs';

assertBunVersion();

/** The native script (`tests/hashes/mod.rs`) as keys, by the tick at which each goes down or up: a turn onto the gate's post and a throw, a turn back, two straight throws. */
const SCRIPT = [
  [10, 'down', 'ArrowRight'], [25, 'up', 'ArrowRight'], [30, 'down', 'Space'], [30, 'up', 'Space'],
  [100, 'down', 'ArrowLeft'], [115, 'up', 'ArrowLeft'], [200, 'down', 'Space'], [200, 'up', 'Space'],
  [600, 'down', 'Space'], [600, 'up', 'Space'],
];
/** The pictures' ticks (`tests/pictures.rs`), the world's phase then, and the SHA-256 of the frame drawn: the same on every build. */
const PINS = [
  { tick: 40, phase: 'throwing', digest: '2c47f8287a7baceb015956399440c53aea3f979adbe64a494afc95e332c6d93f' },
  { tick: 210, phase: 'throwing', digest: '310d6946a06597b67a925b6ff1b2ba42ba0fe69031d822bbbe0623560b5b11d9' },
  { tick: 900, phase: 'won', digest: '58706f4efd78c6c81ff11051b621c212982c14ccd7443c2b6ee060b704bbf524' },
];
/** The native straight run's hash after tick 900, from the pinned table (`tests/rollback.rs`, entry 14). */
const pinned = (await readFile(new URL('../tests/rollback.rs', import.meta.url), 'utf8')).match(/0x[0-9a-f]{16}/g);
const NATIVE = { 900: pinned[14].slice(2) };
/** At tick 210 the second ball flies at the cairn: its red disc fills this region of the canvas. */
const BALL = { box: { x: 202, y: 328, width: 16, height: 16 }, rgb: [220, 90, 70] };
const option = flag => (process.argv.includes(flag) ? process.argv[process.argv.indexOf(flag) + 1] : '');

/** Loads the held page, drives the script through the page's own keys, and reads the world and a frame at each pinned tick. */
async function drive(browser, origin, profile) {
  const page = await browser.newPage();
  try {
    await page.goto(`${origin}/index.html?held`);
    await page.evaluate(() => window.game);
    const found = [];
    let at = 0;
    const until = async tick => {
      if (tick > at) {
        const world = await call(page, 'advance', tick - at);
        at = tick;
        return world;
      }
    };
    for (const pin of PINS) {
      for (const [tick, edge, code] of SCRIPT.filter(([tick]) => tick >= at && tick < pin.tick)) {
        await until(tick);
        await page.evaluate(({ type, code }) => document.querySelector('canvas').dispatchEvent(new KeyboardEvent(type, { code })), { type: `key${edge}`, code });
        await call(page, 'barrier');
      }
      const world = await until(pin.tick), picture = await call(page, 'draw', 1);
      assert.equal(String(picture.report.tick), String(pin.tick), `${profile}: the picture is of tick ${pin.tick}`);
      if (option('--frames')) await writeFile(join(option('--frames'), `cairn-${profile}-${pin.tick}.png`), await page.locator('canvas').screenshot());
      found.push({ tick: pin.tick, phase: world.phase, hash: String(world.hash), digest: picture.digest });
      if (NATIVE[pin.tick]) assert.equal(String(world.hash), NATIVE[pin.tick], `${profile}: Cairn's page at tick ${pin.tick} differs from the native run`);
      if (pin.tick === 210) found.push(await assertPresented(page, picture, BALL, `${profile}: Cairn's ball in flight`));
    }
    const pictures = found.filter(f => f.digest).map(({ tick, phase, digest }) => ({ tick, phase, digest }));
    assert.deepEqual(pictures, PINS, `${profile}: Cairn's pictures differ from their pins: ${JSON.stringify(found)}`);
    return found;
  } finally {
    await page.close();
  }
}

await checkPage('cairn', { check: drive, summary: results => ({ results }) });
