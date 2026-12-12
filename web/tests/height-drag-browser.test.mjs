import { expect, test } from 'bun:test';
import { existsSync, mkdtempSync, mkdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { resolve } from 'node:path';
import { cdpBrowser } from '../../tools/browser/launch.mjs';
import { traceStart } from './bar-driver.mjs';
import { firstPaintAfter, firstPresentationAfter, frameCategories, paintCategory, rendererAt, rendererFrames } from './bar-frames.mjs';
import { webPublisher } from './support/browser.mjs';

const root = resolve(import.meta.dir, '../..');
const exact = webPublisher(process.env.EXACT_HEIGHT_DRAG_PUBLISHER || undefined);
const byId = id => `document.querySelector('[data-testid="${id}"]')`;
const overdamped = JSON.parse(readFileSync(resolve(import.meta.dir, 'fixtures/height-drag-overdamped.json')));
const afterFrame = 'new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))';
const manifest = { name: 'Height drag', app: { id: 'dev.exact.web.height-drag', name: 'Height drag' } };

function contract({ bounds = false, count = 8, cold = null, scroller = false,
  keyed = false, removed = false, refused = false, marker = false, routes = 0,
  invalidated = false, bound = false, press = false } = {}) {
  const [settled, releases, reached, velocity] = cold ?? [false, 0, 0, 0];
  const layout = scroller
    ? 'scroll height=700 width=800 position="relative" testId="scroll"'
    : 'column height=700 width=800 position="relative"';
  const indent = removed || keyed ? '        ' : '      ';
  const sizing = invalidated ? '(shown ? "border-box" : "content-box")' : '"border-box"';
  const paths = routes > 1 ? '  tab other "/other" render=build\n' : '';
  const header = routes ? `routes nav\n  tab start "/" render=build\n${paths}\n` : '';
  const stop = bound ? 'fn snapStop(projected: number): number = projected < 270 ? 220 : 320\n\n' : '';
  return `${header}${stop}component App
  state sheetPx = ${bound && settled ? 220 : 320}
  state settled = ${settled}
  state releases = ${releases}
  state reached = ${reached}
  state speed = ${velocity}
  state shown = true
${press ? '  state presses = 0\n  action hit\n    presses = presses + 1\n' : ''}  action remove
    shown = false
${routes ? '  action follow(url: string)\n    nav = go(nav, url)\n' : ''}  action snap(height: number, velocity: number)
    settled = height + velocity * 0.15 < 270
    releases = releases + 1
    reached = ${refused ? 'height / (height - height)' : 'height'}
    speed = velocity
${bound ? '    sheetPx = snapStop(height + velocity * 0.15)\n' : ''}  view
    ${layout}${routes ? ' navigationKey=`\${top(nav).id}` navigate=follow' : ''}
${press ? '      text (presses.toString()) testId="presses"\n' : ''}${routes ? '      text top(nav).name testId="location"\n' : ''}      text \`\${releases}|\${reached}|\${speed}|\${settled}\` testId="receipt"
      for item in range(${count}) key=item
        text "retained" testId="sibling"
${removed || invalidated ? '      button press=remove testId="remove"\n        text "Change"\n' : ''}${removed ? '      if shown\n' : ''}${keyed ? '      for row in [1] key=row\n' : ''}${indent}column id="sheet" ${press ? 'role="button" aria-label="Sheet" press=hit ' : ''}testId="sheet" height=sheetPx width=260 position="absolute" bottom=0 left=0 box-sizing=${sizing} background-color="#ddeeff" transition="none"${bounds ? ' min-height=180 max-height=390' : ''}
${indent}  column heightDragFor="sheet" heightrelease=snap testId="handle" height=40 width=160 background-color="#8899aa"
${marker ? '      text "function attachHeightDrag(handle, deliver) {" testId="marker"\n' : ''}`;
}

async function publish(dir, name, text, dev, entry = 'index.html', drawer = false) {
  const app = resolve(dir, name), out = resolve(app, 'out');
  mkdirSync(app);
  const metadata = drawer ? {...manifest, web_drawers:{paint:{wasm:'paint.wasm', memory_pages:1}}} : manifest;
  writeFileSync(resolve(app, 'app.json'), JSON.stringify(metadata));
  if (drawer) {
    // An empty rectangle drawer with the version 3 signature for paint().
    writeFileSync(resolve(app, 'paint.wasm'), Buffer.from(
      'AGFzbQEAAAABDAJgAAF/YAN/f38BfwMDAgABBQQBAQEBBgcBfwBBgAgLBzEEBm1lbW9yeQIAC19faGVhcF9iYXNlAwALZHJhd19sYXlvdXQAAAhkcmF3X3J1bgABCg8CCABB5tLg5gYLBABBAAsAKxNleGFjdC5kcmF3ZXIubGF5b3V0eyJ2ZXJzaW9uIjozLCJhcmdzIjpbXX0=',
      'base64'));
  }
  writeFileSync(resolve(app, 'app.contract'), text);
  const child = Bun.spawn([exact, '--static-web', 'build', app, '--out', out, ...(dev ? ['--dev'] : []), '--json'],
    { cwd: root, stdout: 'pipe', stderr: 'pipe' });
  const [stdout, stderr, code] = await Promise.all([
    new Response(child.stdout).text(), new Response(child.stderr).text(), child.exited,
  ]);
  if (code) {
    const envelope = JSON.parse(stdout);
    throw Error(`${name} publication failed: ${envelope.findings.map(finding => finding.message).join(', ')}${stderr}`);
  }
  return readFileSync(resolve(out, entry), 'utf8');
}

async function browserPage(browser, url, ready = `(!!${byId('handle')}||!!${byId('other-handle')})`) {
  const {targetId, sessionId} = await browser.page();
  const call = (method, params) => browser.cdp.send(method, params, sessionId);
  async function evaluate(expression) {
    const result = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true });
    if (result.exceptionDetails) throw Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
    return result.result.value;
  }
  const errors = [];
  const listener = message => {
    if (message.sessionId === sessionId && message.method === 'Runtime.exceptionThrown') {
      errors.push(message.params.exceptionDetails.exception?.description);
    }
  };
  browser.cdp.listeners.push(listener);
  const page = { browser, call, evaluate, errors, async close() {
    browser.cdp.listeners.splice(browser.cdp.listeners.indexOf(listener), 1);
    await browser.cdp.send('Target.closeTarget', { targetId });
  }};
  try {
    await call('Page.enable');
    await call('Runtime.enable');
    await call('Emulation.setDeviceMetricsOverride', { width: 960, height: 840, deviceScaleFactor: 1, mobile: false });
    await call('Page.navigate', { url });
    for (let i = 0; i < 100; i++) {
      if (await evaluate(`document.readyState==='complete'&&(${ready})`)) return page;
      await Bun.sleep(10);
    }
    throw Error('Height-drag publication did not load');
  } catch (error) {
    await page.close();
    throw error;
  }
}

function input(page, touch, x, y, clock = 'controlled', pen = false) {
  const start = Date.now() / 1000;
  return (type, offset, ms, across = 0) => {
    const timestamp = clock === 'controlled' ? start + ms / 1000 : Date.now() / 1000;
    if (touch) {
      const touchPoints = ['down', 'move', 'second'].includes(type) ? [{ x, y: y + offset, id: 1 }] : [];
      if (type === 'second') touchPoints.push({ x: x + 60, y, id: 2 });
      const name = { down: 'touchStart', move: 'touchMove', up: 'touchEnd', cancel: 'touchCancel', second: 'touchStart' }[type];
      return page.call('Input.dispatchTouchEvent', { type: name, touchPoints, timestamp });
    }
    const name = { down: 'mousePressed', move: 'mouseMoved', up: 'mouseReleased' }[type];
    return page.call('Input.dispatchMouseEvent', {
      type: name, x: x + across, y: y + offset, button: 'left', pointerType: pen ? 'pen' : 'mouse',
      buttons: type === 'up' ? 0 : 1, clickCount: type === 'move' ? 0 : 1, timestamp,
    });
  };
}

async function listeners(page, expression) {
  const {result} = await page.call('Runtime.evaluate', {expression});
  try {
    const {listeners} = await page.call('DOMDebugger.getEventListeners', {objectId: result.objectId});
    return listeners.map(listener => listener.type).sort();
  } finally {
    await page.call('Runtime.releaseObject', {objectId: result.objectId});
  }
}

async function countMoves(page) {
  await page.evaluate(`globalThis.dragWork = (() => {
    const work = document.body.turnWork;
    if (!work) throw Error('development turn counters are missing');
    const target = ${byId('sheet')};
    const own = target.style;
    const original = CSSStyleDeclaration.prototype.setProperty;
    let height = 0, outside = 0, records = [];
    CSSStyleDeclaration.prototype.setProperty = function(name, ...args) {
      if (this === own && name === 'height') height++;
      else outside++;
      return original.call(this, name, ...args);
    };
    new MutationObserver(changes => records.push(...changes)).observe(document.body, {
      childList: true, characterData: true, attributes: true, subtree: true,
    });
    return () => {
      const result = {turns:work.turns, bindings:work.bindings, height, outside,
        targetStyle:records.filter(record => record.target === target && record.attributeName === 'style').length,
        unrelated:records.filter(record => record.target !== target ||
          !['style', 'data-exact-hold-height'].includes(record.attributeName)).length,
        holds: records.filter(record => record.target === target && record.attributeName === 'data-exact-hold-height').length};
      height = outside = 0;
      records = [];
      return result;
    };
  })()`);
  return () => page.evaluate('dragWork()');
}

// Independent weighted regression using the definition as pairwise differences.
// Units are CSS pixels per second. The last sixteen displayed samples can contribute.
function releaseVelocity(samples, now) {
  const recent = samples.slice(-16).filter(([time]) => now - time < 100);
  let covariance = 0, variance = 0;
  for (const [i, [time, height]] of recent.entries()) {
    for (const [earlier, previous] of recent.slice(0, i)) {
      const weights = (100 - now + earlier) * (100 - now + time);
      covariance += weights * (time - earlier) * (height - previous);
      variance += weights * (time - earlier) ** 2;
    }
  }
  return variance ? 1000 * covariance / variance : 0;
}

async function drag(page, { moves, touch, bounds, cancelled = '', refused = false,
  scroller = false, removed = false, pen = false, releaseOutside = false, invalidated = false },
  observeWork = false) {
  const { evaluate } = page;
  const handle = 'handle', target = 'sheet';
  const [x, y] = await evaluate(`(()=>{const b=${byId(handle)}.getBoundingClientRect();return [b.x+20,b.y+15]})()`);
  const height = () => evaluate(`${byId(target)}.getBoundingClientRect().height`);
  const receipt = () => evaluate(`${byId('receipt')}.textContent`);
  const before = await height(), send = input(page, touch, x, y, 'controlled', pen), samples = [];
  const opacity = () => evaluate(`getComputedStyle(${byId(target)}).opacity`);
  const ordinaryOpacity = await opacity();
  const work = observeWork ? await countMoves(page) : undefined;
  const atRest = await listeners(page, 'document');
  expect(await listeners(page, byId(handle)), 'only the handle has a drag listener at rest')
    .toContain('pointerdown');
  const start = await work?.();
  const refusedBefore = refused ? await evaluate('document.body.turnWork?.turns ?? null') : null;
  await evaluate(`{
    const handle = ${byId(handle)};
    const timestamps = window.heightDragTimestamps = [];
    for (const type of ['pointermove', 'pointerup']) {
      window.addEventListener(type, event => {
        if (event.isTrusted && event.isPrimary && event.target === handle) {
          timestamps.push([event.type, event.timeStamp]);
        }
      }, {capture: true, passive: true});
    }
  }`);
  await send('down', 0, 0);
  expect(await listeners(page, 'document'), 'height drag needs no document listeners').toEqual(atRest);
  const started = performance.now();
  const [origin] = moves[0];
  const readings = [];
  for (const [offset, time] of moves) {
    await send('move', offset, time);
    if (touch) await evaluate(afterFrame);
    // Recognition takes over at the first vertical move past four pixels.
    const wanted = Math.max(bounds ? 180 : 0, Math.min(bounds ? 390 : Infinity, before - offset + origin));
    expect(Math.abs(await height() - wanted), `height after move to ${offset}px`).toBeLessThanOrEqual(0.05);
    if (work) {
      const measured = await work();
      readings.push(measured);
      expect(measured, 'one target height write and zero turns, bindings or other writes per move')
        .toEqual({ turns: start.turns, bindings: start.bindings, height: 1, outside: 0, targetStyle: 1, unrelated: 0, holds: readings.length === 1 ? 1 : 0 });
    }
    expect(await opacity(), 'a drag move leaves the other target styles unchanged').toBe(ordinaryOpacity);
    expect(await receipt(), 'a move leaves action state unchanged').toBe('0|0|0|false');
    if (scroller) expect(await evaluate(`${byId('scroll')}.scrollTop`), 'the scroller keeps its offset').toBe(0);
    samples.push(wanted);
  }
  const [last, time] = moves.at(-1), end = time + 10;
  if (removed) {
    await evaluate(`globalThis.detachedSheet=${byId(target)};${byId('remove')}.click()`);
    expect(await evaluate(byId(handle))).toBeNull();
    expect(await evaluate('detachedSheet.style.height'), 'retirement releases the old inline height').toBe(`${before}px`);
    expect(await listeners(page, 'document'), 'removed handle leaves no document listeners').toEqual(atRest);
    expect(await listeners(page, 'detachedSheet.firstElementChild'), 'retirement removes contact listeners')
      .toEqual(['click', 'pointerdown']);
  } else if (invalidated) {
    await evaluate(`${byId('remove')}.click()`);
    expect(await evaluate(`${byId(handle)}.hasPointerCapture(1)`),
      'an ineligible target retires capture before release').toBe(false);
    expect(await height(), 'an ineligible target shows the accepted binding').toBe(before);
  } else if (cancelled === 'escape' || cancelled === 'second') {
    if (cancelled === 'second') await send('second', last, end - 5);
    else     await page.call('Input.dispatchKeyEvent', { type: 'keyDown', key: 'Escape', code: 'Escape', windowsVirtualKeyCode: 27 });
  } else if (cancelled === 'lost') {
    await evaluate(`${byId(handle)}.releasePointerCapture(1)`);
    await send('move', last + 1, end - 5);
  }
  await send(cancelled === 'cancel' ? 'cancel' : 'up', last, end, releaseOutside ? 240 : 0);
  if (touch) await evaluate(afterFrame);
  expect(await listeners(page, 'document'), 'released contact leaves no document listeners').toEqual(atRest);
  if (['cancel', 'lost'].includes(cancelled) || removed || refused || invalidated) {
    expect(await receipt(), 'aborted gesture delivers no release').toBe('0|0|0|false');
    if (!removed && !invalidated) expect(await height(), 'aborted gesture restores the authored height').toBe(before);
    if (refusedBefore !== null) {
      expect(await evaluate('document.body.turnWork.turns'), 'the refused action attempts one turn').toBe(refusedBefore + 1);
    }
    expect(page.errors).toEqual([]);
    return null;
  }
  const fields = (await receipt()).split('|');
  const timestamps = await evaluate('window.heightDragTimestamps');
  expect(timestamps.map(([type]) => type), 'one trusted pointer sample for each move and release')
    .toEqual([...moves.map(() => 'pointermove'), 'pointerup']);
  const reached = samples.at(-1);
  const heights = [...samples, reached];
  const velocity = releaseVelocity(timestamps.map(([, time], i) => [time, heights[i]]), timestamps.at(-1)[1]);
  expect(Number(fields[0]), 'release delivers once').toBe(1);
  expect(Math.abs(Number(fields[1]) - reached), 'release carries displayed height').toBeLessThanOrEqual(0.05);
  expect(Math.abs(Number(fields[2]) - velocity), 'release carries weighted CSS pixels per second').toBeLessThanOrEqual(8);
  expect(fields[3], 'action uses measured release velocity').toBe(String(reached + velocity * 0.15 < 270));
  expect(page.errors).toEqual([]);
  if (work) {
    const terminal = await work();
    expect(terminal.turns - start.turns, 'one turn per release').toBe(1);
    console.info(JSON.stringify({rows: await evaluate("document.querySelectorAll('[data-testid=sibling]').length"),
      moves: readings.length, styleWrites: readings.reduce((sum, row) => sum + row.height, 0),
      moveTurns: 0, moveBindings: 0, outsideWrites: 0, releaseEvents: 1, releaseTurns: 1, ms: performance.now() - started}));
  }
  return { height, reached, velocity: Number(fields[2]), settled: fields[3] === 'true' };
}

const missingPresentation = 'Chromium presentation feedback for the new height';

async function waitForHeightPresentation(evaluate, expectedHeight) {
  // Element Timing delivers the visible probe's render time after compositor feedback.
  // The probe is painted while the target is still held at the measured height.
  let timer;
  try {
    const height = await Promise.race([
      evaluate(`(async () => {
        await ${afterFrame};
        const height = ${byId('sheet')}.getBoundingClientRect().height;
        if (height !== ${expectedHeight}) return height;
        await new Promise(resolve => {
          const probe = document.createElement('span');
          probe.setAttribute('elementtiming', 'height-drag-presentation');
          probe.style.cssText = 'position:fixed;top:0;left:0;pointer-events:none;color:black;background:white';
          probe.textContent = '.';
          const observer = new PerformanceObserver(list => {
            if (!list.getEntries().some(entry => entry.element === probe && entry.renderTime > 0)) return;
            observer.disconnect();
            resolve();
          });
          observer.observe({type:'element'});
          requestAnimationFrame(() => document.body.append(probe));
        });
        return height;
      })()`),
      new Promise((_, reject) => {
        timer = setTimeout(() => reject(Error(`${missingPresentation}: Chromium presented nothing within 10 seconds`)), 10000);
      }),
    ]);
    expect(height).toBe(expectedHeight);
  } finally { clearTimeout(timer); }
}

function presentedHeightFrame(trace, renderer, id, writtenAt) {
  const frame = firstPaintAfter(rendererFrames(trace, renderer, [id]), writtenAt);
  expect(frame, 'Chromium paints after the height write').toBeDefined();
  const shown = firstPresentationAfter(renderer, frame);
  expect(Number.isFinite(shown), missingPresentation).toBe(true);
  expect(shown).toBeGreaterThanOrEqual(frame.paint);
  expect(frame.paintNodes, 'the presented frame paints the resized target').toContain(id);
  return shown;
}

test('height presentation can follow a later main frame carrying the paint', () => {
  const id = (source_id, sequence_number) => ({source_id, sequence_number});
  const request = (key, frame) => ({
    name: 'AnimationFrame', ph: 'b', args: {id: key, animation_frame_timing_info: {begin_frame_id: frame}},
  });
  const receipt = (key, frame, ts) => ({
    name: 'AnimationFrame::Presentation', ts, args: {id: key, begin_frame_id: frame},
  });
  const painted = {sequence: 20, paint: 100, commit: 105};
  const requests = [request('old', id(4, 19)), request('painted', id(4, 20)),
    request('other', id(5, 21)), request('later', id(4, 21))];
  const unrelated = [...requests, receipt('painted', id(4, 20), 104),
    receipt('other', id(5, 21), 106), receipt('old', id(4, 21), 107)];
  expect(firstPresentationAfter(unrelated, painted)).toBeUndefined();
  expect(firstPresentationAfter([...unrelated, receipt('later', id(4, 22), 108),
    receipt('painted', id(4, 20), 109)], painted)).toBe(108);
  expect(firstPresentationAfter([...unrelated, receipt('painted', id(4, 20), 108)], painted)).toBe(108);
});

async function measureMove(page, checkMissingFeedback) {
  const { evaluate } = page;
  const [x, y] = await evaluate(`(()=>{const b=${byId('handle')}.getBoundingClientRect();return [b.x+20,b.y+15]})()`);
  const send = input(page, false, x, y, 'real');
  await send('down', 0);
  await send('move', -10);
  await evaluate(afterFrame);
  const stop = await traceStart(page, [...frameCategories, paintCategory]);
  let trace;
  try {
    const reading = await evaluate(`(() => {
      const sheet = ${byId('sheet')};
      performance.mark('height-drag-clock');
      const before = sheet.getBoundingClientRect().height;
      const observer = new MutationObserver(() => performance.mark('height-drag-write'));
      observer.observe(sheet, {attributes: true, attributeFilter: ['style']});
      document.addEventListener('pointermove', event => {
        if (event.isTrusted) performance.mark('height-drag-input');
      }, {capture: true, once: true});
      return {before, id: sheet.id};
    })()`);
    await send('move', -45);
    await waitForHeightPresentation(evaluate, reading.before + 35);
    trace = await stop();
    const { renderer } = rendererAt(trace, 'height-drag-clock');
    const delivery = renderer.find(event => event.name === 'height-drag-input');
    const writeMark = renderer.find(event => event.name === 'height-drag-write');
    const native = trace.filter(event => event.name === 'InputLatency::MouseMove' && event.ph === 'b');
    expect(native.length, 'one traced Chromium mouse move').toBe(1);
    expect(delivery?.ts, 'trusted pointer delivery in the renderer').toBeGreaterThanOrEqual(native[0].ts);
    expect(writeMark?.ts, 'height write in the renderer').toBeGreaterThanOrEqual(delivery.ts);
    const shown = presentedHeightFrame(trace, renderer, reading.id, writeMark.ts);
    if (checkMissingFeedback) {
      const withoutFeedback = trace.filter(event => event.name !== 'AnimationFrame::Presentation');
      const unpresented = rendererAt(withoutFeedback, 'height-drag-clock').renderer;
      expect(() => presentedHeightFrame(withoutFeedback, unpresented, reading.id, writeMark.ts))
        .toThrow(missingPresentation);
      console.info(`height drag trace seed refused: ${missingPresentation}`);
    }
    return {inputMs: (shown - native[0].ts) / 1000, writeMs: (shown - writeMark.ts) / 1000};
  } finally {
    try { if (!trace) await stop(); }
    finally { await send('up', -45); }
  }
}

function seedOnce(html, anchor, text) {
  if (html.split(anchor).length !== 2) throw Error(`Height drag seed needs one ${JSON.stringify(anchor)} hook`);
  return html.replace(anchor, text);
}

const delivery = 'deliver({height: shown, velocity, stopPropagation() {}});';
const write = "target.style.setProperty('height', value + 'px', 'important');";
const seeds = [
  ['move turn', 'plain', 'follow(next);',
    'follow(next); deliver({height: shown, velocity: 0, stopPropagation() {}});', 'zero turns'],
  ['twice', 'plain', delivery, `${delivery} ${delivery}`, 'release delivers once'],
  ['cancel delivers', 'touch-cancel', "end.type !== 'pointerup' || ", '', 'aborted gesture delivers no release'],
  ['stuck height', 'bound', 'settle(shown, velocity);',
    "target.style.setProperty('height', shown + 'px', 'important');", 'settled height agrees'],
  ['velocity sign', 'plain', delivery,
    'deliver({height: shown, velocity: -velocity, stopPropagation() {}});', 'weighted CSS pixels per second'],
  ['ignores max-height', 'bounded', write, `target.style.maxHeight = 'none'; ${write}`, 'height after move'],
  ['contact listener leak', 'removed', 'listeners.abort();', '', 'retirement removes contact listeners'],
  ['ineligible target', 'content-box', 'if (!live() || !Number.isFinite(eligibleHeight())) return cancel();',
    '', 'an ineligible target retires capture before release'],
  ['extra target style write', 'plain', write, `target.style.opacity = '0.5'; ${write}`,
    'one target height write and zero turns, bindings or other writes per move'],
];

test('published height drags follow trusted pointer samples and release once', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-height-drag-'));
  const products = new Map();
  let browser, server;
  try {
    const down = [[10, 10], [60, 27], [100, 46]];
    const cases = [
      { name: 'plain', moves: [[-10, 10], [-30, 45], [-50, 80]], releaseOutside: true },
      { name: 'bounded', bounds: true, moves: [[-8, 10], [-120, 24], [175, 39], [200, 55]] },
      { name: 'bound', bound: true, count: 8, moves: [[10, 10], [75, 24], [100, 40]] },
      { name: 'bound-large', bound: true, count: 64, moves: down },
      { name: 'touch-cancel', touch: true, cancelled: 'cancel', moves: down },
      { name: 'touch-scroller', touch: true, scroller: true, marker: true, moves: down },
      { name: 'touch-scroller-large', touch: true, scroller: true, count: 64, moves: down },
      { name: 'keyed', keyed: true, moves: down },
      { name: 'keyed-large', keyed: true, count: 64, moves: down },
      { name: 'one-route', routes: 1, moves: down },
      { name: 'one-route-large', routes: 1, count: 64, moves: down },
      { name: 'two-routes', routes: 2, moves: down, entry: 'other/index.html' },
      { name: 'two-routes-large', routes: 2, count: 64, moves: down, entry: 'other/index.html' },
      { name: 'pen', pen: true, moves: down },
      { name: 'removed', removed: true, moves: down },
      { name: 'content-box', invalidated: true, moves: down },
      { name: 'refused', refused: true, moves: down },
      { name: 'second-pointer', touch: true, cancelled: 'second', moves: down },
      { name: 'escape', cancelled: 'escape', moves: down },
      { name: 'lost', cancelled: 'lost', moves: down },
    ];
    const failures = [];
    for (const dev of [false, true]) for (const fixture of cases) {
      const name = `${dev ? 'dev' : 'release'}-${fixture.name}`;
      try { products.set(name, await publish(dir, name, contract(fixture), dev, fixture.entry)); }
      catch (error) { failures.push(error.message); }
    }
    expect(failures.join('\n'), 'generated publication refusals').toBe('');
    expect(products.size, 'accepted publication floor').toBe(cases.length * 2);
    server = Bun.serve({ hostname: '127.0.0.1', port: 0, fetch(request) {
      return new Response(products.get(new URL(request.url).searchParams.get('fixture')), { headers: { 'content-type': 'text/html' } });
    }});
    browser = await cdpBrowser({ needs: ['perf'] });
    function address(name, fixture = {}) {
      const url = new URL(fixture.entry ? '/other' : '/', server.url);
      url.searchParams.set('fixture', name);
      return url.href;
    }
    async function compare(name, fixture, dev, count) {
      const page = await browserPage(browser, address(name, fixture));
      try {
        const result = await drag(page, fixture, count);
        if (result) {
          const coldName = `${name}-cold`;
          products.set(coldName, await publish(dir, coldName,
            contract({ ...fixture, cold: [result.settled, 1, result.reached, result.velocity] }), dev, fixture.entry));
          const cold = await browserPage(browser, address(coldName, fixture));
          try {
            const selector = byId(fixture.target ?? 'sheet');
            const expected = await cold.evaluate(`${selector}.getBoundingClientRect().height`);
            expect(await result.height(), 'settled height agrees with cold publication').toBe(expected);
            expect(await page.evaluate(`${selector}.style.height`), 'ordinary style owns height after release')
              .toBe(await cold.evaluate(`${selector}.style.height`));
            expect(await page.evaluate(`${selector}.style.getPropertyPriority('height')`)).toBe('');
            const preName = `${coldName}-before-activation`;
            products.set(preName, await new HTMLRewriter().on('script', {element: script => script.remove()})
              .transform(new Response(products.get(coldName))).text());
            const pre = await browserPage(browser, address(preName, fixture));
            try {
              expect(await pre.evaluate(`${selector}.getBoundingClientRect().height`), 'height before and after activation agrees').toBe(expected);
            } finally { await pre.close(); }
          } finally { await cold.close(); }
        }
      } finally { await page.close(); }
    }
    const costCases = ['plain', 'bound', 'bound-large', 'touch-scroller', 'touch-scroller-large',
      'keyed', 'keyed-large', 'one-route', 'one-route-large', 'two-routes', 'two-routes-large'];
    let accepted = 0;
    for (const dev of [false, true]) for (const fixture of cases) {
      const name = `${dev ? 'dev' : 'release'}-${fixture.name}`;
      try { await compare(name, fixture, dev, dev && costCases.includes(fixture.name)); }
      catch (error) { throw Error(`${name}: ${error.message}`, {cause: error}); }
      accepted++;
    }
    expect(accepted, 'completed trusted input floor').toBe(cases.length * 2);
    for (const dev of [false, true]) for (const [name, source, anchor, replacement, failure] of seeds) {
      // The work counters ship only in development. Release exercises the move seed through state.
      const mode = dev ? 'dev' : 'release';
      const product = products.get(`${mode}-${source}`);
      const fixture = cases.find(candidate => candidate.name === source);
      const seeded = `${mode}-seed-${name}`;
      products.set(seeded, seedOnce(product, anchor, replacement));
      const reason = !dev && name === 'move turn' ? 'a move leaves action state unchanged' :
        !dev && name === 'extra target style write' ? 'a drag move leaves the other target styles unchanged' : failure;
      await expect(compare(seeded, fixture, dev, dev && ['move turn', 'extra target style write'].includes(name)), seeded).rejects.toThrow(reason);
      console.info(`height drag seed refused ${seeded}: ${reason}`);
    }
    for (const bad of ['absent', 'anchor anchor']) expect(() => seedOnce(bad, 'anchor', 'changed')).toThrow('needs one');
    for (const mode of ['release', 'dev']) for (const name of ['plain', 'bound']) {
      const page = await browserPage(browser, address(`${mode}-${name}`));
      try {
        const {inputMs, writeMs} = await measureMove(page, name === 'plain');
        console.info(`height drag ${mode}/${name} input-to-presented-frame: ${inputMs} ms (${writeMs} ms from height write)`);
      }
      finally { await page.close(); }
    }
  } finally {
    await browser?.close();
    server?.stop(true);
    rmSync(dir, { recursive: true, force: true });
  }
}, 90000);

for (const dev of [false, true]) {
  const mode = dev ? 'development' : 'release';
  const moves = [[10, 10], [60, 27], [100, 46]];
  const cases = [
    ['press', {press: true}, async (page, send) => {
      await send('down', 0, 0);
      await send('up', 0, 1);
      expect(await page.evaluate(`${byId('presses')}.textContent`), 'an ordinary handle tap reaches press').toBe('1');
      await send('down', 0, 2);
      await send('move', 10, 10);
      await send('move', 20, 25);
      await send('up', 20, 40);
      expect(await page.evaluate(`${byId('receipt')}.textContent.split('|')[0]`)).toBe('1');
      expect(await page.evaluate(`${byId('presses')}.textContent`), 'a completed drag does not also press').toBe('1');
      await send('down', 0, 50);
      await send('up', 0, 51);
      expect(await page.evaluate(`${byId('presses')}.textContent`), 'the next tap reaches press').toBe('2');
    }],
    ['Escape', {}, async (page, send) => {
      await send('down', 0, 0);
      await send('move', 10, 10);
      await page.call('Input.dispatchKeyEvent', {type:'keyDown', key:'Escape', code:'Escape', windowsVirtualKeyCode:27});
      await send('up', 10, 30);
      expect(await page.evaluate(`${byId('receipt')}.textContent.split('|')[0]`), 'Escape leaves the pointer contact running').toBe('1');
    }],
    ['second pointer', {touch: true}, async (page, send) => {
      await send('down', 0, 0);
      await send('move', 10, 10);
      await page.evaluate(afterFrame);
      await send('second', 10, 20);
      await send('up', 10, 30);
      expect(await page.evaluate(`${byId('receipt')}.textContent.split('|')[0]`), 'a second pointer leaves the primary contact running').toBe('1');
    }],
    ['release sample', {}, async (page, send) => {
      await send('down', 0, 0);
      for (const move of moves) await send('move', ...move);
      await page.evaluate(`document.styleSheets[0].insertRule('[data-testid=sheet]{max-height:190px!important}')`);
      expect(await page.evaluate(`${byId('sheet')}.getBoundingClientRect().height`)).toBe(190);
      await send('up', 100, 56);
      const [releases, height, speed] = (await page.evaluate(`${byId('receipt')}.textContent`)).split('|').map(Number);
      expect(releases).toBe(1);
      expect(height, 'release resamples the displayed height after the constraint changed').toBe(190);
      expect(Math.abs(speed - releaseVelocity([[10,320],[27,270],[46,230],[56,190]], 56)),
        'velocity includes the changed release height').toBeLessThan(8);
    }],
    ...['sheet', 'handle'].map(target => [`ineligible ${target}`, {}, async (page, send) => {
      await send('down', 0, 0);
      await send('move', 10, 10);
      await page.evaluate(`document.styleSheets[0].insertRule('[data-testid=${target}]{visibility:hidden!important}')`);
      await send('up', 10, 30);
      expect(await page.evaluate(`${byId('receipt')}.textContent`), 'a stylesheet-hidden contact cancels at release').toBe('0|0|0|false');
    }]),
  ];
  for (const [name, options, check] of cases) {
    test(`height drag input / ${mode} / ${name}`, async () => {
      const dir = mkdtempSync(resolve(tmpdir(), 'exact-height-input-'));
      let browser, server;
      try {
        const product = await publish(dir, 'app', contract(options), dev);
        server = Bun.serve({hostname:'127.0.0.1',port:0, fetch:() => new Response(product, {headers:{'content-type':'text/html'}})});
        browser = await cdpBrowser({needs:['perf']});
        const page = await browserPage(browser, server.url.href);
        const [x, y] = await page.evaluate(`(()=>{const b=${byId('handle')}.getBoundingClientRect();return [b.x+20,b.y+15]})()`);
        await check(page, input(page, options.touch, x, y));
        expect(page.errors).toEqual([]);
      } finally {
        await browser?.close();
        server?.stop(true);
        rmSync(dir, {recursive:true, force:true});
      }
    }, 15000);
  }
}

function transitionSource(declaration, {drag = false, done = false, count = 8, unchanged = false,
  refused = false, travel = 120, bounds = false, routed = false, later = false, onlyDrag = false} = {}) {
  const routing = routed ? 'routes nav\n  tab home "/" render=build\n    detail "/detail" render=build\n  tab other "/other" render=build\n  notfound render=build\n\n' : '';
  const binding = drag ? 'sheetPx' : `(done ? 200 : ${200 + travel})`;
  const destination = routed ? 'stop(height + velocity * 0.15)' : 'stop(0)';
  const scripts = drag ? `fn stop(projected: number): number = projected < 300 ? 200 : ${routed ? 400 : 200 + travel}\nfn changeStop(projected: number): number = projected < 300 ? ${later ? 240 : 200} : ${200 + travel}\n\n` : '';
  const countRelease = refused ? 'released / (height - height)' : 'released + 1';
  const pane = routed ? '      for t in nav.tabs key=t.name\n        for entry in t.stack key=entry.id\n          column navigationKey=`\${entry.id}`\n            if entry.name == "detail"\n' : '';
  const indent = routed ? '              ' : '      ';
  return `${routing}${scripts}component App
${drag ? `  state sheetPx = ${done ? 200 : 200 + travel}\n` : ''}  state done = ${done}
  state released = 0
  state speed = 0
  action change
    done = true
${drag ? `    sheetPx = changeStop(0)\n` : ''}${routed ? '  action openSheet\n    nav = push(nav, "/detail")\n  action follow(url: string)\n    nav = go(nav, url)\n' : ''}  action release(height: number, velocity: number)
    done = ${unchanged ? 'false' : 'true'}
    released = ${countRelease}
    speed = velocity
${drag && !unchanged ? `    sheetPx = ${destination}\n` : ''}  view
    column width=640 height=600 position="relative"${routed ? ' navigationKey=`\${top(nav).id}` navigationBack="back" navigate=follow' : ''}
${routed ? '      button press=openSheet testId="open-sheet"\n        text "Open sheet"\n' : ''}${onlyDrag ? '' : '      button press=change testId="change"\n        text "Change"\n'}      text \`\${released}|\${speed}\` testId="release-receipt"
      for item in range(${count}) key=item
        text "retained"
${pane}${indent}column id="sheet" testId="sheet" height=${binding}${bounds ? ' max-height=390' : ''} opacity=(done ? 0.25 : 1) width=260 position="absolute" ${routed ? 'top=120' : 'bottom=0'} box-sizing="border-box"${declaration ? ` transition="${declaration}"` : ''}
${indent}  ${drag ? 'column heightDragFor="sheet" heightrelease=release testId="handle" height=40 width=160 touch-action="none"' : 'text "Sheet" testId="handle"'}
`;
}

async function controlledAnimation(page) {
  await page.call('Animation.enable');
  await page.call('Animation.setPlaybackRate', {playbackRate:0});
  await page.evaluate(afterFrame);
}

async function timedReadings(page, property, easing, duration, delay, from, to) {
  const sample = await page.evaluate(`(() => {
    const target=${byId('sheet')};
    const animations=target.getAnimations();
    const running=animations.find(animation=>animation.transitionProperty===${JSON.stringify(property)});
    if (!running) return {properties:animations.map(animation=>animation.transitionProperty)};
    const normalized=document.createElement('span');
    const reference=normalized.animate([{opacity:0},{opacity:1}], {
      duration:${duration}, easing:${JSON.stringify(easing)}, fill:'both'
    });
    reference.pause();
    const readings=[0,.25,.5,.75,1].map(fraction=>{
      running.currentTime=${delay}+fraction*${duration};
      reference.currentTime=fraction*${duration};
      return [parseFloat(getComputedStyle(target)[${JSON.stringify(property)}]), reference.effect.getComputedTiming().progress];
    });
    reference.cancel();
    const {duration,delay}=running.effect.getTiming();
    return {readings,duration,delay,properties:animations.map(animation=>animation.transitionProperty)};
  })()`);
  expect(sample.properties, 'the declared CSS property animates exactly once').toEqual([property]);
  expect([sample.duration, sample.delay], 'the last matching duration and delay govern').toEqual([duration, delay]);
  for (const [actual, progress] of sample.readings) {
    expect(Math.abs(actual - (from + (to - from) * progress)),
      'the presented transition follows the browser easing').toBeLessThan(property === 'height' ? 0.05 : 0.001);
  }
}

async function transitionDrag(page, from, {measure = false} = {}) {
  const [x,y] = await page.evaluate(`(()=>{const b=${byId('handle')}.getBoundingClientRect();return [b.x+20,b.y+15]})()`);
  const send = input(page,false,x,y);
  const work = measure ? await countMoves(page) : undefined;
  const started = performance.now();
  const start = await work?.();
  await send('down',0,0);
  await work?.(); // The contact can suspend its transition before its first move.
  for (const [offset, at] of [[10,10],[60,30]]) {
    await send('move',offset,at);
    if (work) {
      const counts = await work();
      expect(counts, 'a timed drag move writes one height with no turn or binding evaluation')
        .toEqual({turns:start.turns,bindings:start.bindings,height:1,outside:0,targetStyle:1,unrelated:0,holds:offset===10 ? 1 : 0});
    }
  }
  expect(await page.evaluate(`${byId('sheet')}.getBoundingClientRect().height`),
    'drag writes present without height interpolation').toBe(from);
  await send('up',60,40);
  expect(await page.evaluate(`${byId('release-receipt')}.textContent.split('|')[0]`)).toBe('1');
  if (work) {
    const end = await work();
    const counts = {turns:end.turns-start.turns,bindings:end.bindings-start.bindings,targetStyle:end.targetStyle};
    expect(counts.turns).toBe(1);
    console.info(JSON.stringify({event:'timed drag', ms:performance.now()-started, ...counts}));
    return counts;
  }
}

test('timed style transitions publish and settle on the browser clock', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-timed-transition-'));
  const products = new Map();
  const server = Bun.serve({hostname:'127.0.0.1',port:0, fetch(request) {
    return new Response(products.get(new URL(request.url).pathname), {headers:{'content-type':'text/html'}});
  }});
  let browser;
  const failures = [];
  let accepted = 0;
  try {
    browser = await cdpBrowser({needs:['perf']});
    for (const dev of [false, true]) for (const property of ['height','opacity'])
      for (const duration of [120, 240]) for (const easing of ['linear','ease','cubic-bezier(0.2, 0.3, 0.7, 0.8)'])
        for (const delay of [0, 40]) for (const drag of [false,true]) {
      if (drag && property !== 'height') continue;
      const name = `timed-${dev}-${property}-${duration}-${easing.split('(')[0]}-${delay}-${drag}`;
      const declaration = `${property} 16ms linear, ${property} ${duration}ms ${easing} ${delay}ms`;
      let page;
      try {
        const product = await publish(dir,name,transitionSource(declaration,{drag}),dev);
        products.set('/'+name,product);
        page = await browserPage(browser,new URL(name,server.url).href);
        await controlledAnimation(page);
        const [from,to] = property === 'height' ? [drag ? 270 : 320,200] : [1,0.25];
        if (drag) {
          await transitionDrag(page, from);
        } else {
          await page.evaluate(`${byId('change')}.click()`);
        }
        await timedReadings(page,property,easing,duration,delay,from,to);
        const coldName=name+'-cold';
        products.set('/'+coldName,await publish(dir,coldName,transitionSource(declaration,{drag,done:true}),dev));
        const cold=await browserPage(browser,new URL(coldName,server.url).href);
        try {
          expect(await page.evaluate(`getComputedStyle(${byId('sheet')})[${JSON.stringify(property)}]`), 'settled value agrees with cold publication')
            .toBe(await cold.evaluate(`getComputedStyle(${byId('sheet')})[${JSON.stringify(property)}]`));
        } finally {await cold.close();}
        accepted++;
      } catch (error) {
        failures.push(error.message);
      } finally {await page?.close();}
    }
    expect(failures.join('\n'), 'generated timed transition matrix').toBe('');
    expect(accepted, 'completed timed transition floor').toBe(72);
  } finally {
    await browser?.close();
    server.stop(true);
    rmSync(dir,{recursive:true,force:true});
  }
}, 120000);

test('timed transition checks refuse missing, wrong and unsuspended CSS', async () => {
  const dir = mkdtempSync(resolve(tmpdir(), 'exact-timed-seeds-'));
  const products = new Map();
  const server = Bun.serve({hostname:'127.0.0.1',port:0, fetch(request) {
    return new Response(products.get(new URL(request.url).pathname), {headers:{'content-type':'text/html'}});
  }});
  let browser;
  try {
    browser = await cdpBrowser({needs:['perf']});
    async function exercise(name, html, check) {
      const url = new URL(name,server.url);
      products.set(url.pathname,html);
      const page = await browserPage(browser,url.href);
      try {
        await controlledAnimation(page);
        return await check(page);
      } finally {await page.close();}
    }
    for (const dev of [false,true]) {
      const plain = await publish(dir,`plain-${dev}`,transitionSource('height 120ms ease'),dev);
      const drag = await publish(dir,`drag-${dev}`,transitionSource('height 120ms ease',{drag:true}),dev);
      if (dev) {
        const control = await publish(dir,'schema-control',transitionSource(''),dev);
        const inspector = '"transition":["(transition)","transition"]';
        expect(control,'an unused transition adds no inspector bytes').not.toContain(inspector);
        expect(plain,'the inspector can read the emitted transition').toContain(inspector);
      }
      const button = async page => {
        await page.evaluate(`${byId('change')}.click()`);
        await timedReadings(page,'height','ease',120,0,320,200);
      };
      const reduced = async page => {
        await page.call('Emulation.setEmulatedMedia',{features:[{name:'prefers-reduced-motion',value:'reduce'}]});
        expect(await page.evaluate("matchMedia('(prefers-reduced-motion: reduce)').matches")).toBe(true);
        await button(page);
      };
      await exercise(`reduced-${dev}`,plain,reduced);
      const opacity = await publish(dir,`opacity-drag-${dev}`,transitionSource('opacity 120ms ease',{drag:true}),dev);
      await exercise(`opacity-drag-${dev}`,opacity,async page => {
        await transitionDrag(page,270);
        await timedReadings(page,'opacity','ease',120,0,1,0.25);
      });
      for (const [name, product, anchor, replacement, check, reason] of [
        ['absent',plain,'transition:height 0.12s ease 0s;', '',button,'the declared CSS property animates exactly once'],
        ['wrong',plain,'transition:height 0.12s ease 0s;', 'transition:width 0.12s ease 0s;',button,'the declared CSS property animates exactly once'],
        ['during drag',drag,'{transition:height 0s!important}', '{}',page=>transitionDrag(page,270),'drag writes present without height interpolation'],
        ['ignores authored timing under reduced preference',plain,'transition:height 0.12s ease 0s;', 'transition:height 0s ease 0s;',reduced,'the declared CSS property animates exactly once'],
      ]) {
        if (name === 'during drag') {
          await expect(exercise(`${name}-${dev}`,seedOnce(product,anchor,replacement),check)).rejects.toThrow(reason);
        } else {
          let edits = 0;
          const html = await new HTMLRewriter().on('[data-testid=sheet]', {
            element(node) {
              const value=node.getAttribute('style');
              node.setAttribute('style',seedOnce(value,anchor,replacement));
              edits++;
            },
          }).transform(new Response(product)).text();
          expect(edits,'seed edits exactly one emitted styled element').toBe(1);
          // Change the live template too, since activation patches the cold node.
          const live=seedOnce(html,anchor,replacement);
          await expect(exercise(`${name}-${dev}`,live,check)).rejects.toThrow(reason);
        }
        console.info(`timed seed refused ${dev ? 'development' : 'release'} / ${name}: ${reason}`);
      }
      for (const property of ['translate','rotate','d','width']) {
        await expect(publish(dir,`refused-${dev}-${property}`,transitionSource(`${property} 120ms ease`),dev))
          .rejects.toThrow(property);
      }
    }
    for (const count of [8,64]) {
      const counts = [];
      for (const declaration of ['','height 120ms ease']) {
        const name = `work-${count}-${!!declaration}`;
        const html = await publish(dir,name,transitionSource(declaration,{drag:true,count}),true);
        counts.push(await exercise(name,html,async page => {
          const measured=await transitionDrag(page,270,{measure:true});
          expect(await page.evaluate(`${byId('sheet')}.getAnimations().length`)).toBe(declaration ? 1 : 0);
          return measured;
        }));
      }
      expect(counts[1],'timing adds no turn, binding evaluation or target style write').toEqual(counts[0]);
    }
  } finally {
    await browser?.close();
    server.stop(true);
    rmSync(dir,{recursive:true,force:true});
  }
}, 30000);

// Closed form in terms of damping ratio and natural frequency, independent
// of the browser samples and the dispatched property.
function oscillator([stiffness,damping,mass], displacement, velocity, seconds) {
  const frequency=Math.sqrt(stiffness/mass), ratio=damping/(2*mass*frequency);
  const alpha=ratio*frequency, initial=velocity+alpha*displacement;
  const exp=Math.exp(-alpha*seconds);
  if (Math.abs(ratio-1)<=1e-12) {
    const inner=displacement+initial*seconds;
    return [exp*inner,exp*(initial-alpha*inner)];
  }
  const f=frequency*Math.sqrt(Math.abs(1-ratio*ratio)), phase=f*seconds;
  const under=ratio<1;
  const c=under?Math.cos(phase):Math.cosh(phase), s=under?Math.sin(phase):Math.sinh(phase);
  const value=displacement*c+initial*s/f;
  return [exp*value,exp*(initial*c+(under?-1:1)*displacement*f*s-alpha*value)];
}

function springDuration(config, displacement, velocity) {
  for (let step=0;step<2400;step++) {
    const [moved,speed]=oscillator(config,displacement,velocity,step/240);
    if (Math.abs(moved)<0.001 && Math.abs(speed)<0.001) return step/240;
  }
  return 10;
}

function springDeclaration(config) {
  return `height -exact-spring(${config.join(', ')})`;
}

async function springFrames(page, config, from, to, velocity, unit = false, max = Infinity) {
  const started = performance.now();
  const duration=springDuration(config,unit?1:from-to,velocity);
  const rust = !unit && config.every((value, i) => value === overdamped.config[i])
    ? overdamped.rows : [];
  const samples=await page.evaluate(`(() => {
    const sheet=${byId('sheet')};
    const animations=sheet.getAnimations();
    if(animations.length!==1)return {count:animations.length};
    const a=animations[0];
    const times=Array.from({length:401},(_,i)=>i/400*${duration});
    const values=times.map(t=>{
      a.currentTime=t*1000;
      return sheet.getBoundingClientRect().height;
    });
    const reference = ${JSON.stringify(rust.map(([seconds]) => seconds))}.map(seconds => {
      a.currentTime = seconds * 1000;
      return sheet.getBoundingClientRect().height;
    });
    return {count:animations.length,duration:a.effect.getTiming().duration,values,times,
      frames:a.effect.getKeyframes().length,reference};
  })()`);
  expect(samples.count,'one spring animation owns the height').toBe(1);
  expect(Math.abs(samples.duration-duration*1000),'spring duration is the first rest sample or cap').toBeLessThan(0.01);
  if (!unit) expect(samples.frames,'release samples at most 2400 steps and one final value').toBeLessThanOrEqual(2401);
  let worst=0;
  for (const [index,seconds] of samples.times.entries()) {
    const [moved]=oscillator(config,from-to,velocity,seconds);
    const wanted=index===samples.times.length-1?to:Math.max(0,Math.min(max,to+moved));
    worst = Math.max(worst,Math.abs(samples.values[index]-wanted));
  }
  expect(worst,'spring height follows the closed form within 0.5 pixels').toBeLessThanOrEqual(0.5);
  for (const [index, [, [rest, toward, away]]] of rust.entries()) {
    const velocityOffset = velocity < 0
      ? (toward-rest) * velocity / overdamped.velocities[1]
      : (away-rest) * velocity / overdamped.velocities[2];
    const expected = to + rest * (from-to) / overdamped.displacement + velocityOffset;
    expect(Math.abs(samples.reference[index] - expected), 'overdamped browser frame agrees with Rust sampler')
      .toBeLessThanOrEqual(0.5);
  }
  console.info(JSON.stringify({event:unit?'spring from rest':'spring release',config,from,to,velocity,duration,worst,frames:samples.frames,ms:performance.now()-started}));
}

test('spring from rest publishes a CSS linear curve over a 400 pixel change', async () => {
  const dir=mkdtempSync(resolve(tmpdir(),'exact-rest-spring-'));
  const products=new Map();
  const server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(request) {
    return new Response(products.get(new URL(request.url).pathname),{headers:{'content-type':'text/html'}});
  }});
  let browser;
  try {
    browser=await cdpBrowser({needs:['perf']});
    for (const dev of [false,true]) for (const config of [[300,30,1],[100,20,1],[100,40,1]]) {
      const name=`rest-${dev}-${config[1]}`;
      const html=await publish(dir,name,transitionSource(springDeclaration(config),{travel:400}),dev);
      expect(html,'a CSS spring ships no velocity solver').not.toContain('function heightSpring(');

      products.set('/'+name,html);
      const page=await browserPage(browser,new URL(name,server.url).href);
      try {
        await controlledAnimation(page);
        await page.evaluate(`${byId('change')}.click()`);
        expect(await page.evaluate(`${byId('sheet')}.getAnimations()[0]?.transitionProperty`),'a resting spring is a CSS transition').toBe('height');
        await springFrames(page,config,600,200,0,true);
      } finally {await page.close();}
      if (config[1] === 30) {
        const seeded = await browserPage(browser,new URL(name,server.url).href);
        try {
          await controlledAnimation(seeded);
          await seeded.evaluate(`document.styleSheets[0].insertRule('[data-testid=sheet]{transition-timing-function:linear!important}');
            ${byId('change')}.click()`);
          await expect(springFrames(seeded,config,600,200,0,true))
            .rejects.toThrow('spring height follows the closed form');
          console.info(`spring CSS seed refused ${dev ? 'development' : 'release'}: spring height follows the closed form`);
        } finally {await seeded.close();}
      }
    }
  } finally {
    await browser?.close();
    server.stop(true);
    rmSync(dir,{recursive:true,force:true});
  }
}, 20000);

test('drag release settles with measured velocity and the next contact takes the shown height', async () => {
  const dir=mkdtempSync(resolve(tmpdir(),'exact-release-spring-'));
  const products=new Map();
  const server=Bun.serve({hostname:'127.0.0.1',port:0,fetch(request) {
    return new Response(products.get(new URL(request.url).pathname),{headers:{'content-type':'text/html'}});
  }});
  let browser;
  async function exercise(name,{direction, unchanged, refused, interrupt, seed, count = 8},dev) {
    const hostOptions={drag:true,unchanged,refused,count};
    const config=[300,30,1];
    const product=await publish(dir,name,transitionSource(springDeclaration(config),hostOptions),dev);
    products.set('/'+name,seed ? seedOnce(product,"base = shown;","base = Number.parseFloat(target.style.height);") : product);
    const page=await browserPage(browser,new URL(name,server.url).href);
    try {
      await controlledAnimation(page);
      const [x,y]=await page.evaluate(`(()=>{const b=${byId('handle')}.getBoundingClientRect();return [b.x+20,b.y+15]})()`);
      const send=input(page,false,x,y);
      await send('down',0,0);
      await send('move',10,10);
      await send('move',direction<0?60:-40,30);
      await page.evaluate(`document.addEventListener('pointerup', () => {
        document.body.releaseTaskAnimations = ${byId('sheet')}.getAnimations().length;
      }, {once:true})`);
      await send('up',direction<0?60:-40,direction===0?150:40);
      expect(await page.evaluate('document.body.releaseTaskAnimations'), 'settle starts in the pointer-up task').toBe(1);
      const [releases,committedSpeed]=(await page.evaluate(`${byId('release-receipt')}.textContent`)).split('|').map(Number);
      expect(releases,'the release commits its action records together').toBe(refused ? 0 : 1);
      const from=direction<0?270:370, to=unchanged||refused?320:200;
      const velocity=refused ? releaseVelocity([[10,320],[30,from],[40,from]],40) : committedSpeed;
      expect(Math.sign(velocity),'the release carries the intended velocity sign').toBe(direction);
      if (interrupt) {
        const [shown,x,y]=await page.evaluate(`(() => {
          const target=${byId('sheet')},handle=${byId('handle')};
          target.getAnimations()[0].currentTime=70;
          const b=handle.getBoundingClientRect();return [target.getBoundingClientRect().height,b.x+20,b.y+15];
        })()`);
        const another=input(page,false,x,y);
        await another('down',0,0);
        await another('move',10,10);
        const held=await page.evaluate(`${byId('sheet')}.getBoundingClientRect().height`);
        expect(Math.abs(held-shown),'the next contact starts without a jump').toBeLessThanOrEqual(0.05);
        await another('up',10,20);
      } else {
        await springFrames(page,config,from,to,velocity);
      }
    } finally {await page.close();}
  }
  try {
    browser=await cdpBrowser({needs:['perf']});
    for (const dev of [false,true]) {
      const unrelated = transitionSource('',{drag:true}) +
        '      column height=90 transition="height -exact-spring(300, 30, 1)"\n';
      const skipped = await publish(dir,`unrelated-${dev}`,unrelated,dev);
      expect(skipped,'an unrelated spring does not include the drag velocity solver')
        .not.toContain('function heightSpring(');
      for (const direction of [-1,0,1]) {
        await exercise(`release-${dev}-${direction}`,{direction},dev);
      }
      await exercise(`unchanged-${dev}`,{direction:-1,unchanged:true},dev);
      await exercise(`refused-${dev}`,{direction:-1,refused:true},dev);
      await exercise(`large-${dev}`,{direction:-1,count:64},dev);
      await exercise(`interrupt-${dev}`,{direction:-1,interrupt:true},dev);
      await expect(exercise(`jump-${dev}`,{direction:-1,interrupt:true,seed:true},dev))
        .rejects.toThrow('the next contact starts without a jump');
      console.info(`spring release seed refused ${dev ? 'development' : 'release'}: the next contact starts without a jump`);
    }
  } finally {
    await browser?.close();
    server.stop(true);
    rmSync(dir,{recursive:true,force:true});
  }
}, 30000);


async function springWritesAcrossFrames(page, seed = false) {
  const result = await page.evaluate(`(async () => {
    const sheet = ${byId('sheet')};
    const animation = sheet.getAnimations()[0];
    if (!animation) throw Error('no running spring');
    const observer = new MutationObserver(records => writes += records.length);
    let writes = 0, frames = 0;
    observer.observe(sheet, {attributes: true, attributeFilter: ['style']});
    const started = performance.now();
    const times = [];
    for (; frames < 4; frames++) {
      await new Promise(done => requestAnimationFrame(done));
      if (${seed}) sheet.style.opacity = (frames + 1) / 5;
      times.push(animation.currentTime);
    }
    await new Promise(done => requestAnimationFrame(done));
    observer.disconnect();
    return {writes, frames, times, ms: performance.now() - started};
  })()`);
  expect(result.frames, 'the write check spans four animation frames').toBe(4);
  expect(result.times.every((time, index) => time !== null &&
    (index === 0 || time > result.times[index - 1])), 'the spring advances on each observed frame').toBe(true);
  expect(result.writes, 'the running spring makes zero inline style writes across frames').toBe(0);
  console.info(JSON.stringify({event:'spring frame work', ...result}));
}

const springScenarios = [
  {name:'late mount', seed:['[data-exact-hold-height]{transition:height 0s!important}',
    '[data-missing-hold]{transition:height 0s!important}', 'moves hold the displayed height']},
  {name:'drawless'},
  {name:'clamped', seed: ['settle(shown, velocity);', 'settle(held, velocity);', 'spring duration']},
  {name:'cancel', seed: ['settle(heightShown(target), 0);', 'settle(320, 0);', 'one spring animation']},
  {name:'lost capture', seed: ['settle(heightShown(target), 0);', 'settle(320, 0);', 'one spring animation']},
  {name:'later height', seed: ['if (target.style.height === bound) return;', 'return;', 'spring duration']},
  {name:'overdamped', seed: ['/ (r1 - r2);', '/ (r2 - r1);', 'spring duration']},
  {name:'frame writes'},
];

for (const dev of [false, true]) {
  const mode = dev ? 'development' : 'release';
  for (const {name: scenario, seed} of springScenarios) {
    test(`height drag / ${mode} / ${scenario}`, async () => {
      const dir = mkdtempSync(resolve(tmpdir(), 'exact-sheet-'));
      const config = scenario === 'overdamped' ? [100,40,1] : [300,30,1];
      const routed = scenario === 'late mount', clamped = scenario === 'clamped';
      const drawless = scenario === 'drawless';
      const cancelling = ['cancel', 'lost capture'].includes(scenario);
      let browser, server, product, detail;
      async function exercise(direction) {
        const page = await browserPage(browser, server.url.href, routed ? `!!${byId('open-sheet')}` : undefined);
        try {
          if (routed) {
            expect(await page.evaluate(`!!${byId('sheet')}`)).toBe(false);
            await page.evaluate(`${byId('open-sheet')}.click()`);
            await page.evaluate(afterFrame);
            expect(await page.evaluate('location.pathname')).toBe('/detail');
            expect(await page.evaluate(`!!${byId('sheet')}`)).toBe(true);
            const cold = await browserPage(browser, new URL('/detail', server.url).href);
            try {
              const height = `${byId('sheet')}.getBoundingClientRect().height`;
              expect(await page.evaluate(height), 'the mounted sheet agrees with the cold sheet')
                .toBe(await cold.evaluate(height));
            } finally { await cold.close(); }
          }
          if (drawless) expect(await page.evaluate('document.querySelector("canvas")')).toBeNull();
          if (scenario !== 'frame writes') await controlledAnimation(page);
          const [x,y] = await page.evaluate(`(() => {
            const box = ${byId('handle')}.getBoundingClientRect();
            return [box.x + 20, box.y + 15];
          })()`);
          const send = input(page, scenario === 'cancel', x, y);
          const offset = clamped ? -270 : direction < 0 ? 60 : -40;
          await send('down', 0, 0);
          await send('move', 10, 10);
          await send('move', offset, 30);
          const from = await page.evaluate(`${byId('sheet')}.getBoundingClientRect().height`);
          if (clamped) expect(await page.evaluate(`${byId('sheet')}.style.height`)).toBe('600px');
          expect(from, 'moves hold the displayed height')
            .toBe(clamped ? 390 : routed ? 340 : direction < 0 ? 270 : 370);
          if (scenario === 'cancel') await send('cancel', offset, 40);
          else if (scenario === 'lost capture') {
            await page.evaluate(`${byId('handle')}.releasePointerCapture(1)`);
            await send('up', offset, 40);
          } else await send('up', offset, direction === 0 ? 150 : 40);
          const [releases, speed] = (await page.evaluate(`${byId('release-receipt')}.textContent`)).split('|').map(Number);
          expect(releases, 'the accepted release runs exactly once and cancellation never delivers').toBe(cancelling ? 0 : 1);
          if (!cancelling) expect(Math.sign(speed), 'release carries measured velocity').toBe(clamped ? 1 : direction);
          if (scenario === 'frame writes') {
            await springWritesAcrossFrames(page);
            await expect(springWritesAcrossFrames(page,true))
              .rejects.toThrow('zero inline style writes across frames');
          } else if (scenario === 'later height') {
            await page.evaluate(`${byId('sheet')}.getAnimations()[0].currentTime = 50`);
            const shown = await page.evaluate(`${byId('sheet')}.getBoundingClientRect().height`);
            await page.evaluate(`${byId('change')}.click()`);
            await page.evaluate(afterFrame);
            await springFrames(page,config,shown,240,0);
          } else {
            await springFrames(page,config,from,cancelling || drawless ? 320 : 200,speed,false,clamped ? 390 : Infinity);
          }
          expect(page.errors).toEqual([]);
        } finally { await page.close(); }
      }
      try {
        server = Bun.serve({hostname:'127.0.0.1',port:0, fetch:request => new Response(
          new URL(request.url).pathname === '/detail' ? detail : product,
          {headers:{'content-type':'text/html'}})});
        browser = await cdpBrowser({needs:['perf']});
        for (const count of scenario === 'frame writes' ? [8, 64] : [8]) {
          let source = transitionSource(springDeclaration(config), {
            drag:true, bounds:clamped || routed, routed, count, travel:routed ? 200 : 120,
            later:scenario === 'later height', onlyDrag:drawless, unchanged:drawless,
          });
          if (drawless) {
            source = source.replace('      text `', '      if false\n        canvas surface=paint() width=20 height=20\n      text `');
          }
          product = await publish(dir, `app-${count}`, source, dev, 'index.html', drawless);
          const out = resolve(dir, `app-${count}`, 'out');
          if (routed) detail = readFileSync(resolve(out, 'detail/index.html'), 'utf8');
          if (drawless) expect(existsSync(resolve(out, 'drawers')), 'the publication carries a declared drawer').toBe(true);
          for (const direction of scenario === 'overdamped' ? [-1, 0, 1] : [-1]) await exercise(direction);
        }
        if (seed || drawless) {
          const [anchor, replacement, reason] = seed ?? [null, null, 'moves hold the displayed height'];
          if (drawless) {
            product = await new HTMLRewriter().on('script', {element: script => script.remove()})
              .transform(new Response(product)).text();
          } else {
            product = seedOnce(product, anchor, replacement);
          }
          await expect(exercise(-1)).rejects.toThrow(reason);
          console.info(`height drag seed refused ${mode}/${scenario}: ${reason}`);
        }
        if (routed) {
          const source = transitionSource(springDeclaration(config), {drag:true, bounds:true, routed, travel:200});
          const unseeded = await publish(dir, 'without-solver', source, dev);
          product = seedOnce(unseeded, 'function heightSpring(', 'function unusedHeightSpring(');
          await expect(exercise(-1)).rejects.toThrow('spring duration');
          console.info(`height drag seed refused ${mode}/late mount: spring duration`);
        }
      } finally {
        await browser?.close();
        server?.stop(true);
        rmSync(dir, {recursive:true, force:true});
      }
    }, 20000);
  }
}
