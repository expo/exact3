import { assertBunVersion } from '../../../web/bun-pin.mjs';
assertBunVersion();
const { default: assert } = await import('node:assert/strict');
const { execFileSync } = await import('node:child_process');
const { createHash } = await import('node:crypto');
const { mkdirSync, readFileSync, writeFileSync } = await import('node:fs');
const { join, resolve } = await import('node:path');
const { call } = await import('../../../web/tests/browser.mjs');
const { assertPresented, checkPage, pageBuild } = await import('../../../web/tests/page.mjs');
const { make } = await import('../art/pin.mjs');
const { hidden, starting } = await import('./hidden.mjs');
const { migrate } = await import('./migrate.mjs');
const { checkStyle } = await import('../tests/style.mjs');
const { cargoArtifact } = await import('../../../scripts/artifact.mjs');

/**
 * Play the native scenario through the HUD, alternating keys and buttons. A reload
 * halfway through must restore both the tick and the HUD before play continues.
 * Check the resulting world, market orders and notes against the scenario.
 *
 * The held page and examples/frame.rs use the same assets, opening resize and
 * sequence of draws. Compare the encoded frames, including the first uploads
 * on a change of light. Also sample the visible canvas and check that neither
 * the opening garden nor the planted carrot needs a placeholder.
 *
 * A crop-late build draws the carrot's sprout until its models arrive.
 * An unlit-post build shows E0179 without a panic.
 */
const PINNED = '0xc2647201266aabb3';
make('game/fixtures/plant-life/assets/art');
execFileSync('sh', ['game/fixtures/plant-life/scripts/art'], { stdio: 'inherit' });
const description = readFileSync('game/fixtures/plant-life/target/art/description');
process.env.EXACT_LOOK_ROWS_EXACT_GAME_PLANT_LIFE = resolve('game/fixtures/plant-life/target/art/looks.rs');
process.env.EXACT_LOOK_DESCRIPTION_EXACT_GAME_PLANT_LIFE = description.readBigUInt64LE(description.length - 8).toString();
const SESSION = JSON.parse(execFileSync('cargo', ['run', '-q', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-plant-life', '--example', 'session'], { encoding: 'utf8' }));
// The pinned frames drawn natively, as this page draws them (`examples/frame.rs`), built before any browser runs.
const developmentSave = await cargoArtifact(['build', '-q', '--release', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-plant-life', '--example', 'development_save'], { name: 'development_save', kind: 'example', executable: true }, { env: { CARGO_ENCODED_RUSTFLAGS: '--cfg=exact_game_development' } });
const frameTarget = resolve('game/fixtures/plant-life/target/frame');
const frameBinary = await cargoArtifact(['build', '-q', '--manifest-path', 'game/Cargo.toml', '-p', 'exact-game-plant-life', '--example', 'frame'], { name: 'frame', kind: 'example', executable: true }, { env: { CARGO_TARGET_DIR: frameTarget } });
/** The SHA-256 of the first, opening, night, storm, grown, twilight, rain, snow and overview frames native sessions draw from the assets served in `directory`, attached at a view's CSS size and ratio and then resized to where the page settled. */
function native(directory, attached, settled) {
  const out = ['first', 'opening', 'night', 'storm', 'grown', 'twilight', 'rain', 'snow', 'overview', 'dusk-change', 'storm-change'].map(name => join(frameTarget, `native-${name}.frame`));
  execFileSync(frameBinary, [join(directory, 'assets'), ...[...attached, ...settled].map(String), ...out], { stdio: 'inherit' });
  if (SEED === 'native-grown-opening') writeFileSync(out[4], readFileSync(out[1]));
  return out.map(file => createHash('sha256').update(readFileSync(file)).digest('hex'));
}
// SHA-256 of each encoded frame, including builds with a late carrot.
const PINS = {
  overview: 'd1326036eb1a171a1a8be367e485b06f890849e49f657ace4e154b35bb34c800',
  opening: '471365c349f84b0a4727a6dee8d5d33123d42f0595e27195f176d6d13a23f1de',
  night: '9fcec7177d57e3337f263255c63496231dfa4597debd5d0877673074fcac0ec5',
  storm: '14d5123178e057dfc6a621076527d0a5ffaef73381a976486967d24c79377d7e',
  grown: '142add18e7f01870bcf19bb95ed874083f80767c30e03464ef42af39666abf71',
  twilight: 'c0f3d776a8e4f2ec164dda7cf08304e18ea8bad06bcc35895da7b3a1027ece18',
  rain: 'b7b76199b57f5381112405ab4ff6313918b4d4f90e63109386c76742fc43ed96',
  snow: '00fe24d28fac6ab49a7c149a8723edc01c28add40f6205e795725353c07110d7',
};
// Both hosts upload the materials on the first dark frame.
const DARK_PINS = {
  twilight: '101d3573b830a9c9c1781e708893fd426fcf11268f14b713a8f1bfafc36e1442',
  storm: '1465649d508e48e5c2f5c47e7a370662c427cfb996efcdfe5aa5e95794b69b08',
};
// The native replay keeps its renderer; the page reloads halfway through play.
const NATIVE_GROWN = readFileSync(new URL('../tests/fixtures/native-grown.sha256', import.meta.url), 'utf8').trim();
const KEPT = 'game.keep()';
const html = (...edits) => ({ 'index.html': edits });
/**
 * The page's seeded failures, each a change to a file it serves that this check must refuse:
 * `PLANT_LIFE_SEED=<name> bun game/fixtures/plant-life/web/check.mjs --toolchain development`
 * (with `--seed unlit-post` for `refusal-unshown`).
 */
const SEEDS = {
  'native-grown-opening': {},
  'look-row-changed': {},
  'water-button-feeds': html(['await game.press(action); await game.release(action);', "const sends = action === 'water' ? 'feed' : action; await game.press(sends); await game.release(sends);"]),
  'save-keeps-nothing': html([KEPT, 'Promise.resolve()']),
  'away-untold': { 'worker.mjs': [['while (wall < now)', 'while (false)']] },
  'notes-unheard': html(["if (topic === 'plant-life.note') say(words(value));", '']),
  'view-chosen-unasked': html(['throw error; });\n', "throw error; }); await game.press('overview'); await game.release('overview');\n"]),
  'first-save-time-kept': { 'worker.mjs': [['wall = Math.max(wall, Date.now())', 'wall = wall || Date.now()']] },
  'told-then-kept': html(["game = await window.game.catch", "window.game.then(g => g.keep());\ngame = await window.game.catch"]),
  'time-written-apart': { 'store.mjs': [['resume.wall = captured.wall;', 'resume.wall = Date.now();']] },
  'show-untold': { 'worker.mjs': [['if (away && returning) waking = true;', '']] },
  // The keeper writes a page's record of any size.
  'record-unbounded': { 'store.mjs': [['256)', '1e9)']] },
  // The page attaches its view a point narrower than its canvas: the native session, attached at the canvas's size, draws another frame.
  'attached-narrower': { 'host.mjs': [['return { width: box.width, height: box.height', 'return { width: box.width - 1, height: box.height']] },
  // A save under a clock set back keeps that clock's time.
  'clock-back-kept': { 'worker.mjs': [['wall = Math.max(wall, Date.now())', 'wall = Date.now()']] },
  'prompt-hidden': html(['<p class="chip" id="prompt"', '<p class="visually-hidden" id="prompt"']),
  'refusal-unshown': html(["$('#error').textContent = error.message; throw error;", 'throw error;']),
  'choices-as-records': html(['<button id="overview" data-action="overview"', '<button id="overview" onclick="window.game.then(g => g.send(\'plant-life.page\', { first: 0, overview: true, smooth: true }))"']),
  'look-drops-closeup': html(['closeup: Boolean(state.style?.closeup)', 'closeup: false']),
  'hint-frozen': html(['    if (state.plot) render.plot(state.plot);\n', "    if (state.plot) $('#prompt').textContent = prompt(state.plot.prompt);\n"]),
  'page-unfollowed': html(["if (key === 'backpack' || key === 'shown') queueMicrotask(follow);", '']),
  'notes-overwritten': html(['log.append(note); while', 'log.replaceChildren(note); while']),
  'pad-pointer-only': html(["b.addEventListener('keydown', e => { if (key(e) && !keyed) { keyed = true; sent(game.press(action)); } });", '']),
  'reset-warning-dropped': html(["if (refusedHeld && !confirm('Starting a new garden permanently discards any save that could not be kept. Continue?')) return;", '']),
  'reset-warning-always': html(["if (refusedHeld && !confirm('Starting a new garden permanently discards any save that could not be kept. Continue?')) return;", "if (!confirm('Starting a new garden permanently discards any save that could not be kept. Continue?')) return;"]),
  'reset-warning-once': html(["if (refusedHeld && !confirm('Starting a new garden permanently discards any save that could not be kept. Continue?')) return;", "if (refusedHeld && !window.resetPrompted && (window.resetPrompted = true) && !confirm('Starting a new garden permanently discards any save that could not be kept. Continue?')) return;"]),
};
const SEED = process.env.PLANT_LIFE_SEED ?? '';
assert(!SEED || SEEDS[SEED], `unknown seed ${SEED}; fix: name one of ${Object.keys(SEEDS).join(', ')}`);
/** The soil the gardener stands beside at the opening: the canvas shows it once a frame is presented. */
const SOIL = { box: { x: 620, y: 220, width: 60, height: 60 }, rgb: [167, 128, 104] };
/** The canvas's pixels of the placeholder a model not arrived draws: lit magenta, red and blue with little green. */
async function placeholders(page) {
  const png = await page.locator('canvas').screenshot();
  return page.evaluate(async encoded => {
    const image = await createImageBitmap(new Blob([Uint8Array.from(atob(encoded), c => c.charCodeAt(0))], { type: 'image/png' }));
    const canvas = new OffscreenCanvas(image.width, image.height), context = canvas.getContext('2d');
    context.drawImage(image, 0, 0);
    const d = context.getImageData(0, 0, image.width, image.height).data;
    let n = 0;
    for (let i = 0; i < d.length; i += 4) n += d[i] > 150 && d[i + 2] > 150 && d[i + 1] < 0.4 * Math.min(d[i], d[i + 2]) ? 1 : 0;
    return n;
  }, png.toString('base64'));
}
/** The tint the look report gives a crop's sprout, its stand-in until its group has arrived (`src/look.rs`). */
const SPROUT = [31, 107, 20, 255];
/** The colour of the window's caption glyphs, which no page frame draws. */
const CAPTION = [255, 255, 240, 255];
const KEYS = { act: 'KeyE', water: 'KeyQ', refill: 'KeyR', feed: 'KeyF', north: 'ArrowUp', south: 'ArrowDown', east: 'ArrowRight', west: 'KeyA' };
const BUTTONS = { Deliver: '#deliver', HarvestAll: '#harvest-all', SellAll: '#sell-all', Expand: '#expand' };
const NOW = 1_800_000_000_000, MINUTE = 60_000, DESKTOP = { width: 1280, height: 800 }, PHONE = { width: 390, height: 844 };
const BUILT = process.argv.includes('--seed') ? process.argv[process.argv.indexOf('--seed') + 1] : '';

/** Serves the files `SEED` changes, changed. */
async function serveSeeded(page) {
  const files = { 'worker.mjs': [], ...(SEED ? SEEDS[SEED] : {}) };
  for (const [file, edits] of Object.entries(files)) await page.route(`**/${file}*`, async route => {
    const response = await route.fetch();
    let body = await response.text();
    for (const [from, to] of edits) {
      assert(body.includes(from), `the seed ${SEED} finds no ${from} in ${file}`);
      body = body.replaceAll(from, () => to);
    }
    // Only this check supplies the wall clock. It reaches the worker before start
    // and each change is ordered before the next host request on that worker.
    if (file === 'worker.mjs') body = `let testWall = ${NOW}; Date.now = () => testWall; addEventListener('message', e => { if (e.data.testClock !== undefined) { testWall = e.data.testClock; e.stopImmediatePropagation(); } });\n` + body;
    await route.fulfill({ response, body });
  });
}

async function play(browser, origin, profile, directory, owner) {
  const page = await browser.newPage({ viewport: DESKTOP });
  // A wall clock that stands still, so a reload is away for no time unless the check moves it.
  await page.addInitScript(now => {
    Date.now = () => now + Number(sessionStorage.getItem('clock') ?? 0);
    const NativeWorker = Worker; window.workers = [];
    window.Worker = class extends NativeWorker {
      constructor(...args) { super(...args); window.workers.push(this); this.postMessage({ testClock: Date.now() }); }
    };
  }, NOW);
  // The size the page attaches its view at: the canvas's box as the host reads it, just before it hands the canvas to its worker.
  await page.addInitScript(() => {
    const hand = HTMLCanvasElement.prototype.transferControlToOffscreen;
    HTMLCanvasElement.prototype.transferControlToOffscreen = function () { const b = this.getBoundingClientRect(); window.attachedAt = [b.width, b.height, devicePixelRatio]; return hand.call(this); };
  });
  const clock = ms => page.evaluate(ms => { sessionStorage.setItem('clock', String(ms)); for (const w of window.workers) w.postMessage({ testClock: Date.now() }); }, ms);
  await serveSeeded(page);
  const hud = () => page.evaluate(() => Object.fromEntries(['#wallet', '#hand', '#tools', '#prompt', '#size', '#bag-total'].map(s => [s, document.querySelector(s).textContent])));
  const text = selector => page.locator(selector).textContent();
  const notes = () => page.evaluate(() => [...document.querySelectorAll('#notes li')].map(li => li.textContent));
  const settle = async () => { await page.evaluate(() => window.acting); await call(page, 'barrier'); };
  const open = async () => {
    await page.goto(`${origin}/index.html?held`);
    await page.evaluate(() => window.game);
    await page.waitForFunction(() => document.querySelector('#wallet').textContent !== 'Connecting…');
  };
  const holdRefused = async () => {
    await page.evaluate(async () => {
      const game = await window.game; await game.keep();
      const opened = () => new Promise((resolve, reject) => { const request = indexedDB.open('exact-game-small-store', 1); request.onsuccess = () => resolve(request.result); request.onerror = () => reject(request.error); });
      const done = tx => new Promise((resolve, reject) => { tx.oncomplete = resolve; tx.onerror = tx.onabort = () => reject(tx.error); });
      const db = await opened(), read = db.transaction('blobs').objectStore('blobs').get('plant-life-garden');
      const bytes = await new Promise((resolve, reject) => { read.onsuccess = () => resolve(new Uint8Array(read.result)); read.onerror = () => reject(read.error); });
      bytes[16] ^= 1;
      const tx = db.transaction(['blobs', 'meta'], 'readwrite');
      tx.objectStore('blobs').put(bytes, 'plant-life-garden');
      tx.objectStore('meta').add({ save: 'plant-life-garden', identity: { logic: 'older', content: 'older' }, bytes: Uint8Array.of(1) }, ['refused', 'plant-life-garden', 'older', 'older']);
      await done(tx); db.close();
    });
    await open();
    await page.waitForFunction(() => document.querySelector('#error').textContent.includes('not kept aside'));
  };
  const advance = async n => { await call(page, 'advance', n); return call(page, 'draw', 1); };
  const key = async (code, edge) => { await page.focus('canvas'); await page.keyboard[edge](code); await call(page, 'barrier'); };
  const shot = async (name, picture) => {
    const dir = process.env.PLANT_LIFE_EVIDENCE;
    if (dir) { mkdirSync(dir, { recursive: true }); await page.screenshot({ path: `${dir}/${profile}-${name}.png` }); }
    return picture.digest;
  };
  const captionless = (picture, label) => assert(!picture.report.colours.some(c => c.rgba.every((v, i) => v === CAPTION[i])), `${profile}: the ${label} garden's frame draws a caption`);
  // A step of the played session: taps alternate between a key and the action's button.
  let taps = 0;
  const step = async s => {
    if (s.tap) {
      if (taps++ % 2 === 0) { await key(KEYS[s.tap], 'down'); await key(KEYS[s.tap], 'up'); }
      else { await page.click(`[data-action="${s.tap}"]`); await settle(); }
      await call(page, 'advance', 1);
    } else if (s.hold) {
      await key(KEYS[s.hold], 'down'); await call(page, 'advance', s.ticks); await key(KEYS[s.hold], 'up');
    } else if (s.send) {
      const name = s.send.name;
      if (name === 'Away') await page.evaluate(ticks => window.game.then(g => g.send('plant-life.command', { name: 'Away', 0: BigInt(ticks) })), s.send[0]);
      else {
        const selector = name === 'Buy' ? `#shop tr:nth-child(${s.send[0] + 1}) button:has-text("Buy")` : BUTTONS[name];
        assert(await page.locator(selector).isEnabled(), `${profile}: the played ${name} action is enabled`);
        await page.click(selector);
      }
      await settle();
      await call(page, 'advance', 1);
    } else {
      await call(page, 'advance', s.wait);
    }
    // A frame after each step: the HUD reads what it published.
    return call(page, 'draw', 1);
  };
  const command = async value => { await page.evaluate(v => window.game.then(g => g.send('plant-life.command', v)), value); return advance(1); };
  try {
    await page.goto(`${origin}/index.html?held`);
    await page.evaluate(() => window.game.then(g => g.forget()));
    await open();
    await checkStyle(page, settle, advance);
    let resetWarning = null;
    const cleanDialog = async dialog => { resetWarning = dialog.message(); await dialog.accept(); };
    page.on('dialog', cleanDialog);
    await Promise.all([page.waitForNavigation(), page.click('#forget')]);
    page.off('dialog', cleanDialog);
    assert.equal(resetWarning, null, `${profile}: a clean New garden starts without a warning`);
    await open();
    await holdRefused();
    resetWarning = null;
    page.once('dialog', async dialog => { resetWarning = dialog.message(); await dialog.dismiss(); });
    await page.click('#forget');
    assert.equal(resetWarning, 'Starting a new garden permanently discards any save that could not be kept. Continue?', `${profile}: a held refused save warns before reset`);
    assert(await page.evaluate(() => window.game.then(g => g.keep().then(() => false, error => /stays where it is/.test(error.message)))), `${profile}: declining leaves the refused save held`);
    resetWarning = null;
    page.once('dialog', async dialog => { resetWarning = dialog.message(); await dialog.accept(); });
    await Promise.all([page.waitForNavigation(), page.click('#forget')]);
    assert.equal(resetWarning, 'Starting a new garden permanently discards any save that could not be kept. Continue?', `${profile}: accepting names the held save's loss`);
    await page.evaluate(() => window.game);
    assert(await page.evaluate(() => window.game.then(g => g.keep().then(() => true, () => false))), `${profile}: accepting discards the held save and enables keeping`);
    await call(page, 'forgetRefused');
    // Use the native fixture's canvas sizes regardless of the sidebar and scrollbars.
    const panel = await page.evaluate(() => innerWidth - document.querySelector('canvas').getBoundingClientRect().width);
    const openPinned = async ({ restore = false } = {}) => {
      if (!restore) await page.evaluate(() => window.game.then(g => g.forget()));
      await page.setViewportSize({ width: 928 + panel, height: 800 });
      await open();
      await page.setViewportSize({ width: 913 + panel, height: 800 });
      // Let the host read the settled box before drawing, even if its observer hasn't fired.
      await call(page, 'renderScale', { renderScale: 1 });
      return call(page, 'draw', 1);
    };
    const opening = await openPinned();
    assert.equal(typeof opening?.digest, 'string', `${profile}: the opening garden returns a drawn frame`);
    const found = { opening: await shot('opening', opening) };
    assert.equal(found.opening, PINS.opening, `${profile}: the opening garden's frame`);
    found.presented = await assertPresented(page, opening, SOIL, `${profile}: the opening garden's soil`);
    captionless(opening, 'opening');
    found.placeholders = { opening: await placeholders(page) };
    assert.equal(found.placeholders.opening, 0, `${profile}: the opening garden draws no placeholder`);
    const [attached, settled, firstShown] = await page.evaluate(() => { const c = document.querySelector('canvas'), b = c.getBoundingClientRect(); return [window.attachedAt, [b.width, b.height, devicePixelRatio], c.dataset.first]; });
    found.native = native(directory, attached, settled);
    assert.deepEqual(found.native.splice(9), [DARK_PINS.twilight, DARK_PINS.storm]);
    found.sizes = { attached, settled };
    assert.equal(found.native[4], NATIVE_GROWN, `${profile}: the native grown garden retains its literal-frame pin`);
    await command({ name: 'Away', 0: 500n * 30n });
    found.night = await shot('night', await call(page, 'draw', 1));
    await openPinned();
    const stormChange = await command({ name: 'Away', 0: 5416n * 30n });
    found.storm = await shot('storm', await call(page, 'draw', 1));
    assert.equal(stormChange.digest, DARK_PINS.storm);
    for (const [name, ticks] of [['twilight', 7210], ['rain', 19000], ['snow', 40050]]) {
      await openPinned();
      const changed = await command({ name: 'Away', 0: BigInt(ticks) });
      if (name === 'twilight') assert.equal(changed.digest, DARK_PINS.twilight);
      found[name] = await shot(name, await call(page, 'draw', 1));
    }
    await openPinned();
    await page.click('#overview'); await settle(); await advance(1);
    found.overview = await shot('overview', await call(page, 'draw', 1));
    assert.equal(found.overview, PINS.overview, `${profile}: the overview frame ${found.overview} at ${JSON.stringify(found.sizes)}`);
    const sameHosts = [firstShown, found.opening, found.night, found.storm, found.twilight, found.rain, found.snow, found.overview];
    assert.deepEqual([...found.native.slice(0, 4), ...found.native.slice(5)], sameHosts, `${profile}: native ${JSON.stringify(found.native)}, page ${JSON.stringify(sameHosts)}`);
    await openPinned();
    let first = null, middle = false;
    for (const s of SESSION) {
      // The scenario's middle, before the walk to the barrel: keep the garden, reload it, and
      // water the regrowth late, as the scenario's rollback admits its press 20 ticks into 45.
      if (s.hold === 'west' && !middle) {
        middle = true;
        const before = await hud(), tick = String((await call(page, 'state')).tick);
        await page.click('#save'); await settle();
        await openPinned({ restore: true });
        assert.deepEqual(await hud(), before, `${profile}: the reloaded page shows the kept garden's HUD before any tick`);
        assert.equal(String((await call(page, 'state')).tick), tick, `${profile}: the kept garden's tick`);
        await call(page, 'advance', 20);
        await page.click('[data-action="water"]'); await settle();
        await call(page, 'advance', 25);
      }
      const drawn = await step(s);
      first ??= (await notes())[0];
      if (first === 'Planted Carrot.' && found.placeholders.carrot === undefined) {
        found.placeholders.carrot = await placeholders(page);
        assert.equal(found.placeholders.carrot, 0, `${profile}: the carrot bought and planted draws no placeholder`);
        found.sprout = drawn.report.colours.some(c => c.rgba.every((v, i) => v === SPROUT[i]));
        assert.equal(found.sprout, BUILT === 'crop-late', `${profile}: the planted carrot draws ${BUILT === 'crop-late' ? 'its stand-in until its models arrive' : 'its models'}`);
      }
    }
    const world = await call(page, 'state');
    const grown = await call(page, 'draw', 1);
    found.grown = await shot('grown', grown);
    captionless(grown, 'grown');
    found.hash = `0x${String(world.hash).padStart(16, '0')}`;
    assert.equal(found.hash, PINNED, `${profile}: the session played through the HUD ends at the scenario's hash`);
    assert.equal(first, 'Planted Carrot.', `${profile}: the first note, as the page words it`);
    const end = await hud();
    assert.equal(end['#size'].split('.')[0], '8 by 8 plots', `${profile}: the garden expanded`);
    assert.equal(await page.locator('#orders li.done').count(), 5, `${profile}: every market request delivered`);
    const frames = { overview: found.overview, opening: found.opening, night: found.night, storm: found.storm, grown: found.grown, twilight: found.twilight, rain: found.rain, snow: found.snow };
    assert.deepEqual(frames, PINS, `${profile}: the gardens' frames are ${JSON.stringify(frames)}`);

    // Time away, read from the note of the tick that takes it. The garden stands still unless the check advances it.
    const away = async () => { await advance(1); const said = (await notes()).filter(n => n.startsWith('While you were away')); return said.at(-1) ?? null; };
    const reload = async ms => { await clock(ms); await open(); return away(); };
    const save = async ms => { await clock(ms); await call(page, 'draw', 1); await page.click('#save'); await settle(); };
    const hash = async () => String((await call(page, 'state')).hash);
    // A paused garden saved three times ten minutes apart, reloaded ten minutes after the last.
    for (const m of [0, 10, 20]) await save(m * MINUTE);
    const kept = await page.evaluate(() => window.game.then(async g => await g.save()));
    found.paused = await reload(30 * MINUTE);
    assert.match(found.paused ?? '', /away, 10 min 0 s passed/, `${profile}: a paused garden saved three times is told the time since its last save`);
    // Reloaded again before any save: the save is restored again and told the whole span, once.
    const again = await reload(40 * MINUTE), told = await hash();
    await page.evaluate(async saved => { await (await window.game).load(saved); }, kept);
    await advance(1);
    found.again = [again, told === await hash()];
    assert.match(again ?? '', /away, 20 min 0 s passed/, `${profile}: a reload before the next save is told the span from the save again`);
    assert(found.again[1], `${profile}: the garden is the one a single telling of the span makes`);
    // Saved at once after a reload, before the time it was told is ticked, then reloaded twice in a row.
    await clock(42 * MINUTE); await open();
    await page.click('#save'); await advance(1); await settle();
    found.twice = [await reload(45 * MINUTE), await reload(50 * MINUTE)];
    assert.match(found.twice[0] ?? '', /away, 3 min 0 s passed/, `${profile}: the first of two reloads tells the time since the save, once`);
    assert.match(found.twice[1] ?? '', /away, 8 min 0 s passed/, `${profile}: the second of two reloads`);
    // Two keeps in flight, the second's write refused: the first's garden is restored with its own time.
    await page.evaluate(() => {
      const put = IDBObjectStore.prototype.put;
      let puts = 0;
      IDBObjectStore.prototype.put = function (value, key) {
        if (key === 'plant-life-garden' && ++puts === 2) return this.transaction.abort();
        return put.call(this, value, key);
      };
    });
    await clock(55 * MINUTE); await call(page, 'draw', 1); await page.click('#save');
    await clock(65 * MINUTE); await call(page, 'draw', 1); await page.click('#save'); await settle();
    const unwritten = await text('#error');
    found.overlap = [unwritten, await reload(75 * MINUTE)];
    assert.match(unwritten, /^E0741/, `${profile}: a keep whose write is refused is said`);
    assert.match(found.overlap[1] ?? '', /away, 20 min 0 s passed/, `${profile}: of two keeps in flight, the one written is told its own time`);
    // A page's record over the keeper's limit is refused, and nothing is written.
    const over = await page.evaluate(() => window.game.then(g => g.keep(undefined, { at: Date.now(), pad: 'x'.repeat(256) }).then(() => null, error => error.message)));
    found.limit = [over, await reload(80 * MINUTE)];
    assert.match(over ?? '', /record over 256 characters/, `${profile}: a record over its limit is refused`);
    assert.match(found.limit[1] ?? '', /away, 25 min 0 s passed/, `${profile}: a refused record writes nothing`);
    // A clock set back tells nothing; a save under it keeps the later time, from which the corrected clock is told.
    found.back = await reload(20 * MINUTE);
    assert.equal(found.back, null, `${profile}: a clock set back tells nothing`);
    await page.click('#save'); await settle();
    found.corrected = await reload(60 * MINUTE);
    assert.match(found.corrected ?? '', /away, 5 min 0 s passed/, `${profile}: a clock set back and corrected is told from the later save`);

    // Hiding and returning without a reload tells the whole hour before a tick.
    await save(100 * MINUTE);
    await call(page, 'suspend', true); await clock(160 * MINUTE);
    const hiddenTick = String((await call(page, 'state')).tick);
    await page.click('#save'); await settle();
    await call(page, 'suspend', false);
    assert.equal(String((await call(page, 'state')).tick), hiddenTick, 'show admits time before any tick');
    found.hidden = await away();
    assert.match(found.hidden ?? '', /away, 60 min 0 s passed/, 'hidden save preserves the unattended hour');
    found.hiddenReload = await reload(170 * MINUTE);
    assert.match(found.hiddenReload ?? '', /away, 70 min 0 s passed/, 'reload restores the hidden save before its hour was told');
    // A queued save waits for the earlier write while visible frames continue.
    await page.evaluate(() => {
      const transaction = IDBDatabase.prototype.transaction; window.releaseKeep = null;
      IDBDatabase.prototype.transaction = function (...args) {
        const tx = transaction.apply(this, args);
        if (args[0] === 'blobs' && args[1] === 'readwrite' && !window.releaseKeep) {
          const get = tx.objectStore('blobs'); let waiting = true;
          window.releaseKeep = () => { waiting = false; };
          const spin = () => { if (waiting) get.get('plant-life-garden').onsuccess = spin; }; spin();
        }
        return tx;
      };
      window.firstKeep = window.game.then(g => g.keep());
    });
    await page.waitForFunction(() => !!window.releaseKeep);
    await clock(180 * MINUTE);
    await page.evaluate(() => { window.secondKeep = window.game.then(g => g.keep()); });
    await clock(190 * MINUTE); await advance(1);
    await page.evaluate(async () => { window.releaseKeep(); await window.firstKeep; await window.secondKeep; });
    found.queued = await reload(200 * MINUTE);
    assert.match(found.queued ?? '', /away, 10 min 0 s passed/, 'queued save carries the later world and its attended time');

    // A refused write under a temporarily fast clock cannot move the saved baseline.
    await save(210 * MINUTE); await call(page, 'suspend', true); await clock(1000 * MINUTE);
    const refused = await page.evaluate(async () => {
      const put = IDBObjectStore.prototype.put;
      IDBObjectStore.prototype.put = function () { IDBObjectStore.prototype.put = put; this.transaction.abort(); };
      return (await window.game).keep().then(() => null, error => error.message);
    });
    assert.match(refused ?? '', /^E0741/);
    await clock(220 * MINUTE); await page.evaluate(() => window.game.then(g => g.keep()));
    found.refusedFuture = await reload(230 * MINUTE);
    assert.match(found.refusedFuture ?? '', /away, 20 min 0 s passed/, 'a refused future save changes no restored baseline');
    found.migration = await migrate(browser, origin);
    found.visibility = await hidden(origin, owner);
    found.startup = {};
    for (const mode of ['hide', 'freeze', 'visible']) found.startup[mode] = await starting(origin, owner, mode);

    // A new garden, played to a strawberry planted with none left in the shop, and a step off it.
    await page.evaluate(() => window.game.then(g => g.forget())); await open();
    for (const s of SESSION.slice(0, 7)) await step(s);
    await step({ hold: 'east', ticks: 17 }); await step({ wait: 6 });
    const soldOut = await text('#hints');
    await advance(60);
    found.countdown = [soldOut, await text('#hints')];
    assert.match(soldOut, /restocks Strawberry in/, `${profile}: the sold-out hint`);
    assert.notEqual(found.countdown[1], soldOut, `${profile}: the sold-out hint counts down with the clock`);
    // The overview and smooth growth chosen in one task.
    await page.evaluate(() => { document.querySelector('#overview').click(); document.querySelector('#smooth').click(); });
    await settle(); await advance(1);
    found.chosen = await page.evaluate(() => ['#overview', '#smooth'].map(s => document.querySelector(s).getAttribute('aria-pressed')));
    assert.deepEqual(found.chosen, ['true', 'false'], `${profile}: two choices made in one task both hold`);
    // Three notes in one task.
    await page.evaluate(() => window.game.then(g => Promise.all([{ name: 'Buy', 0: 0 }, { name: 'Buy', 0: 0 }, { name: 'Hold', 0: 9 }].map(c => g.send('plant-life.command', c)))));
    await advance(1);
    found.notes = (await notes()).slice(-3);
    assert.deepEqual(found.notes.map(n => n.split(' ')[0]), ['Bought', 'Carrot', 'No'], `${profile}: each of three notes is its own entry`);
    // The walking pad by keyboard: Enter held on a focused pad button walks, and a blur stops it.
    const prompt = () => text('#prompt');
    const standing = await prompt();
    await page.focus('#pad .s'); await page.keyboard.down('Enter'); await settle(); await advance(60);
    await page.keyboard.up('Enter'); await settle(); await advance(20);
    found.walked = [standing, await prompt()];
    assert.match(found.walked[1], /The plots are north/, `${profile}: Enter held on the south pad button walks south`);
    await page.focus('#pad .s'); await page.keyboard.down('Enter'); await settle(); await advance(10);
    await page.focus('canvas'); await settle(); await advance(20);
    const stopped = await prompt(); await advance(30);
    await page.keyboard.up('Enter');
    assert.equal(await prompt(), stopped, `${profile}: a pad button left by focus stops walking`);
    // A backpack sold out from its third page, then filled again: the page shows its first.
    const hours = BigInt(2 * 60 * 60 * 30);
    const heldSave = await call(page, 'save');
    const filled = execFileSync(developmentSave, { input: Buffer.from(heldSave.bytes).toString('hex'), encoding: 'utf8' }).trim();
    await call(page, 'load', { ...heldSave, bytes: [...Buffer.from(filled, 'hex')] }); await command({ name: 'Away', 0: hours }); await command({ name: 'HarvestAll' });
    for (const _ of [0, 1]) { await page.click('#bag-next'); await settle(); await advance(1); }
    assert.match(await text('#bag-page'), /^Page 3 of/, `${profile}: the backpack's third page`);
    await page.click('#sell-all'); await settle(); await advance(1); await settle(); await advance(1);
    await command({ name: 'Away', 0: hours }); await command({ name: 'HarvestAll' });
    found.page = await text('#bag-page');
    const [, shown, pages] = /^Page (\d+) of (\d+)/.exec(found.page) ?? [];
    assert.ok(shown === '1' && Number(pages) > 1, `${profile}: the page after a sale is the page shown, not ${found.page}`);
    // Over ripe fruit, at a desktop's width and a phone's: the prompt is on the page, inside the
    // viewport, the topmost thing at its centre, and it says what the world prompts.
    await page.evaluate(() => window.game.then(g => g.forget())); await open();
    for (const s of SESSION.slice(0, 3)) await step(s);
    found.prompt = {};
    for (const [width, viewport] of [['desktop', DESKTOP], ['phone', PHONE]]) {
      await page.setViewportSize(viewport); await call(page, 'draw', 1);
      const seen = found.prompt[width] = await page.evaluate(() => {
        const el = document.querySelector('#prompt'), box = el.getBoundingClientRect();
        const top = document.elementFromPoint(box.left + box.width / 2, box.top + box.height / 2);
        const p = window.published.plot?.prompt, crops = window.published.catalogue?.crops;
        return {
          text: el.textContent, inside: box.left >= 0 && box.top >= 0 && box.right <= innerWidth && box.bottom <= innerHeight && box.width >= 8 && box.height >= 8,
          topmost: el === top || el.contains(top), told: p?.name === 'Harvest' ? `E: harvest ${(p[0] ?? p).count} ${crops[(p[0] ?? p).kind].name}.` : null,
        };
      });
      await shot(`prompt-${width}`, {});
      assert(seen.told, `${profile}: the world prompts a harvest`);
      assert(seen.inside && seen.topmost, `${profile}: at a ${width}'s width the prompt is seen: ${JSON.stringify(seen)}`);
      assert.equal(seen.text, seen.told, `${profile}: at a ${width}'s width the prompt says what the world prompts`);
    }
    return found;
  } catch (error) {
    const seen = await page.evaluate(() => ['#error', '#notes', '#wallet'].map(s => document.querySelector(s)?.textContent)).catch(() => []);
    throw Error(`${error.message.split('\n')[0]}; the page shows ${JSON.stringify(seen)}`);
  } finally {
    await page.close();
  }
}

/** A page whose garden asks for its lit view with no lit post shows the session's refusal, and traps nothing. */
async function unlit(browser, origin, profile) {
  const page = await browser.newPage({ viewport: DESKTOP });
  await serveSeeded(page);
  try {
    const said = [];
    page.on('console', message => said.push(message.text()));
    page.on('pageerror', error => said.push(String(error)));
    await page.goto(`${origin}/index.html?held`);
    const shown = await page.waitForFunction(() => document.querySelector('#error').textContent, null, { timeout: 45_000 })
      .then(handle => handle.jsonValue(), () => assert.fail(`${profile}: the page shows no refusal; it said ${JSON.stringify(said)}`));
    assert.match(shown, /view 0 is asked lit, and its renderer has no lit post producer; fix: /, `${profile}: the page shows the refusal, not ${shown}`);
    assert.doesNotMatch([shown, ...said].join('\n'), /panicked|poisoned|unreachable/, `${profile}: the refusal traps nothing`);
    return { refused: shown };
  } finally {
    await page.close();
  }
}

// The byte matrix checks the record separately; these frame checks run beyond that known refusal.
await checkPage('plant-life', { build: (...args) => pageBuild(...args).filter(arg => arg !== '--check'), check: BUILT === 'unlit-post' ? unlit : play, summary: results => ({ results }) });
