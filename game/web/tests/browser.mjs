import { assertBunVersion } from '../bun-pin.mjs';
assertBunVersion();
import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import { mkdir, readFile } from 'node:fs/promises';
import { messageCases, splitBundleCase } from './messages.mjs';
import { soundSeeds } from './heard.mjs';
import { startSeeds } from './start.mjs';
export const seeds = [...soundSeeds, 'encoder-token', 'queued-borrow', 'rest-wake', 'held-recovery', 'picture', 'clock-picture', 'input', 'rest', 'backlog', 'resize', 'loss', 'panic', 'save', 'encoder-module', 'encoder-pointer', 'arena-borrow', 'arena-copy', 'rate', 'suspended-advance', 'contact-capture', 'contact-blur', 'contact-suspend', 'atomic-resize', 'panic-message', 'one-session', 'rest-callback', 'wake', 'typed-refusal', 'eager-table', 'table-per-refusal', 'table-failure', 'table-fault', 'receipt-twice', 'raise-unwritten', 'cap-unwritten', 'hook-drops-payload', 'delivery-linked', 'proof-exported', 'drop-barrier-case', 'rename-advance-field', 'early-any', 'start-kept', ...startSeeds];
const digest = bytes => createHash('sha256').update(bytes).digest('hex');
const median = values => [...values].sort((a, b) => a - b)[Math.floor(values.length / 2)];
const cleanRefusal = value => String(value)
  .split('\n')[0]
  .replace(/^(?:(?:page\.)?evaluate:\s*|Error:\s*)+/, '')
  .replace(/^poisoned session:\s*/, '');
export const call = (page, method, ...args) => page.evaluate(async ({ method, args }) => (await window.game)[method](...args), { method, args });
export const frames = (page, n) => page.evaluate(n => new Promise(resolve => {
  const next = () => --n ? requestAnimationFrame(next) : resolve(); requestAnimationFrame(next);
}), n);

export async function picture(page, draw, selector = 'canvas') {
  const png = await page.locator(selector).screenshot();
  const found = await page.evaluate(async encoded => {
    const image = await createImageBitmap(new Blob([Uint8Array.from(atob(encoded), c => c.charCodeAt(0))], { type: 'image/png' }));
    const canvas = new OffscreenCanvas(image.width, image.height), context = canvas.getContext('2d');
    context.drawImage(image, 0, 0);
    const bytes = context.getImageData(0, 0, image.width, image.height).data, counts = {};
    for (let i = 0; i < bytes.length; i += 4) {
      const key = [...bytes.slice(i, i + 4)].join(','); counts[key] = (counts[key] ?? 0) + 1;
    }
    return { counts, size: [image.width, image.height] };
  }, png.toString('base64'));
  assert.deepEqual(found.size, draw.report.pixels, 'view and screenshot dimensions');
  // Fixed before running: two percent of a colour's visible area, plus eight pixels.
  for (const row of draw.report.colours) {
    const tolerance = 0.02 * row.pixels + 8;
    assert(Math.abs((found.counts[row.rgba.join(',')] ?? 0) - row.pixels) <= tolerance,
      `picture/report colour ${row.rgba}: ${found.counts[row.rgba.join(',')] ?? 0} versus ${row.pixels}, tolerance ${tolerance}`);
  }
  return digest(png);
}

async function pageRefusal(browser, url, trigger, expected, label) {
  const page = await browser.newPage();
  try {
    await page.goto(url);
    let observedError = '', threw = false;
    try {
      if (trigger) {
        await page.evaluate(() => window.game);
        await trigger(page);
      } else {
        await page.evaluate(() => window.game);
      }
    } catch (error) {
      threw = true;
      observedError = cleanRefusal(error);
    }
    assert(threw, `${label}: expected refusal`);
    if (typeof expected === 'function') assert(expected(observedError), `${label}: ${observedError}`);
    else assert.equal(observedError, expected, label);
    await page.waitForFunction(() => !['Starting…', 'Ready'].includes(document.querySelector('#status').textContent));
    const status = cleanRefusal(await page.locator('#status').textContent());
    if (typeof expected === 'function') assert(expected(status), `${label} on page: ${status}`);
    else assert.equal(status, expected, `${label} on page`);
    assert.equal(status, observedError, `${label} matches between error and page`);
    return status;
  } finally { await page.close(); }
}

export const STOPPED = 'E0003: the game stopped; run the development build to read why';
const PANICKED = 'E0001: game panicked; fix: open a new session from a save';
/** Whether the build in `directory` aborts at once on a panic: a delivery on a nightly. */
export async function builtAborts(directory) {
  const built = JSON.parse(await readFile(`${directory}/bytes.json`, 'utf8'));
  return built.profile === 'release' && built.toolchain.name !== 'stable';
}

/** What the check's server answers for the refusal table's faults; any other path is served from the build. */
export function tableFaults(directory) {
  const asked = new Set();
  const real = async () => new Response(await readFile(`${directory}/refusals.json`));
  return async path => {
    if (path === '/check/no-code.json') return new Response('{}');
    if (path === '/check/not-json.json') return new Response('the refusal table');
    // Each page asks for a path of its own, which fails the first time it is asked for.
    if (/^\/check\/flaky-\d+\.json$/.test(path)) return asked.has(path) ? real() : (asked.add(path), new Response('', { status: 503 }));
    if (path === '/check/slow.json') { await new Promise(resolve => setTimeout(resolve, 1500)); return real(); }
  };
}

/** A panic is shown once, and every reply says what the page shows, whatever the refusal table does. */
let pages = 0;
async function shownOnce(browser, origin, aborts, served) {
  const fallback = `${aborts ? 'E0003' : 'E0001'}: the refusal table could not be read; fix: reload the page`;
  const requests = table => served.filter(path => path === `/check/${table}`).length;
  const cases = {};
  for (const [name, table, expected, second] of [['withoutCode', 'no-code.json', fallback], ['notJson', 'not-json.json', fallback], ['failsThenSucceeds', `flaky-${++pages}.json`, fallback], ['inFlight', 'slow.json', aborts ? STOPPED : PANICKED, true]]) {
    const page = await browser.newPage(), before = requests(table);
    try {
      await page.goto(`${origin}/check/index.html?held&panic=3&table=${table}`); await page.evaluate(() => window.game);
      const seen = await page.evaluate(async second => {
        const status = document.querySelector('#status'), shown = [], game = await window.game;
        new MutationObserver(records => shown.push(...records.map(() => status.textContent))).observe(status, { childList: true, characterData: true, subtree: true });
        const settle = call => Promise.race([call.then(() => 'no refusal', String), new Promise(resolve => setTimeout(() => resolve('no reply'), 5000))]);
        const replies = await Promise.all([settle(game.advance(3)), ...(second ? [settle(game.advance(1))] : [])]);
        await new Promise(resolve => setTimeout(resolve, 500));
        return { replies, shown };
      }, !!second);
      const shown = seen.shown.map(cleanRefusal), replies = seen.replies.map(cleanRefusal);
      assert.deepEqual(shown, [expected], `${name}: the page shows the refusal once`);
      assert(replies.every(reply => reply === expected), `${name}: every reply says what the page shows: ${JSON.stringify(replies)}`);
      if (second) assert.equal(requests(table) - before, 1, `${name}: one request for two refusals`);
      cases[name] = shown[0];
    } finally { await page.close(); }
  }
  return cases;
}

/** A delivery fetches its refusal table at the first refusal, once, and says so when it cannot. */
async function tableFetches(browser, origin, served, aborts) {
  const fetched = () => served.filter(path => path.endsWith('/refusals.json')).length;
  const counted = async (run, unreachable = false) => {
    const page = await browser.newPage(), before = fetched();
    try {
      await page.goto(`${origin}/check/index.html?held${unreachable ? '&table=missing.json' : ''}`); await page.evaluate(() => window.game);
      const shown = await run(page);
      return { requests: fetched() - before, shown };
    } finally { await page.close(); }
  };
  const refuse = async (page, bytes) => { let text = ''; await assert.rejects(call(page, 'load', bytes), e => { text = cleanRefusal(e); return true; }); return text; };
  const quiet = await counted(async page => { await call(page, 'advance', 60); await call(page, 'draw', 1); await call(page, 'save'); });
  assert.equal(quiet.requests, 0, 'no request for the refusal table in a run without a refusal');
  const two = await counted(async page => [await refuse(page, []), await refuse(page, [...Buffer.from('EXACT3GS'), 99, 0, 0, 0])]);
  assert.equal(two.requests, 1, 'one request for the refusal table for two refusals');
  const lost = await counted(page => refuse(page, []), true);
  assert.equal(lost.shown, 'E0114: the refusal table could not be read; fix: reload the page', 'a failed fetch shows the code and says so');
  return { withoutRefusal: quiet.requests, twoRefusals: two.requests, unreachable: lost.shown, faults: await shownOnce(browser, origin, aborts, served) };
}

/** The refusal and panic cases, run on every toolchain a delivery is built with. */
export async function refusalCases(browser, origin, profile, aborts, served) {
  const atlas = await pageRefusal(
    browser,
    `${origin}/check/index.html?held&panic=4294967295`,
    page => call(page, 'advance', 1),
    'an atlas of 2 by 3 pixels is 24 bytes, and 0 were given: pass four bytes a pixel',
    '2D refusal keeps its sentence',
  );
  const badArg = await pageRefusal(
    browser,
    `${origin}/check/index.html?held&raw-args=0,0,0,0,2,0,0,0,0,0,0,0,0`,
    null,
    'offset 4 does not hold a bool; fix: encode game arguments',
    'bad argument refusal keeps its sentence',
  );
  const drawRange = await pageRefusal(
    browser,
    `${origin}/check/index.html?held&wasm=probes.wasm&panic=100`,
    async page => { await call(page, 'advance', 1); await call(page, 'draw', 1); },
    '`probe` in pass `color` drew 99 from 0 with base vertex 0 of a geometry of 6 and 6 vertices: draw a range inside the geometry registered',
    'draw beyond geometry keeps its sentence',
  );
  const circleRadius = await pageRefusal(
    browser,
    `${origin}/check/index.html?held&wasm=probes.wasm&panic=101`,
    page => call(page, 'advance', 1),
    'Shape::Circle radius (-0.000000000000000000000000000001) must be positive',
    'float radius refusal keeps its sentence',
  );
  const receiptOverflow = profile === 'development'
    ? await pageRefusal(
        browser,
        `${origin}/check/index.html?held&wasm=probes.wasm&panic=102`,
        page => call(page, 'advance', 1),
        text => Buffer.byteLength(text) <= 1024 && text.endsWith('; message cut at 1,024 bytes; fix: see the console for the whole text'),
        'oversized development panic marks truncation with fix',
      )
    : await pageRefusal(
        browser,
        `${origin}/check/index.html?held&wasm=probes.wasm&panic=103`,
        async page => { await call(page, 'advance', 1); await call(page, 'draw', 1); },
        'E0002: refusal receipt exceeded 1,024 bytes; fix: see the console or reproduce in a development build',
        'oversized typed refusal reports distinct overflow code',
      );
  const contentPage = await browser.newPage({ viewport: { width: 800, height: 800 } });
  let contentMismatch = '';
  try {
    await contentPage.goto(`${origin}/check/index.html?held&wasm=probes.wasm`); await contentPage.evaluate(() => window.game);
    const names = await (await fetch(`${origin}/names.json`)).json(), id = Object.keys(names).find(k => names[k] === 'Receipt');
    const save = Buffer.from(await call(contentPage, 'save')), entry = Buffer.alloc(9);
    entry.writeBigUInt64LE(BigInt(id)); entry[8] = 1;
    const at = save.indexOf(entry);
    assert(at > 0, 'the delivery probe save names Receipt as content');
    save[at + 9] ^= 1;
    await assert.rejects(call(contentPage, 'load', [...save]), error => {
      contentMismatch = cleanRefusal(error); return true;
    });
    assert.match(contentMismatch, /^the content `Receipt` has digest 0x[0-9a-f]{16}, but the save names 0x[0-9a-f]{16}; use the content that wrote the save, or start a new game; fix: load a compatible save$/);
  } finally { await contentPage.close(); }
  const page = await browser.newPage({ viewport: { width: 800, height: 800 } });
  try {
    await page.goto(`${origin}/check/index.html?held`); await page.evaluate(() => window.game);
    await call(page, 'advance', 60);
    let loadEmpty = '';
    await assert.rejects(call(page, 'load', []), error => {
      loadEmpty = cleanRefusal(error);
      return loadEmpty === 'the bytes are not a save of this engine; fix: load a compatible save';
    });
    let saveVersion = '';
    await assert.rejects(call(page, 'load', [...Buffer.from('EXACT3GS'), 99, 0, 0, 0]), error => {
      saveVersion = cleanRefusal(error);
      return saveVersion === "the save's format is version 99; this build reads 5; fix: load a compatible save";
    });
    // A save whose header holds the receipt as [f32; 2]: its type id is in the sentence, its name in the sidecar.
    const names = await (await fetch(`${origin}/names.json`)).json(), id = Object.keys(names).find(k => names[k] === 'Receipt');
    const save = Buffer.from(await call(page, 'save')), key = Buffer.alloc(8); key.writeBigUInt64LE(BigInt(id));
    const at = save.indexOf(Buffer.concat([Buffer.from([15]), key]));
    assert(at > 0 && save[at + 17] === 13 && save[at + 22] === 7, 'the receipt shape is [i32; 2] in the header');
    save[at + 22] = 9;
    let incompatible = '';
    await assert.rejects(call(page, 'load', [...save]), error => { incompatible = cleanRefusal(error); return true; });
    assert.equal(incompatible, `type ${id} was saved in a shape it no longer has; register a migration; fix: load a compatible save`, 'an incompatible save names its type');
    const pastBytes = await page.evaluate(async () => {
      const { encode, input } = await import('/worker.mjs');
      return [...encode({ at: 0n, player: 0, kind: { name: 'Pressed', 0: 'right' } }, input)];
    });
    let pastInput = '';
    await assert.rejects(call(page, 'rawInput', pastBytes), error => {
      pastInput = cleanRefusal(error);
      return pastInput === 'an input for tick 0 cannot be admitted at tick 60: stamp it with a tick that has not run';
    });
    await page.close();
    const table = profile === 'release' ? await tableFetches(browser, origin, served, aborts) : 'the development build carries its sentences';
    return { refusals: { loadEmpty, saveVersion, incompatible, badArg, pastInput, drawRange, atlas, circleRadius, contentMismatch }, receiptOverflow, table, incompatible: { id, name: names[id] } };
  } finally { if (!page.isClosed()) await page.close(); }
}

/** A panic is reported once, the loop stops and the page stays responsive. */
export async function panicCase(browser, origin, profile, aborts) {
  const doomed = await browser.newPage({ viewport: { width: 800, height: 800 } });
  try {
    await doomed.goto(`${origin}/check/index.html?held&panic=3`); await doomed.evaluate(() => window.game);
    let panicMessage;
    await doomed.evaluate(() => {
      window.panicNotifications = 0;
      new MutationObserver(() => window.panicNotifications++).observe(document.querySelector('#status'), { childList: true });
    });
    const panicPattern = profile === 'development' ? /fixture panic at tick 3/ : aborts ? /E0003: the game stopped; run the development build to read why/ : /E0001: game panicked/;
    await assert.rejects(call(doomed, 'advance', 3), error => { panicMessage = String(error); return panicPattern.test(panicMessage); });
    await frames(doomed, 3); await assert.rejects(call(doomed, 'barrier'), /poison/);
    assert.equal(await doomed.evaluate(() => window.panicNotifications), 1, 'panic reported once');
    assert.match(await doomed.locator('#status').textContent(), panicPattern, 'the page shows the panic');
    await assert.rejects(call(doomed, 'advance', 1), /poison/);
    assert.equal(await doomed.evaluate(() => window.panicNotifications), 1, 'later refusal does not repeat panic');
    assert.equal(await doomed.evaluate(() => 1 + 1), 2, 'page responsive after panic');
    return panicMessage.split('\n')[0];
  } finally { await doomed.close(); }
}

export async function acceptance(browser, origin, seed, profile = 'release', directory = 'game/web/dist', served = [], checkFiles = directory) {
  const toolchain = JSON.parse(await readFile(`${directory}/bytes.json`, 'utf8')).toolchain.name;
  const aborts = await builtAborts(directory);
  const { refusals, receiptOverflow, table, incompatible } = await refusalCases(browser, origin, profile, aborts, served);
  const checks = ['refusals', 'receipt-overflow'], failures = [], pages = [];
  const messagesTable = JSON.parse(await readFile('game/web/messages.json', 'utf8'));
  const messageResult = await messageCases(browser, origin, messagesTable, profile, aborts);
  checks.push('messages');
  const split = profile === 'release' ? await splitBundleCase(browser, origin, checkFiles, served) : null;
  if (split) checks.push('split');
  const open = async (query = '', ratio = 1) => {
    const page = await browser.newPage({ viewport: { width: 800, height: 800 }, deviceScaleFactor: ratio });
    pages.push(page);
    await page.goto(`${origin}/check/index.html?held&${query}`);
    await page.evaluate(() => window.game);
    return page;
  };
  try {
    const production = await browser.newPage({ viewport: { width: 800, height: 800 }, deviceScaleFactor: 1 }); pages.push(production);
    await production.goto(`${origin}/index.html?held`); await production.evaluate(() => window.game);
    await call(production, 'advance', 60); await picture(production, await call(production, 'draw', 1));
    // The picture is for a person to look at: a delivery's directory holds only what its build wrote.
    await mkdir('game/target/web-check', { recursive: true });
    await production.screenshot({ path: `game/target/web-check/drift-${profile}.png` }); await production.close();
    let page = await open();
    await call(page, 'advance', 60);
    const draw = await call(page, 'draw', 1);
    const pin = (await readFile('game/web/fixture/tests/pin.txt', 'utf8')).trim();
    assert.equal(draw.hash, pin, 'native/wasm world hash');
    assert(draw.report.colours.length >= 5, 'report has the fixture colours');
    await picture(page, draw); checks.push('picture');
    assert.equal((await call(page, 'draw', 0.1)).report.phase, 0.1, `${profile} report preserves phase`);

    const script = async page => {
      const results = [];
      for (const [ticks, phase, side] of [[1, 0.25, 544], [7, 0.5, 408], [52, 1, 544]]) {
        await page.locator('canvas').evaluate((c, side) => { c.style.width = `${side}px`; c.style.height = `${side}px`; }, side);
        await frames(page, 3); await call(page, 'barrier');
        await page.keyboard.press('Space'); await call(page, 'advance', ticks);
        const draw = await call(page, 'draw', phase);
        results.push([draw.digest, await picture(page, draw)]);
      }
      return results;
    };
    await page.close();
    const a = await open(), b = await open();
    await a.locator('canvas').focus(); await b.locator('canvas').focus();
    assert.deepEqual(await script(a), await script(b), 'held pictures repeat'); checks.push('repeat');
    await a.close(); await b.close();

    page = await open('rest'); await page.locator('canvas').focus();
    const before = await call(page, 'draw', 1), beforePicture = await picture(page, await call(page, 'draw', 1));
    await page.keyboard.down('ArrowRight'); await call(page, 'advance', 1);
    const pressed = await call(page, 'draw', 1);
    assert(pressed.state.x > before.state.x, 'key reaches next tick');
    assert.notEqual(await picture(page, pressed), beforePicture, 'key changes the picture');
    await page.keyboard.up('ArrowRight'); await call(page, 'advance', 1);
    assert.equal((await call(page, 'state')).x, pressed.state.x, 'release stops motion');
    await page.keyboard.down('ArrowRight'); await call(page, 'advance', 1);
    const held = await call(page, 'state');
    await page.locator('button').focus(); await call(page, 'advance', 1);
    assert.equal((await call(page, 'state')).x, held.x, 'blur releases every action');
    await page.locator('canvas').click({ position: { x: 123, y: 87 } }); await call(page, 'advance', 1);
    assert.deepEqual((await call(page, 'state')).pointer, [123 * 64, 87 * 64], 'pointer in view units');
    checks.push('input'); await page.close();

    // Zero submissions and polls at both retained sizes: an eightfold range.
    const rest = [];
    for (const bodies of [64, 512]) {
      const idle = await open(`rest&bodies=${bodies}`); await call(idle, 'draw', 1); await call(idle, 'clock', 'live');
      await frames(idle, 8); const before = await call(idle, 'stats');
      await frames(idle, 60); const after = await call(idle, 'stats');
      assert.equal(after.submits - before.submits, 0, 'rest submissions');
      assert.equal(after.polls - before.polls, 0, 'rest polls');
      assert.equal(after.callbacks - before.callbacks, 0, 'rest callbacks');
      await idle.locator('canvas').focus(); await idle.keyboard.press('ArrowRight'); await frames(idle, 8);
      assert((await call(idle, 'stats')).ticks > after.ticks, 'input wakes rest');
      rest.push({ bodies, submissions: 0, polls: 0, callbacks: 0 }); await idle.close();
    }
    checks.push('rest');

    checks.push('backlog'); // The separate browser check drives real visibility.

    const sizes = [];
    for (const ratio of [1, 2]) {
      const sized = await open('rest', ratio);
      await sized.locator('canvas').evaluate(c => { c.style.width = '408px'; c.style.height = '340px'; });
      await frames(sized, 3); await call(sized, 'barrier');
      const result = await call(sized, 'draw', 1);
      assert.deepEqual(result.report.pixels, [408 * ratio, 340 * ratio], 'resize and pixel ratio');
      await picture(sized, result); sizes.push(result.report.rectangles); await sized.close();
    }
    assert.deepEqual(sizes[1].map(r => r.map(Math.fround)), sizes[0].map(r => r.map(n => Math.fround(Math.fround(n) * 2))), 'report rectangles scale'); checks.push('resize');

    page = await open(); await call(page, 'advance', 60);
    const old = await call(page, 'draw', 1), oldPicture = await picture(page, old);
    await call(page, 'lose'); const recovered = await call(page, 'draw', 1);
    assert.deepEqual(recovered.report, old.report, 'loss restores report');
    assert.equal(await picture(page, recovered), oldPicture, 'loss restores pixels');
    await page.close();
    const liveLoss = await open('rest'), resting = await call(liveLoss, 'draw', 1);
    const restingPicture = await picture(liveLoss, resting);
    await call(liveLoss, 'clock', 'live'); await frames(liveLoss, 8); await call(liveLoss, 'lose'); await frames(liveLoss, 8);
    await call(liveLoss, 'clock', 'held');
    assert.equal(await picture(liveLoss, await call(liveLoss, 'draw', 1)), restingPicture, 'live loss restores pixels'); checks.push('loss');
    await liveLoss.close();

    const panicMessage = await panicCase(browser, origin, profile, aborts); checks.push('panic');

    page = await open(); await call(page, 'advance', 30); const save = await call(page, 'save');
    await call(page, 'advance', 30); const continuous = await call(page, 'state');
    await page.reload(); await page.evaluate(() => window.game); await call(page, 'load', save);
    await call(page, 'advance', 30);
    assert.equal((await call(page, 'state')).hash, continuous.hash, 'save across reload'); checks.push('save');

    const cpu = await call(page, 'measure'), firstFrames = [];
    await page.close();
    if (!seed && profile === 'release') for (let i = 0; i < 30; i++) {
      const timed = await open(); firstFrames.push(await timed.evaluate(async () => (await window.game).firstFrame)); await timed.close();
    }
    return {
      checks,
      failures,
      toolchain,
      table,
      incompatible,
      refusals,
      messages: messageResult.replies,
      ...(split ? { split } : {}),
      receiptOverflow,
      panic: panicMessage,
      rest,
      cpu: { ...cpu, median: median(cpu.blocks) },
      firstFrameMs: { samples: firstFrames.length, median: median(firstFrames), boundary: 'navigation to worker ready after first frame submission' },
      inputToPresented: 'not measured',
    };
  } finally { await Promise.all(pages.filter(p => !p.isClosed()).map(p => p.close())); }
}

/** Durable checks drive the separately built store page. */
export async function durableStore(browser, origin) {
  const pages = [];
  try {
    const durableOpen = async () => {
      const keptPage = await browser.newProfilePage({ viewport: { width: 800, height: 800 }, deviceScaleFactor: 1 }); pages.push(keptPage);
      await keptPage.addInitScript(() => {
        globalThis.statusChanges = [];
        const text = Object.getOwnPropertyDescriptor(Node.prototype, 'textContent');
        Object.defineProperty(Node.prototype, 'textContent', { ...text, set(value) { if (this.id === 'status') globalThis.statusChanges.push(String(value)); text.set.call(this, value); } });
        // A stand-in quota, as the browser reports one: an add larger than the room left aborts its transaction with QuotaExceededError.
        const add = IDBObjectStore.prototype.add;
        IDBObjectStore.prototype.add = function (value, key) {
          const request = add.call(this, value, key), room = Number(sessionStorage.getItem('room') ?? Infinity);
          if (value?.bytes?.byteLength > room) { const tx = this.transaction; Object.defineProperty(tx, 'error', { value: new DOMException('quota', 'QuotaExceededError') }); tx.abort(); }
          return request;
        };
      });
      await keptPage.goto(`${origin}/check/index.html?held`); await keptPage.evaluate(() => window.game);
      return keptPage;
    };
    // What the store holds, by SHA-256: each author's blob by name, and each row the store keeps of its own (refused saves).
    const held = page => page.evaluate(async () => {
      const request = indexedDB.open('exact-game-small-store', 1), db = await new Promise((resolve, reject) => { request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      const tx = db.transaction(['blobs', 'meta']), all = name => [tx.objectStore(name).getAllKeys(), tx.objectStore(name).getAll()], [names, blobs] = all('blobs'), [keys, rows] = all('meta');
      await new Promise((resolve, reject) => { tx.oncomplete = resolve; tx.onerror = tx.onabort = () => reject(tx.error); }); db.close();
      const sha = async bytes => [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map(b => b.toString(16).padStart(2, '0')).join('');
      return {
        blobs: Object.fromEntries(await Promise.all(names.result.map(async (name, i) => [name, await sha(blobs.result[i])]))),
        kept: await Promise.all(keys.result.map((key, i) => [key, rows.result[i]]).filter(([key]) => Array.isArray(key)).map(async ([key, row]) => ({ key, save: row.save, identity: row.identity, sha: await sha(row.bytes) }))),
      };
    });
    // Writes `original` with one byte of its identity changed, and `pad` random bytes in its record, as another build's save; gives its SHA-256.
    const foreign = (page, original, at, pad = 0) => page.evaluate(async ({ original, at, pad }) => {
      const open = () => new Promise((resolve, reject) => { const request = indexedDB.open('exact-game-small-store', 1); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      const done = tx => new Promise((resolve, reject) => { tx.oncomplete = resolve; tx.onerror = tx.onabort = () => reject(tx.error); });
      let db, tx, bytes = Uint8Array.from(original);
      const n = new DataView(bytes.buffer).getUint32(0, true), save = bytes.slice(4, 4 + n); save[at - 4] ^= 1;
      const resume = JSON.parse(new TextDecoder().decode(bytes.slice(4 + n)));
      if (pad) { const noise = new Uint8Array(pad / 2); for (let at = 0; at < noise.length; at += 65536) crypto.getRandomValues(noise.subarray(at, at + 65536)); resume.pad = [...noise].map(b => b.toString(16).padStart(2, '0')).join(''); }
      const tail = new TextEncoder().encode(JSON.stringify(resume));
      bytes = new Uint8Array(4 + n + tail.length); new DataView(bytes.buffer).setUint32(0, n, true); bytes.set(save, 4); bytes.set(tail, 4 + n);
      db = await open(); tx = db.transaction('blobs', 'readwrite'); tx.objectStore('blobs').put(bytes, 'whole-save'); await done(tx); db.close();
      const logic = new DataView(bytes.buffer).getBigUint64(16, true), content = new DataView(bytes.buffer).getBigUint64(24, true), hex = v => `0x${v.toString(16).padStart(16, '0')}`;
      return { sha: [...new Uint8Array(await crypto.subtle.digest('SHA-256', bytes))].map(b => b.toString(16).padStart(2, '0')).join(''), identity: { logic: hex(logic), content: hex(content) } };
    }, { original, at, pad });
    const reopened = async page => { await page.reload(); await page.evaluate(() => window.game); return page.evaluate(() => statusChanges); };
    let page = await durableOpen();
    await call(page, 'rebind', { KeyJ: 'right', Space: 'gust' });
    await call(page, 'volume', 'master', 425); await call(page, 'advance', 7);
    await page.locator('canvas').focus(); await page.keyboard.down('KeyJ');
    const box = await page.locator('canvas').boundingBox();
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2); await page.mouse.down();
    await call(page, 'barrier'); await call(page, 'keep');
    const kept = await call(page, 'state'), status = await call(page, 'storage');
    assert(status.available && (status.persistent || status.evictable), 'storage reports its eviction status');
    await page.reload(); await page.evaluate(() => window.game);
    assert.equal((await call(page, 'state')).hash, kept.hash, 'durable save survives reload');
    await call(page, 'advance', 1);
    await page.keyboard.press('KeyJ'); await page.mouse.down(); await page.mouse.up();
    await call(page, 'barrier');
    assert.deepEqual((await call(page, 'settings')).keys, { KeyJ: 'right', Space: 'gust' }, 'rebindings survive reload');
    assert.equal((await call(page, 'settings')).volumes.master, 425, 'volume survives reload');
    await page.close();
    page = await durableOpen();
    assert.equal((await call(page, 'state')).hash, kept.hash, 'durable save survives a closed and reopened page');
    await call(page, 'advance', 1);
    await assert.rejects(call(page, 'stopDuringKeep'), /E0741: storage is unavailable/);
    await page.close(); page = await durableOpen();
    assert.equal((await call(page, 'state')).hash, kept.hash, 'an interrupted transaction leaves the old save');
    const authors = Object.keys((await held(page)).blobs);
    const original = await page.evaluate(async () => {
      const request = indexedDB.open('exact-game-small-store', 1), db = await new Promise((resolve, reject) => { request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      const get = db.transaction('blobs').objectStore('blobs').get('whole-save'); await new Promise(resolve => { get.onsuccess = resolve; }); db.close();
      return [...new Uint8Array(get.result)];
    });
    const refused = await foreign(page, original, 16);
    let reported = await reopened(page);
    assert(reported.some(value => /fix:/.test(value)), `the load refusal reaches onError with its fix: ${reported}`);
    assert.notEqual((await call(page, 'state')).hash, kept.hash, 'a refused save starts a fresh world');
    let store = await held(page);
    assert.deepEqual(store.kept.map(row => [row.key.slice(0, 2), row.save, row.identity, row.sha]), [[['refused', 'whole-save'], 'whole-save', refused.identity, refused.sha]], 'the refused bytes are kept exactly, once, in the store\'s own place under their save and identity');
    assert.deepEqual(Object.keys(store.blobs), authors, 'nothing is written beside the author\'s blobs');
    const read = await page.evaluate(async () => { const row = await (await window.game).refused(); return { save: row.save, identity: row.identity, sha: [...new Uint8Array(await crypto.subtle.digest('SHA-256', row.bytes))].map(b => b.toString(16).padStart(2, '0')).join('') }; });
    assert.deepEqual(read, { save: 'whole-save', identity: refused.identity, sha: refused.sha }, 'refused() gives the kept bytes and their identity');
    await reopened(page);
    assert.deepEqual((await held(page)).kept, store.kept, 'a reload still has the refused bytes');
    const later = await foreign(page, original, 17);
    reported = await reopened(page);
    assert(reported.some(value => /one is kept already.*stays where it is.*fix:/.test(value)), `a later refusal is reported as not kept: ${reported}`);
    assert.deepEqual((await held(page)).kept, store.kept, 'a later refusal never replaces the kept copy');
    assert.equal((await held(page)).blobs['whole-save'], later.sha, 'the later refused save stays where it is');
    await assert.rejects(call(page, 'keep'), /stays where it is/, 'a keep is refused while it does');
    await call(page, 'forget'); await call(page, 'keep');
    store = await held(page);
    assert.notEqual(store.blobs['whole-save'], later.sha, 'a reset replaces it, and keeping is on again');
    assert.deepEqual(store.kept.map(row => row.sha), [refused.sha], 'a reset leaves the kept copy');
    await call(page, 'forgetRefused');
    assert.deepEqual((await held(page)).kept, [], 'forgetRefused removes it');
    // A quota with room to replace a large refused save with a fresh one, and not to hold two of it: the
    // stand-in quota, since headless Chromium's quota override answers and does not bind.
    const large = await foreign(page, original, 16, 4 << 20), room = (4 << 20) / 2;
    await page.evaluate(room => sessionStorage.setItem('room', String(room)), room);
    try {
      reported = await reopened(page);
      assert(reported.some(value => /fix:/.test(value) && !/E0742/.test(value)) && reported.some(value => /E0742: storage quota refused.*stays where it is.*fix:/.test(value)), `the load's refusal and the storage's are both reported: ${reported}`);
      assert.deepEqual((await held(page)).kept, [], 'a copy that cannot be written is not kept');
      assert.equal((await held(page)).blobs['whole-save'], large.sha, 'the refused save stays where it is');
      await call(page, 'advance', 1);
      await assert.rejects(call(page, 'keep'), /stays where it is.*fix:/, 'the session runs fresh and refuses a keep, saying why');
      await call(page, 'forget'); await call(page, 'keep');
      assert.notEqual((await held(page)).blobs['whole-save'], large.sha, 'a reset replaces it within the quota, and keeping is on again');
    } finally { await page.evaluate(() => sessionStorage.removeItem('room')); }
  } finally { await Promise.all(pages.filter(p => !p.isClosed()).map(p => p.close())); }
}
