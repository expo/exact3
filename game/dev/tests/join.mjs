// The real panel, resident checker and Plant Life page meet on presented pixels (LLP 1183.012).
import { assertBunVersion } from '../../web/bun-pin.mjs';
assertBunVersion();
import { messageDrivers } from '../../web/tests/messages.mjs';
const { default: assert } = await import('node:assert/strict');
const { readFile } = await import('node:fs/promises');
const { loadavg } = await import('node:os');
const { chromium: choose } = await import('../../../tools/browser/launch.mjs');
const { Steps } = await import('../../web/tests/steps.mjs');
const { Owner } = await import('../../scripts/check-owner.mjs');
const { ownedDirectory, reportCleanup } = await import('../../scripts/check-resources.mjs');
const { serving } = await import('../serve.mjs');
const { checkerBinary } = await import('../checker.mjs');
const { make } = await import('../../fixtures/plant-life/art/pin.mjs');
const { copiedLooks, picture, delivery, observeRendering, sameCanvas } = await import('./join-delivery.mjs');
const { call, frames } = await import('../../web/tests/browser.mjs');
const { commandMeeting } = await import('./join-commands.mjs');
const { runSeed, seedReasons } = await import('./join-seeds.mjs');

const argv = process.argv, option = flag => argv.includes(flag) ? argv[argv.indexOf(flag) + 1] : '';
const seed = option('--seed'), count = Number(option('--count') || 200), runs = Number(option('--runs') || 3);
const SUN = 'Daylight/clear/sun_strength', COLOUR = 'Daylight/clear/sun_noon', FRAMING = 'Framing/garden/eye_height';
const tracked = 'game/fixtures/plant-life/looks/picture.scene', before = await readFile(tracked);
if (argv.includes('--seeds')) {
  for (const name of ['', 'table-bake', ...Object.keys(seedReasons)]) {
    const child = Bun.spawn([process.execPath, import.meta.path, ...(name ? ['--seed', name, '--count', '3', '--runs', '1', ...(name === 'delivery-not-restored' ? [] : ['--skip-deliveries'])] : [])], { stdout: 'pipe', stderr: 'pipe' });
    const [out, err, code] = await Promise.all([new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited]);
    if (code !== 0) {
      await Bun.stderr.write(out);
      await Bun.stderr.write(err);
    }
    assert.equal(code, 0, `${name || 'meeting'} exited with status ${code}`);
    assert(out.includes(name ? `"seedRefused":"${name}"` : '"meeting":"PASS"'), `${name}: no completed acceptance proof`);
    assert.deepEqual(await readFile(tracked), before, 'each meeting leaves the tracked file unchanged');
    console.log(out.split('\n').filter(line => /law11|"meeting"|seedRefused/.test(line)).join('\n'));
  }
  process.exit(0);
}
const owner = new Owner(), steps = new Steps('', owner);
let applied = false;
const result = await runSeed(owner, async () => {
  const { dir, file, original } = await copiedLooks(await ownedDirectory(owner).ready);
  make('game/fixtures/plant-life/assets/art');
  const live = await serving(['--game', 'plant-life', '--looks', dir, '--port', '0']);
  const { session, checker, server, origin, address } = live;
  const close = async () => { server.stop(true); await checker.close(); };
  const servingTicket = owner.acquire({ name: 'serving session', begin: () => live, release: close, force: close });
  await servingTicket.ready;
  try {
    assert.equal(session.dir.endsWith('/looks'), true, 'the page description supplies its look directory');
    assert.equal(session.last.part, (await readFile(`${live.dist}/looks`)).toString('hex'), 'the first part is the build look part');
    const browser = await steps.launch(choose({ needs: ['gpu'] }).executable, 'join');
    const garden = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    const rendering = await observeRendering(garden, browser, text => {
      if (seed === 'command-not-queued') {
        const changed = text.replace("invoke('input'); schedule(); return { ok: true, tick: String(at) };", "return { ok: true, tick: String(at) };");
        applied = changed !== text; return changed;
      }
      if (seed !== 'without-present') return text;
      const changed = text.replace("invoke('looks'); await draw(1, false);", "invoke('looks');");
      applied = changed !== text;
      return changed;
    });
    if (seed === 'subscriber-absent') await garden.route('**/index.html?held', async route => {
      const response = await route.fetch();
      const text = await response.text(), body = text.replace('<script type="module" src="/tune/page.mjs"></script>', '');
      applied = body !== text;
      await route.fulfill({ response, body });
    });
    if (seed === 'older-installed') await garden.route('**/tune/page.mjs', async route => {
      const response = await route.fetch();
      const text = await response.text(), body = text.replace('!(answer.revision > installed)', 'false');
      applied = body !== text;
      await route.fulfill({ response, body });
    });
    const ask = checker.ask.bind(checker), work = [];
    let tablePart;
    if (seed === 'table-bake') {
      const output = `${dir}/table-seed`;
      const child = Bun.spawn([await checkerBinary(), live.description, session.dir, '--bake', output], { stdout: 'ignore', stderr: 'inherit' });
      assert.equal(await child.exited, 0, 'the seed bakes a real world bundle from the look files');
      tablePart = (await readFile(output)).toString('hex');
    }
    checker.ask = async request => {
      if (seed === 'command-extent-ignored' && request.op === 'command' && request.value.includes('24')) { request = { ...request, value: request.value.replace('24', '18') }; applied = true; }
      const from = performance.now(), answer = await ask(request);
      work.push({ op: request.op, ms: performance.now() - from });
      if (seed === 'command-count-dropped' && request.op === 'describe') { for (const c of answer.commands) if (c.name === 'DevFill') { c.fields = []; applied = true; } }
      if (seed === 'command-hints-dropped' && request.op === 'describe') { answer.commands = []; applied = true; }
      if (seed === 'hints-dropped' && request.op === 'describe') for (const row of answer.rows) for (const field of row.fields) {
        applied ||= Boolean(field.hints?.extent);
        delete field.hints;
      }
      if (seed === 'table-bake' && request.op === 'edit' && answer.ok) { answer.part = tablePart; applied = true; }
      return answer;
    };
    const presents = () => garden.evaluate(() => window.tunePresented ?? []);
    await messageDrivers.development.run({ browser, origin });
    async function open() {
      await garden.goto(`${origin}/index.html?held`);
      await garden.evaluate(() => window.game);
      const connected = await garden.evaluate(() => Boolean(window.tuneFollowed));
      assert(connected, 'the subscriber is attached');
      await garden.waitForFunction(async revision => (await window.tuneFollowed).installed() >= revision, session.revision);
      await garden.evaluate(async () => { await (await window.tuneFollowed).settled(); });
      await call(garden, 'draw', 1);
      await frames(garden, 2);
      await garden.evaluate(async () => {
        const game = await window.game, install = game.looks;
        window.tunePresented = [];
        window.tuneInstalls = [];
        game.looks = async bytes => {
          const attempt = { bytes: [...bytes].map(b => b.toString(16).padStart(2, '0')).join('') };
          window.tuneInstalls.push(attempt);
          const from = Date.now();
          let result;
          try { result = await install(bytes); }
          catch (error) { attempt.error = String(error.message ?? error); throw error; }
          // Two animation frames include a paint after the worker's completed draw.
          await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
          window.tunePresented.push({ from, at: Date.now() });
          return result;
        };
      });
    }
    await open();
    const pinned = { ...await picture(garden), part: session.last.part };
    const openingEncoded = (await call(garden, 'draw', 1)).digest;
    console.log(JSON.stringify({ rendering: rendering() }));
    const references = new Map();
    const first = { revision: session.revision, part: session.last.part };
    const panel = await browser.newPage({ viewport: { width: 1100, height: 900 } });
    await panel.goto(address);
    await panel.locator('#status').filter({ hasText: /values in/ }).waitFor();
    const slider = panel.getByRole('slider', { name: 'sun_strength slider, sun, Daylight clear', exact: true }).first();
    assert.equal(await slider.count(), 1, 'hints produce the labelled sun slider');
    if (seed === 'table-bake') {
      await panel.getByRole('spinbutton', { name: 'sun_strength, sun, Daylight clear', exact: true }).fill('5');
      await garden.waitForFunction(() => window.tuneInstalls.at(-1)?.error, null, { timeout: 60_000 });
      await garden.evaluate(async () => { await (await window.tuneFollowed).settled(); });
      const attempt = await garden.evaluate(() => window.tuneInstalls.at(-1));
      assert(applied, 'the checker substituted the world bundle');
      assert.equal(attempt.bytes, tablePart, 'the substituted world bundle reaches page installation');
      assert.match(attempt.error, /the look part names description 0x[0-9a-f]+, and this build reads 0x[0-9a-f]+; bake the look rows with this build's description/, `the look-part reader refuses the world's description: ${attempt.error}`);
      sameCanvas(await garden.locator('canvas').screenshot(), pinned.png, 'decoder refusal retains the canvas from before installation', rendering);
      console.log(JSON.stringify({ seedRefused: seed, decoder: attempt.error, bytes: tablePart.length / 2, retainedPicture: true }));
      return;
    }
    const readings = [];
    const changed = async (control, action) => {
      const before = session.revision, n = (await presents()).length;
      const old = await control.inputValue();
      await control.evaluate(el => { el.tuneChanged = null; el.addEventListener('input', () => { el.tuneChanged = Date.now(); }, { once: true, capture: true }); });
      await action();
      const at = await control.evaluate(el => el.tuneChanged);
      assert(at !== null, `the pointer emits an input: ${old} -> ${await control.inputValue()}`);
      await garden.waitForFunction(n => (window.tunePresented?.length ?? 0) > n, n, { timeout: 60_000 });
      await garden.evaluate(async () => { await (await window.tuneFollowed).settled(); });
      assert(session.revision > before, 'the changed value has an answered revision');
      return (await presents()).at(-1).at - at;
    };
    for (let run = 0; run < runs; run++) {
      const times = [], load = loadavg(), ops = work.length;
      let previous = await picture(garden);
      await slider.scrollIntoViewIfNeeded();
      const box = await slider.boundingBox();
      assert(box.width > count + 48, 'the slider has one pointer position for every change');
      let release, answered;
      const delayed = new Promise(resolve => { answered = resolve; });
      const waiting = new Promise(resolve => { release = resolve; });
      const delay = async route => {
        const response = await route.fetch();
        answered();
        await waiting;
        await route.fulfill({ response });
      };
      for (let i = 0; i < count; i++) {
        if (i === count - 1) await panel.route('**/tune/set', delay);
        times.push(await changed(slider, async () => {
          // Stay inside the padded track; its end padding clamps adjacent positions to one value.
          await panel.mouse.move(box.x + 24 + (box.width - 48) * (i + 1) / (count + 1), box.y + box.height / 2);
          if (i === 0) await panel.mouse.down();
        }));
        const value = await slider.inputValue();
        const frame = await picture(garden);
        assert.notDeepEqual(frame.lit, previous.lit, `value ${value} changes the presented lit pixels; ${rendering()}`);
        previous = frame;
        if (run === 0 && [0, Math.floor(count / 2), count - 1].includes(i)) references.set(value, { frame, part: session.last.part, text: session.text.get('picture.scene') });
      }
      const sorted = times.toSorted((a, b) => a - b), operations = work.slice(ops);
      const reading = { run: run + 1, changes: count, load, median: sorted[Math.floor(count / 2)], p95: sorted[Math.ceil(count * 0.95) - 1], checker: Object.fromEntries(['rewrite', 'edit', 'describe'].map(op => [op, operations.filter(w => w.op === op).reduce((sum, w) => sum + w.ms, 0)])) };
      readings.push(reading);
      console.log(JSON.stringify({ law11: reading }));
      const before = (await presents()).length;
      await delayed;
      const back = panel.getByRole('button', { name: /Put back sun_strength, sun, Daylight clear to/ }).first();
      await back.focus();
      await panel.keyboard.press('Enter');
      const reverted = panel.waitForResponse(response => response.url().endsWith('/tune/revert'));
      release();
      assert.equal((await (await reverted).json()).ok, true, 'a put back pressed inside a drag follows its delayed set answer');
      await panel.mouse.up();
      await panel.unroute('**/tune/set', delay);
      await garden.waitForFunction(n => window.tunePresented.length > n, before);
      await garden.evaluate(async () => { await (await window.tuneFollowed).settled(); });
      sameCanvas(await garden.locator('canvas').screenshot(), pinned.png, 'Put back versus the canvas before this run’s first change', rendering);
    }
    const sun = panel.getByRole('spinbutton', { name: 'sun_strength, sun, Daylight clear', exact: true });
    await changed(sun, () => sun.fill('5'));
    console.log(JSON.stringify({ encodedFrame: { path: SUN, from: '3.4', to: '5', opening: openingEncoded, changed: (await call(garden, 'draw', 1)).digest } }));
    const current = await picture(garden);
    assert.equal((await session.set(SUN, '6', first.revision)).refused, 'stale', 'a stale look-row request is refused');
    await garden.evaluate(async answer => { const f = await window.tuneFollowed; f.hear({ data: JSON.stringify(answer) }); await f.settled(); }, first);
    sameCanvas(await garden.locator('canvas').screenshot(), current.png, 'an older revision cannot replace the newer picture', rendering);
    await open();
    sameCanvas(await garden.locator('canvas').screenshot(), current.png, 'reload versus the current session picture', rendering);
    // Whole values are sent through the same controls as a person uses.
    const colour = panel.getByRole('spinbutton', { name: 'sun_noon red, sun, Daylight clear', exact: true }).first();
    await changed(colour, () => colour.fill('0.5'));
    const framing = panel.getByRole('spinbutton', { name: 'eye_height, camera, Framing garden', exact: true });
    await changed(framing, () => framing.fill('8'));
    const savedFrame = await picture(garden);
    assert.deepEqual(session.changes.map(c => c.path).toSorted(), [SUN, `${COLOUR}/0`, FRAMING].toSorted());
    await panel.getByRole('button', { name: 'Save', exact: true }).click();
    await panel.locator('#status').filter({ hasText: /^Saved/ }).waitFor();
    const saved = await readFile(file, 'utf8');
    assert.equal(saved, original.replace('sun_strength: 3.4', 'sun_strength: 5').replace('sun_noon: [1.0, 1.0, 1.0]', 'sun_noon: [0.5, 1.0, 1.0]').replace('eye_height: 6.0', 'eye_height: 8'), 'save changes only the three value spans');
    if (argv.includes('--kill-after-save')) {
      console.log(JSON.stringify({ meetingSavedCopy: true, pid: process.pid }));
      process.kill(process.pid, 'SIGTERM');
      await new Promise(() => {});
    }
    if (!argv.includes('--skip-deliveries')) {
      const restore = seed !== 'delivery-not-restored';
      applied ||= !restore;
      await delivery(browser, file, saved, session.last.part, savedFrame, restore);
      for (const { text, part, frame } of references.values()) await delivery(browser, file, text, part, frame, restore);
      await delivery(browser, file, original, first.part, pinned, restore);
      assert.equal(await readFile(file, 'utf8'), saved, 'delivery samples preserve the serving look text');
    }
    await commandMeeting({ panel, garden, session, file, changed });
    console.log(JSON.stringify({ meeting: 'PASS', counts: { drags: runs * count, putBack: runs, stale: 1, reload: 1, saves: 1 }, readings }));
    await steps.close('join');
  } finally {
    assert.deepEqual(await readFile(tracked), before, 'the meeting leaves the tracked look file byte for byte');
    await owner.release(servingTicket);
  }
}, seed, () => applied);
reportCleanup(result);
process.exit(result.status);
