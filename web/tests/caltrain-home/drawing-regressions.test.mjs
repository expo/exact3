import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { cdpBrowser, suiteBrowser } from '../../../tools/browser/launch.mjs';
import { serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;
const selector = id => `[data-testid="map-${id}"] canvas`;
const frame = page => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));

function observe() {
  globalThis.trains = {};
  globalThis.drawWork = { started: 0, ended: 0, sent: 0, visits: 0, cleared: 0 };
  globalThis.drawFailures = [];
  globalThis.drawHeld = [];
  const report = console.error;
  console.error = (message, ...rest) => {
    if (message.startsWith?.('Canvas 2D map:')) drawFailures.push(message);
    report(message, ...rest);
  };
  const PlatformWorker = Worker;
  let worker;
  globalThis.dropDrawingWorker = () => PlatformWorker.prototype.terminate.call(worker);
  globalThis.Worker = class extends PlatformWorker {
    constructor(...args) {
      super(...args);
      worker = this;
      drawWork.started++;
    }
    terminate() {
      drawWork.ended++;
      return super.terminate();
    }
    postMessage(message, transfer) {
      if (typeof message[0] === 'number') drawWork.sent++;
      return super.postMessage(message, transfer);
    }
    set onmessage(handle) {
      super.onmessage = event => {
        if (Array.isArray(event.data) && globalThis.holdDrawReply) {
          drawHeld.push(() => handle(event));
        } else handle(event);
      };
    }
  };
  const media = globalThis.matchMedia;
  globalThis.matchMedia = query => {
    const result = media(query);
    if (query.startsWith('(resolution: ')) {
      globalThis.drawResolutionQuery = result;
      const add = result.addEventListener, remove = result.removeEventListener;
      let active, wrapped;
      result.addEventListener = function (name, listener, options) {
        drawWork.resolution = (drawWork.resolution ?? 0) + 1;
        active = listener;
        wrapped = event => {
          if (options.once) {
            active = undefined;
            drawWork.resolution--;
          }
          listener(event);
        };
        return add.call(this, name, wrapped, options);
      };
      result.removeEventListener = function (name, listener, options) {
        if (active === listener) {
          active = undefined;
          drawWork.resolution--;
          return remove.call(this, name, wrapped, options);
        }
        return remove.call(this, name, listener, options);
      };
    }
    return result;
  };
  const contains = Node.prototype.contains;
  Node.prototype.contains = function (node) {
    if (node?.tagName === 'CANVAS') drawWork.visits++;
    return contains.call(this, node);
  };
  const clear = CanvasRenderingContext2D.prototype.clearRect;
  CanvasRenderingContext2D.prototype.clearRect = function (...args) {
    if (this.canvas.parentElement.dataset.testid === 'map-0') drawWork.cleared++;
    return clear.apply(this, args);
  };
  const fill = CanvasRenderingContext2D.prototype.fillRect;
  CanvasRenderingContext2D.prototype.fillRect = function (...args) {
    if (this.fillStyle === '#2980e6') {
      const id = this.canvas.parentElement.dataset.testid;
      (trains[id] ??= []).push(args[1]);
    }
    return fill.apply(this, args);
  };
}

async function withPage(mode, size, check) {
  const site = serve(join(publication, `drawing-regression-${mode}-${size}`));
  const browser = await suiteBrowser();
  try {
    const page = await browser.newPage();
    await page.addInitScript(observe);
    await check(page, site.url.href);
  } finally {
    await browser.close();
    site.stop(true);
  }
}

const position = (page, id, y) => page.waitForFunction(([id, y]) =>
  Math.abs(trains['map-' + id]?.at(-1) - y) < 1e-8, [id, y], {timeout: 2000});
const trainY = elapsed => 21 + 108 * (10_000 - elapsed) / 1_200_000;
const click = (page, id) => page.getByTestId(id).click();
const pixels = page => page.locator(selector(0)).evaluate(canvas => canvas.toDataURL());
const failures = page => page.evaluate(() => drawFailures);
async function resizeFirstCanvas(page) {
  await page.addStyleTag({content: '[data-testid="map-0"] { width: 600px !important }'});
  await page.waitForFunction(selector => document.querySelector(selector).style.width === '600px', selector(0));
}
const work = page => page.evaluate(() => ({
  workers: drawWork.started - drawWork.ended,
  resolution: drawWork.resolution,
  sent: drawWork.sent,
}));

async function editCarrier(page, edits) {
  await page.route('**/drawers/*.js', async route => {
    const response = await route.fetch();
    let body = await response.text();
    for (const [anchor, replacement] of edits) {
      const parts = body.split(anchor);
      expect(parts.length, anchor).toBe(2);
      body = parts.join(replacement);
    }
    await route.fulfill({response, body});
  });
}

async function checkCacheReturn(mode, size, seed) {
  const site = serve(join(publication, `drawing-regression-${mode}-${size}`), false, true);
  const browser = await cdpBrowser({needs: ['bfcache']});
  const {cdp} = browser, {sessionId} = await browser.page();
  const send = (method, params) => cdp.send(method, params, sessionId, 3000);
  const cacheMisses = [];
  let pageEvent;
  const receive = message => {
    if (message.sessionId !== sessionId) return;
    if (message.method === pageEvent?.method) pageEvent.resolve();
    if (message.method === 'Page.backForwardCacheNotUsed') cacheMisses.push(message.params);
  };
  cdp.listeners.push(receive);
  const navigate = async (method, params, event) => {
    const {promise, resolve, reject} = Promise.withResolvers();
    const timeout = setTimeout(() => reject(Error('Missing ' + event)), 3000);
    pageEvent = {method: event, resolve};
    try {
      await Promise.all([send(method, params), promise]);
    } finally {
      clearTimeout(timeout);
      pageEvent = undefined;
    }
  };
  const evaluate = async expression => {
    const result = await send('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true});
    expect(result.exceptionDetails, expression).toBeUndefined();
    return result.result.value;
  };
  const see = (condition, expected = true) => evaluate(
    `new Promise(resolve => { const start = performance.now();
      function check() {
        if ((${condition}) === ${expected}) resolve(true);
        else if (performance.now() - start > 800) resolve(false);
        else requestAnimationFrame(check);
      }
      check();
    })`,
  );
  const pageTransitions = seed => {
    self.drawPage = {hide: false, show: false};
    addEventListener('pagehide', event => {
      drawPage.hide = event.isTrusted && event.persisted;
      if (drawPage.hide && self.holdDrawReply) dropDrawingWorker();
    });
    addEventListener('pageshow', event => {
      drawPage.show = event.isTrusted && event.persisted;
      if (drawPage.show && seed) event.stopImmediatePropagation();
    });
  };
  try {
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', {source: `(${observe})();(${pageTransitions})(${seed});`});
    await navigate('Page.navigate', {url: site.url.href}, 'Page.loadEventFired');
    const {entries, currentIndex} = await send('Page.getNavigationHistory');
    const showPixels = `document.querySelector(${JSON.stringify(selector(0))}).toDataURL()`;
    expect(await see('Object.keys(trains).length', size)).toBe(true);
    const before = await evaluate(showPixels), started = performance.now();
    await evaluate('self.holdDrawReply=true;document.querySelector("[data-testid=move]").click()');
    expect(await see('drawHeld.length', 1)).toBe(true);
    await evaluate('document.querySelector("[data-testid=move-extra]").click()');
    await navigate('Page.navigate', {url: new URL('outside', site.url).href}, 'Page.loadEventFired');
    await navigate('Page.navigateToHistoryEntry', {entryId: entries[currentIndex].id}, 'Page.frameNavigated');
    expect(cacheMisses).toEqual([]);
    expect(await see('drawPage.show')).toBe(true);
    expect(await evaluate('drawPage')).toEqual({hide: true, show: true});
    expect(await evaluate('drawFailures'), 'the persisted pageshow expires the in-flight draw immediately')
      .toEqual(seed ? [] : ['Canvas 2D map: draw expired on return from the page cache']);
    if (seed) return;
    await evaluate('self.holdDrawReply=false;for(const deliver of drawHeld.splice(0))deliver()');
    const expectedPositions = Array.from({length: size - 1}, (_, i) => trainY(i === 0 ? 2000 : 0));
    expect(await see(`${JSON.stringify(expectedPositions)}.every((y,i) =>
      trains["map-"+(i+1)]?.length===2&&Math.abs(trains["map-"+(i+1)].at(-1)-y)<1e-8)`)).toBe(true);
    expect(await evaluate('drawWork.sent')).toBe(2 * size);
    expect(await evaluate(showPixels)).toBe(before);
    expect(await evaluate('drawWork.started-drawWork.ended')).toBe(size > 1 ? 1 : 0);
    expect(await evaluate('drawWork.ended')).toBe(1);
    console.log(JSON.stringify({mode, cached: size, recoveryMessages: size - 1, ms: performance.now() - started}));
  } finally {
    cdp.listeners.splice(cdp.listeners.indexOf(receive), 1);
    await browser.close();
    site.stop(true);
  }
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} reports a superseded Wasm trap and draws the newest accepted input`, async () => {
    for (const [size, seed] of [[1, false], [8, false], [1, true]]) {
      await withPage(mode, size, async (page, url) => {
        const sent = () => page.evaluate(() => drawWork.sent);
        if (seed) await editCarrier(page, [[
          'if (drawAttached(record)) drawRefuseValues(record,reply,args);',
          'if (drawAttached(record)&&record.version===version) drawRefuseValues(record,reply,args);',
        ]]);
        await page.route('**/drawers/*.wasm', route => route.fulfill({
          path: join(publication, 'regression-trap.wasm'), contentType: 'application/wasm',
        }));
        await page.goto(url);
        for (let i = 0; i < size; i++) await position(page, i, trainY(0));
        const before = await pixels(page), started = performance.now();
        await page.evaluate(() => { self.holdDrawReply = true; });
        await click(page, 'move');
        await page.waitForFunction(() => drawHeld.length === 1);
        await click(page, 'move');
        expect(await sent()).toBe(size + 1);
        expect(await pixels(page)).toBe(before);
        await page.evaluate(() => drawHeld.shift()());
        const diagnostic = 'Canvas 2D map: unreachable; change the drawing arguments to retry';
        expect(await failures(page), 'one diagnostic for the superseded Wasm trap')
          .toEqual(seed ? [] : [diagnostic]);
        expect(await pixels(page)).toBe(before);
        await page.waitForFunction(() => drawHeld.length === 1);
        await page.evaluate(() => { self.holdDrawReply = false; drawHeld.shift()(); });
        await position(page, 0, trainY(2000));
        expect(await sent()).toBe(size + 2);
        console.log(JSON.stringify({mode, size, seed, trapMessages: (await sent()) - size,
          supersededDiagnostics: (await failures(page)).length, ms: performance.now() - started}));
        if (seed) return;

        const good = await pixels(page);
        await page.evaluate(() => { self.holdDrawReply = true; });
        await click(page, 'rewind');
        await page.waitForFunction(() => drawHeld.length === 1);
        await resizeFirstCanvas(page);
        await page.evaluate(() => { self.holdDrawReply = false; drawHeld.shift()(); });
        await click(page, 'quiet');
        expect(await failures(page)).toEqual([diagnostic, diagnostic]);
        expect(await pixels(page)).toBe(good);
        expect(await sent()).toBe(size + 3);
        await click(page, 'move');
        await page.waitForFunction(() => trains['map-0'].length === 3);
        await position(page, 0, trainY(2000));
        expect(await sent()).toBe(size + 4);
      });
    }
  }, 15_000);

  for (const [kind, invalid, reason, terminal] of [
    ['numeric kind', 'args[3]="bad"', 'drawer number needs a number', true],
    ['record length', 'args[0]=[args[0][0].slice(0,3)]', 'drawer record differs from its declared field count', true],
    ['non-finite number', 'args[3]=Infinity', 'drawer number needs a finite value', false],
    ['oversized text', 'args[1]="a".repeat((1<<20)+1)', 'drawer arguments exceed 1 MiB', false],
  ]) {
    test.skipIf(!publication)(`${mode} classifies and reports a packing refusal for ${kind}`, async () => {
      for (const [size, seed] of [[1, false], [8, false], [1, true]]) await withPage(mode, size, async (page, url) => {
        const anchor = 'if (drawSame(record.args,args)) return;';
        const edits = [[anchor, `if(args[3]===1000){args=args.slice();${invalid};}${anchor}`]];
        if (seed) edits.push([
          'if (error instanceof DrawingValueError) drawRefuseValues(record,error.message);',
          `if (${terminal}) drawRefuseValues(record,error.message);`,
        ]);
        await editCarrier(page, edits);
        await page.goto(url);
        for (let i = 0; i < size; i++) await position(page, i, trainY(0));
        const before = await pixels(page), start = performance.now();
        await click(page, 'move');
        const fix = terminal ? 'check the declared drawing layout' : 'change the drawing arguments to retry';
        const expected = [`Canvas 2D map: ${reason}; ${fix}`];
        expect(await failures(page)).toHaveLength(1);
        await resizeFirstCanvas(page);
        await click(page, 'quiet');
        await frame(page);
        expect(await pixels(page)).toBe(before);
        expect(await failures(page)).toHaveLength(1);
        expect((await work(page)).sent).toBe(size);
        await click(page, 'move');
        if (terminal !== seed) {
          await frame(page);
          expect((await work(page)).sent).toBe(size);
          expect(await pixels(page)).toBe(before);
          await click(page, 'hide');
          await click(page, 'show');
        }
        await position(page, 0, trainY(2000));
        expect((await work(page)).sent).toBe(size + 1);
        if (!seed) expect(await failures(page)).toEqual(expected);
        console.log(JSON.stringify({mode, size, seed, kind, resumedBeforeRemount: terminal === seed,
          sentAfterRefusal: (await work(page)).sent - size, ms: performance.now() - start}));
      });
    }, 15_000);
  }

  test.skipIf(!publication)(`${mode} releases the last drawing worker and resolution listener and reopens both`, async () => {
    for (const seed of [false, true]) await withPage(mode, 1, async (page, url) => {
      if (seed) await editCarrier(page, [
        ['if (!state.records.size) closeDrawModule(state);', 'if (false) closeDrawModule(state);'],
        ['if (!drawBoxes.size) unwatchDrawResolution();', ''],
      ]);
      await page.goto(url);
      await position(page, 0, trainY(0));
      expect(await work(page)).toEqual({workers: 1, resolution: 1, sent: 1});
      const before = await pixels(page);
      await page.getByTestId('hide').focus();
      await page.keyboard.press('Tab');
      expect(await page.evaluate(() => document.activeElement.dataset.testid)).toBe('show');
      await click(page, 'hide');
      await frame(page);
      expect(await page.locator(selector(0)).count()).toBe(0);
      expect(await work(page), 'no drawing worker or resolution listener after last unmount')
        .toEqual({workers: +seed, resolution: +seed, sent: 1});
      if (seed) return;
      await page.evaluate(() => drawResolutionQuery.dispatchEvent(new Event('change')));
      expect(await work(page)).toEqual({workers: 0, resolution: 0, sent: 1});
      await click(page, 'show');
      await page.waitForFunction(() => trains['map-0'].length === 2);
      expect(await pixels(page)).toBe(before);
      expect(await work(page)).toEqual({workers: 1, resolution: 1, sent: 2});
    });
  }, 10_000);

  test.skipIf(!publication)(`${mode} replaces an in-flight drawing worker on a real cached return`, async () => {
    for (const [size, seed] of [[1, false], [8, false], [8, true]]) await checkCacheReturn(mode, size, seed);
  }, 15_000);

  test.skipIf(!publication)(`${mode} publishes the nested accepted drawing after the outer turn`, async () => {
    for (const seed of [false, true]) {
      await withPage(mode, 8, async (page, url) => {
        const edits = [['commitView();scan(true);', 'commitView();self.afterDrawCommit?.();scan(true);']];
        if (seed) edits.push([
          'const drawStart=drawBatch.length;drawDepth++;',
          'const drawStart=drawBatch.length;if(drawDepth)drawBatch.length=0;drawDepth++;',
        ]);
        await page.route(url, async route => {
          const response = await route.fetch();
          let body = await response.text();
          for (const [anchor, replacement] of edits) {
            const parts = body.split(anchor);
            expect(parts.length, anchor).toBe(2);
            body = parts.join(replacement);
          }
          await route.fulfill({response, body});
        });
        await page.goto(url);
        await position(page, 0, trainY(0));
        await page.evaluate(() => {
          self.afterDrawCommit = () => {
            delete self.afterDrawCommit;
            document.querySelector('[data-testid=move-extra]').click();
          };
        });
        await click(page, 'move');
        await position(page, 1, trainY(2000));
        await position(page, 0, trainY(seed ? 0 : 1000));
        expect(await page.evaluate(() => trains['map-0'].length)).toBe(seed ? 1 : 2);
      });
    }
  }, 10_000);

  test.skipIf(!publication)(`${mode} replays all mounted canvases after a held carrier load`, () =>
    withPage(mode, 8, async (page, url) => {
      const opened = Promise.withResolvers(), resume = Promise.withResolvers();
      await page.route('**/drawers/*.js', async route => {
        opened.resolve();
        await resume.promise;
        await route.continue();
      });
      try {
        await page.goto(url, {waitUntil: 'domcontentloaded'});
        await opened.promise;
        await click(page, 'move');
        await click(page, 'move');
        await click(page, 'refuse');
      } finally {
        resume.resolve();
      }
      await position(page, 0, trainY(2000));
      for (let i = 1; i < 8; i++) await position(page, i, trainY(0));
    }), 10_000);

  test.skipIf(!publication)(`${mode} repairs the DOM after a refused platform turn`, () =>
    withPage(mode, 'refusal', async (page, url) => {
      const errors = [];
      page.on('pageerror', error => errors.push(String(error)));
      await page.goto(url);
      await position(page, 0, trainY(0));
      await click(page, 'refuse');
      await frame(page);
      expect(errors).toEqual([]);
      expect(await page.evaluate(() => drawWork.sent)).toBe(1);
      await click(page, 'move');
      await position(page, 0, trainY(1000));
    }), 10_000);

  // The larger page crosses the 48-node threshold for release binding reuse.
  for (const size of [8, 64]) {
    test.skipIf(!publication)(`${mode} updates shared text and drawing inputs with ${size} canvases`, () =>
      withPage(mode, size, async (page, url) => {
        await page.goto(url);
        await position(page, 0, trainY(0));
        await click(page, 'select');
        expect(await page.getByTestId('selected').innerText()).toBe('b');
        await position(page, 0, 129);
      }), 10_000);
  }

  test.skipIf(!publication)(`${mode} replaces a worker blocked by a timed-out or retired canvas`, async () => {
    for (const retire of [false, true]) {
      await withPage(mode, 8, async (page, url) => {
        const diagnostics = [];
        let downloads = 0;
        page.on('console', message => {
          if (message.type() === 'error') diagnostics.push(message.text());
        });
        await page.route('**/drawers/*.wasm', route => {
          downloads++;
          return route.fulfill({
            path: join(publication, 'regression-spin.wasm'), contentType: 'application/wasm',
          });
        });
        await page.goto(url);
        for (let i = 0; i < 8; i++) await position(page, i, trainY(0));
        await click(page, 'move');
        await page.waitForFunction(() => drawWork.sent > 8);
        await click(page, 'move-extra');
        await click(page, 'move-extra');
        if (retire) {
          await click(page, 'hide');
          expect(await page.locator(selector(0)).count()).toBe(0);
          await page.waitForFunction(() => drawWork.ended === 1, null, {timeout: 800});
        }
        await page.waitForFunction(() => drawWork.ended === 1, null, {timeout: 4000});
        await position(page, 1, trainY(4000));
        expect(await page.evaluate(() => drawWork.started)).toBe(2);
        expect(await page.evaluate(() => trains['map-1'].length)).toBe(2);
        expect(downloads).toBe(1);
        expect(diagnostics.filter(message => message.includes('2000 ms'))).toHaveLength(retire ? 0 : 1);
      });
    }
  }, 15_000);

  test.skipIf(!publication)(`${mode} never replays an unwritten rectangle from a prior draw`, () =>
    withPage(mode, 1, async (page, url) => {
      await page.route('**/drawers/*.wasm', route => route.fulfill({
        path: join(publication, 'stale-output.wasm'), contentType: 'application/wasm',
      }));
      await page.goto(url);
      await position(page, 0, trainY(0));
      await click(page, 'move');
      await page.waitForFunction(() => drawWork.cleared > 1);
      await frame(page);
      const stale = await page.locator(selector(0)).evaluate(canvas => {
        return [...canvas.getContext('2d').getImageData(canvas.width / 2 - 20, 23, 1, 1).data];
      });
      expect(stale).toEqual([0, 0, 0, 0]);
    }), 10_000);

  test.skipIf(!publication)(`${mode} draws one changed canvas without visiting retained canvases`, async () => {
    for (const [size, seed] of [[1, false], [8, false], [64, false], [8, true]]) {
      await withPage(mode, size, async (page, url) => {
        if (seed) {
          await page.route('**/drawers/*.js', async route => {
            const response = await route.fetch();
            const parts = (await response.text()).split('for (const [canvas,args] of rows) {');
            expect(parts.length).toBe(2);
            await route.fulfill({response, body: parts.join(
              'for(const record of drawBoxes.values())drawAttached(record);for (const [canvas,args] of rows) {',
            )});
          });
        }
        await page.goto(url);
        for (let i = 0; i < size; i++) await position(page, i, trainY(0));
        const run = id => page.evaluate(id => {
          const before = {...drawWork}, start = performance.now();
          document.querySelector(`[data-testid=${id}]`).click();
          return {before, turnMs: performance.now() - start};
        }, id);
        const work = async reading => ({turnMs: reading.turnMs, ...await page.evaluate(before => ({
          visits: drawWork.visits - before.visits,
          sent: drawWork.sent - before.sent,
        }), reading.before)});
        const quiet = await run('quiet');
        await frame(page);
        const quietWork = await work(quiet);
        expect([quietWork.visits, quietWork.sent]).toEqual([0, 0]);
        const changed = await run('move');
        await position(page, 0, trainY(1000));
        const changedWork = await work(changed);
        expect(changedWork.visits <= 5).toBe(!seed);
        expect(changedWork.sent).toBe(1);
        console.log(JSON.stringify({mode, size, seed, quiet: quietWork, changed: changedWork}));
      });
    }
  }, 15_000);
}
