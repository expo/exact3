import { expect, test } from 'bun:test';
import { join, resolve } from 'node:path';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { drawClock, mobileProfile, serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;
const map = '[data-testid="line-map"] canvas';

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} draws the line and train behind the authored rows`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({viewport:{width:390,height:844}, deviceScaleFactor:1});
      await page.goto(site.url.href);
      expect(await page.getByTestId('map-name-mv').count()).toBe(1);
      expect(await page.locator(map).count()).toBe(1);
      await page.waitForFunction(selector => {
        const canvas = document.querySelector(selector);
        const ctx = canvas.getContext('2d');
        return ctx.getImageData(Math.floor(canvas.width / 2), Math.floor(canvas.height / 2), 1, 1).data[3] > 0;
      }, map);
      const oracle = await Bun.file(join(publication, 'runner.json')).json();
      const pixels = await page.locator(map).evaluate((canvas, commands) => {
        const ctx = canvas.getContext('2d');
        return commands.filter(c => c.op === 'FillRect').map(({args: [x, y, width, height]}) => {
          return Array.from(ctx.getImageData(Math.floor(x + width / 2), Math.floor(y + height / 2), 1, 1).data);
        });
      }, oracle.map.initial);
      expect(pixels).toEqual([[191, 191, 191, 255], [41, 128, 230, 255]]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

function observeDraws() {
  // Keep the platform Worker and canvas. Log each real request/reply and
  // optionally hold one delivery at the browser boundary.
  const PlatformWorker = Worker;
  const probe = globalThis.drawProbe = { workers: [], ended: [], sent: [], received: [], held: [], fills: [], hold: false };
  globalThis.Worker = class extends PlatformWorker {
    constructor(...args) {
      super(...args);
      probe.workers.push(performance.now());
    }
    postMessage(data, transfer) {
      if (Array.isArray(data) && typeof data[0] === 'number') probe.sent.push([data[0], data[1], data[2].byteLength, performance.now()]);
      super.postMessage(data, transfer);
    }
    terminate() {
      probe.ended.push(performance.now());
      super.terminate();
    }
    set onmessage(handle) {
      super.onmessage = event => {
        const data = event.data;
        if (Array.isArray(data)) {
          probe.received.push([data[0], data[1], data[2].byteLength, performance.now()]);
          if (probe.hold) {
            probe.held.push(() => handle(event));
            return;
          }
        }
        handle(event);
      };
    }
  };
  const fill = CanvasRenderingContext2D.prototype.fillRect;
  CanvasRenderingContext2D.prototype.fillRect = function (...args) {
    if (this.canvas.parentElement?.dataset.testid === 'line-map') {
      probe.fills.push([this.fillStyle, args, performance.now()]);
    }
    return fill.apply(this, args);
  };
}

test('publishes complete RGBA frames from the current canvas inputs', async () => {
  const output = mkdtempSync(join(tmpdir(),'exact-pixel-drawing-'));
  const browser = await suiteBrowser();
  try {
    const build = Bun.spawn(['cargo','test','-q','-p','exact-static-web','--test',
      'commit-window-drawing','publish_pixel_drawer'], {
      cwd:resolve(import.meta.dir,'../../..'), env:{...process.env,EXACT_PIXEL_DRAWING:output},
      stdout:'inherit', stderr:'inherit',
    });
    expect(await build.exited).toBe(0);
    for (const mode of ['release','development']) {
      const site = serve(join(output,mode));
      const page = await browser.newPage({deviceScaleFactor:1});
      try {
        await page.addInitScript(observeDraws);
        await page.goto(site.url.href);
        const pixels = async (id,width,height,first) => {
          await page.waitForFunction(([id,width,height,first]) => {
            const canvas = document.querySelector('[data-testid="'+id+'"] canvas');
            if (canvas?.width !== width || canvas.height !== height) return false;
            const rgba = canvas.getContext('2d').getImageData(0,0,width,height).data;
            return rgba.every((v,i) => v === [first+4*Math.floor(i/4),0,0,255][i%4]);
          },[id,width,height,first],{timeout:3000});
        };
        await pixels('node',4,4,0);
        await pixels('inspector',8,3,8);
        const original = await page.locator('[data-testid="node"] canvas').elementHandle();
        await click(page,'edit');
        await pixels('node',4,4,1);
        const truncated = page.waitForEvent('console',{predicate:msg =>
          msg.type()==='error' && msg.text().includes('incomplete RGBA frame'),timeout:3000});
        await click(page,'tick');
        await truncated;
        await pixels('node',4,4,1);
        await pixels('inspector',8,3,9);
        await page.evaluate(() => { drawProbe.hold = true; });
        await click(page,'edit');
        await wait(page,'held',1);
        await click(page,'edit');
        await pixels('node',4,4,1);
        const stale = await page.evaluate(() => {
          drawProbe.hold = false;
          drawProbe.held.shift()();
          return document.querySelector('[data-testid="node"] canvas').getContext('2d')
            .getImageData(0,0,1,1).data[0];
        });
        expect(stale).toBe(1);
        await pixels('node',4,4,4);
        expect(await original.evaluate(canvas => canvas === document.querySelector('[data-testid="node"] canvas'))).toBe(true);
        await click(page,'toggle');
        expect(await page.getByTestId('inspector').count()).toBe(0);
        await click(page,'tick');
        await pixels('node',4,4,5);
        await click(page,'toggle');
        await pixels('inspector',8,3,10);
      } finally {
        await page.close();
        site.stop(true);
      }
    }
  } finally {
    await browser.close();
    rmSync(output,{recursive:true,force:true});
  }
},120000);

const frame = page => page.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
const count = (page, field) => page.evaluate(field => globalThis.drawProbe[field].length, field);
const crossing = page => page.evaluate(() => {
  const [, , sent, started] = drawProbe.sent.at(-1);
  const [, , received, finished] = drawProbe.received.at(-1);
  return {sent,received,workerRoundTripMs:finished-started};
});
const wait = (page, field, length) => page.waitForFunction(([field,length]) => globalThis.drawProbe[field].length >= length, [field,length]);
const click = (page, id) => page.getByTestId(id).click();
const drawSeed = async (page, target, from, to, holdBoard = false) => {
  await page.route(target, async route => {
    const response = await route.fetch();
    const html = await response.text();
    const parts = html.split(from);
    expect(parts.length, 'seed anchor').toBe(2);
    let body = parts.join(to);
    if (holdBoard) {
      const head = body.split('<head>');
      expect(head.length, 'document head anchor').toBe(2);
      body = head.join('<head><style id="draw-held-board">[data-testid="board-north"]{visibility:hidden!important}</style>');
    }
    await route.fulfill({response, body});
  });
};

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} follows the runner through a departure and redraws once for station selection`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({viewport:{width:390,height:844}, deviceScaleFactor:1});
      await page.addInitScript(observeDraws);
      await page.addInitScript(drawClock);
      await page.goto(site.url.href);
      await wait(page, 'fills', 2);
      const oracle = await Bun.file(join(publication, 'runner.json')).json();
      await mobileProfile(page);
      for (const [at, checkpoint] of [[1_680_000,'departure'], [1_681_000,'following']]) {
        const fills = await count(page,'fills'), sent = await count(page,'sent');
        const turnMs = await page.evaluate(at => tickDraw(at), at);
        await wait(page, 'fills', fills+2);
        const last = await page.evaluate(() => drawProbe.fills.filter(row => row[0] === '#2980e6').at(-1)[1]);
        const expected = oracle.map[checkpoint].filter(c => c.op === 'FillRect').at(-1).args;
        expect(last).toEqual(expected);
        const calls = await count(page,'sent')-sent;
        expect(calls).toBe(1);
        console.log(JSON.stringify({mode,checkpoint,calls,turnMs,...await crossing(page)}));
      }
      await click(page,'change-station');
      await frame(page);
      const before = await count(page,'sent'), painted = await count(page,'fills');
      await page.getByTestId('station-paloalto').first().click();
      await wait(page,'fills',painted+2);
      await frame(page);
      expect(await count(page,'sent')-before).toBe(1);
      expect(await page.getByTestId('station-name').textContent()).toBe('Palo Alto');
      const coldSite = serve(join(publication, `selected-${mode}`));
      try {
        const cold = await browser.newPage({viewport:{width:390,height:844},deviceScaleFactor:1});
        await cold.addInitScript(observeDraws);
        await cold.addInitScript(drawClock);
        await cold.goto(coldSite.url.href);
        await wait(cold,'fills',2);
        expect(await cold.getByTestId('station-name').textContent()).toBe('Palo Alto');
        const paint = tab => tab.locator(map + ':visible').evaluate(canvas => canvas.toDataURL());
        expect(await paint(page)).toBe(await paint(cold));
        const rows = tab => tab.locator('[data-testid^="map-name-"]:visible').allTextContents();
        expect(await rows(page)).toEqual(await rows(cold));
      } finally {
        coldSite.stop(true);
      }
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 20_000);

  test.skipIf(!publication)(`${mode} draws changed ticks, skips quiet ticks, and refuses stale replies`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const rows of [8,64]) {
        const site = serve(join(publication, `drawing-${mode}-${rows}`));
        try {
          for (const seed of ['control','quiet','stale']) {
            const page = await browser.newPage({viewport:{width:390,height:844}, deviceScaleFactor:1});
            try {
              let moduleRequests = 0;
              page.on('request', request => {
                if (new URL(request.url()).pathname.endsWith('.wasm')) moduleRequests++;
              });
              if (seed === 'quiet') {
                await drawSeed(page,site.url.href,'if(!drawDepth&&drawBatch.length)publishDraw(drawBatch.splice(0));','if(!drawDepth)publishDraw(drawBatch.splice(0));');
                await drawSeed(page,'**/drawers/*.js',
                  'for (const [canvas,args] of rows) {',
                  'for(const record of drawBoxes.values()){if(record.sent===record.version){record.version++;requestDrawing(record);}}for (const [canvas,args] of rows) {');
              }
              if (seed === 'stale') await drawSeed(page,'**/drawers/*.js','if (!record.failed && drawAttached(record)&&record.version===version) {','if (!record.failed && drawAttached(record)) {');
              await page.addInitScript(observeDraws);
              await page.addInitScript(drawClock);
              await page.goto(site.url.href);
              await wait(page,'fills',2);
              if (seed === 'control') await mobileProfile(page);
              expect(await page.getByTestId('authored-marker').textContent()).toBe('/*draw.end*/');
              expect(await page.getByTestId('retained').count()).toBe(rows);
              expect(moduleRequests, 'one module request per publication').toBe(1);
              expect(await count(page,'workers')).toBe(1);
              const before = await count(page,'sent');
              const quietMs = await page.evaluate(() => tickDraw(1000));
              await frame(page);
              expect(await page.getByTestId('unrelated').textContent()).toBe('1');
              const quietCalls = await count(page,'sent')-before;
              expect(quietCalls, 'quiet tick calls').toBe(seed === 'quiet' ? 1 : 0);
              if (seed === 'quiet') {
                console.log(`${mode}/${rows} excess-work seed issued ${quietCalls} call on an unchanged tick`);
                continue;
              }

              await click(page,'run');
              const calls = await count(page,'sent'), fills = await count(page,'fills');
              const turnMs = await page.evaluate(() => tickDraw(2000));
              await wait(page,'fills',fills+2);
              expect(await count(page,'sent')-calls, 'changed tick calls').toBe(1);
              const work = await crossing(page);
              expect(work.sent).toBeLessThanOrEqual(320);
              expect(work.received).toBe(120);
              if (seed === 'control') console.log(JSON.stringify({mode,rows,quietCalls,quietMs,turnMs,...work}));

              await page.evaluate(() => { drawProbe.hold = true; tickDraw(3000); });
              await wait(page,'held',1);
              await page.evaluate(() => tickDraw(4000));
              const prior = await count(page,'fills');
              await page.evaluate(() => drawProbe.held.shift()());
              const staleFills = await count(page,'fills')-prior;
              expect(staleFills, 'outdated reply paints').toBe(seed === 'stale' ? 2 : 0);
              if (seed === 'stale') console.log(`${mode}/${rows} stale-reply seed painted ${staleFills} rectangles`);
              await wait(page,'held',1);
              await page.evaluate(() => drawProbe.held.shift()());
              expect(await count(page,'fills')-prior).toBe(seed === 'stale' ? 4 : 2);

              await click(page,'refuse');
              expect(await page.getByTestId('station-row').count()).toBe(1);
              const afterRefusal = await count(page,'sent');
              await frame(page);
              expect(await count(page,'sent')).toBe(afterRefusal);
              await page.evaluate(() => tickDraw(5000));
              await wait(page,'held',1);
              await click(page,'hide');
              expect(await page.getByTestId('station-row').count()).toBe(0);
              await wait(page,'ended',1);
              const painted = await count(page,'fills');
              await page.evaluate(() => drawProbe.held.shift()());
              expect(await count(page,'fills')).toBe(painted);
              expect(moduleRequests, 'a changed turn does not load the module again').toBe(1);
              expect(await count(page,'workers')).toBe(1);
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
  }, 30_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} redraws at the new content box and device scale`, async () => {
    const site = serve(join(publication, `drawing-${mode}-8`));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage({viewport:{width:390,height:844},deviceScaleFactor:1});
      await page.addInitScript(observeDraws);
      await page.addInitScript(drawClock);
      await page.addInitScript(() => {
        const media = globalThis.matchMedia;
        globalThis.matchMedia = query => {
          const result = media(query);
          if (query.startsWith('(resolution: ')) globalThis.drawResolutionQuery = result;
          return result;
        };
      });
      await page.goto(site.url.href);
      await wait(page,'fills',2);
      const size = () => page.locator(map).evaluate(canvas => [canvas.width,canvas.height]);
      expect(await size()).toEqual([390,160]);
      await page.setViewportSize({width:540,height:844});
      await wait(page,'fills',4);
      expect(await size()).toEqual([540,160]);
      expect(await count(page,'sent')).toBe(2);
      const cdp = await page.context().newCDPSession(page);
      await cdp.send('Emulation.setDeviceMetricsOverride', {
        width:540,height:844,deviceScaleFactor:2,mobile:false,
      });
      // Chromium's emulation updates the scale without sending a media-query
      // event. Deliver the platform observation for the same CSS box.
      await page.evaluate(() => {
        if (devicePixelRatio !== 2 || drawResolutionQuery.matches) throw Error('DPR did not cross the query');
        drawResolutionQuery.dispatchEvent(new Event('change'));
      });
      await wait(page,'fills',6);
      expect(await size()).toEqual([1080,320]);
      expect(await count(page,'sent')).toBe(3);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);

  test.skipIf(!publication)(`${mode} starts the drawer after the board frame, including a failed fetch`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      for (const early of [false,true]) {
        const page = await browser.newPage({viewport:{width:390,height:844}});
        const failures = [];
        let attempts = 0;
        try {
          if (early) await drawSeed(page,site.url.href,
            'requestAnimationFrame(()=>requestAnimationFrame(start));',
            'start();',true);
          await page.addInitScript(() => {
            const raf = globalThis.requestAnimationFrame;
            const board = () => {
              const visible = document.querySelector('[data-testid="board-north"]');
              if (visible?.getBoundingClientRect().width && getComputedStyle(visible).visibility === 'visible') {
                globalThis.boardFrame = performance.now();
              }
              else raf(board);
            };
            raf(board);
          });
          await page.addInitScript(drawClock);
          page.on('console', message => {
            if (message.text().startsWith('Canvas 2D map:')) failures.push(message.text());
          });
          const stages = [];
          const carrier = [];
          await page.route('**/drawers/*.js', async route => {
            carrier.push(await page.evaluate(() => Boolean(globalThis.boardFrame)));
            await route.continue();
          });
          const attempted = Promise.withResolvers();
          const reported = Promise.withResolvers();
          page.on('console', message => { if (message.text().startsWith('Canvas 2D map:')) reported.resolve(); });
          await page.route('**/drawers/*.wasm', async route => {
            attempts++;
            stages.push(await page.evaluate(() => Boolean(globalThis.boardFrame)));
            await route.fulfill({status:503});
            if (early) await page.evaluate(() => document.getElementById('draw-held-board').remove());
            attempted.resolve();
          });
          await page.goto(site.url.href);
          await page.waitForFunction(() => Boolean(globalThis.boardFrame));
          await attempted.promise;
          await reported.promise;
          expect(await page.getByTestId('map-name-mv').count()).toBe(1);
          expect(attempts).toBe(1);
          expect(carrier, 'the carrier fetch crossed the first board frame').toEqual([!early]);
          expect(stages, 'the module fetch crossed the first board frame').toEqual([!early]);
          await page.evaluate(() => tickDraw(1000));
          await frame(page);
          expect(attempts, 'fetch is spent for this document').toBe(1);
          expect(failures).toEqual(['Canvas 2D map: drawer fetch returned HTTP 503; reload to retry']);
        } finally {
          await page.context().close();
        }
      }
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 20_000);
}


for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} keeps the page interactive while a worker drawer spins`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const onPage of [false,true]) {
        const site = serve(join(publication, `drawing-${onPage ? 'page-' : ''}${mode}-8`));
        const page = await browser.newPage({viewport:{width:390,height:844}});
        const cdp = await page.context().newCDPSession(page);
        try {
          let requested = 0;
          await page.route('**/drawers/*.wasm', async route => {
            requested++;
            await route.fulfill({path:join(publication,'spin.wasm'), contentType:'application/wasm'});
          });
          await page.addInitScript(drawClock);
          await page.addInitScript(observeDraws);
          await page.goto(site.url.href);
          await wait(page,'fills',2);
          expect(requested).toBe(1);
          await click(page,'run');
          const hasBegun = page.waitForEvent('console', {predicate:m => m.text() === 'drawer spin tick'});
          await page.evaluate(() => {
            setTimeout(() => {
              console.debug('drawer spin tick');
              tickDraw(1000);
              globalThis.spinReturned = true;
            }, 0);
          });
          await hasBegun;
          const before = performance.now();
          const result = await Promise.race([
            page.evaluate(() => new Promise(done => requestAnimationFrame(() =>
              done({returned:spinReturned, requests:drawProbe.sent.length, replies:drawProbe.received.length})
            ))).catch(error => String(error)),
            Bun.sleep(500).then(() => null),
          ]);
          const elapsed = performance.now()-before;
          if (onPage) {
            expect(result, 'page frame during spinning draw').toBeNull();
            await cdp.send('Runtime.terminateExecution');
          } else {
            expect(result).toEqual({returned:true, requests:2, replies:1});
            await click(page,'hide');
            expect(await page.locator(map).count()).toBe(0);
          }
          console.log(JSON.stringify({mode, transport:onPage ? 'page' : 'worker',
            frameDuringSpin:result !== null, elapsedMs:elapsed}));
        } finally {
          await page.context().close();
          site.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} hands off only the latest accepted rows after a held carrier load`, async () => {
    const site = serve(join(publication, `drawing-${mode}-8`));
    const browser = await suiteBrowser();
    try {
      for (const outcome of ['live','retired','serial']) {
        const retire = outcome === 'retired', serial = outcome === 'serial';
        const page = await browser.newPage({viewport:{width:390,height:844}});
        const opened = Promise.withResolvers(), resume = Promise.withResolvers();
        try {
          let moduleRequests = 0;
          page.on('request',request => {
            if (new URL(request.url()).pathname.endsWith('.wasm')) moduleRequests++;
          });
          const moduleStarted = page.waitForRequest('**/drawers/*.wasm', {timeout:3000});
          moduleStarted.catch(() => {});
          if (serial) await drawSeed(page, site.url.href,
            'pending.forEach(([i],canvas)=>{if(r.contains(canvas))load(i)});', '');
          await page.route('**/drawers/*.js', async route => {
            opened.resolve();
            await resume.promise;
            await route.continue();
          });
          await page.addInitScript(drawClock);
          await page.addInitScript(observeDraws);
          await page.goto(site.url.href, {waitUntil:'domcontentloaded'});
          await opened.promise;
          if (serial) {
            await frame(page);
            expect(moduleRequests, 'serial seed misses the request before carrier release').toBe(0);
          } else {
            await moduleStarted;
          }
          await click(page,'run');
          await page.evaluate(() => { tickDraw(1000); tickDraw(2000); });
          await click(page,'refuse');
          expect(await page.getByTestId('station-row').count()).toBe(1);
          if (retire) await click(page,'hide');
          expect(await count(page,'sent')).toBe(0);
          const fetched = page.waitForResponse('**/drawers/*.js');
          resume.resolve();
          await fetched;
          if (retire) {
            await frame(page);
            expect(await page.locator(map).count()).toBe(0);
            expect(await count(page,'sent')).toBe(0);
          } else {
            await wait(page,'fills',2);
            expect(await count(page,'sent')).toBe(1);
            const [, [x,y,w,h]] = await page.evaluate(() => drawProbe.fills[1]);
            expect([x,w,h]).toEqual([172,10,10]);
            expect(y).toBeCloseTo(21.72, 8);
          }
          expect(moduleRequests, 'the worker reuses the early module').toBe(1);
          expect(await count(page,'workers')).toBe(retire ? 0 : 1);
        } finally {
          resume.resolve();
          await page.context().close();
        }
      }
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 12_000);
}
