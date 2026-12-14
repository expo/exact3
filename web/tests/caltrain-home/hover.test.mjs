import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { brotliCompressSync, constants } from 'node:zlib';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { interceptPublication, leaves, openRoutedSample, serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;
const oracle = publication && await Bun.file(join(publication, 'runner.json')).json();

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} station hover matches the runner with a real pointer`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage();
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.goto(new URL('stations', site.url).href);
      await page.getByTestId('station-sf').hover();
      expect(await leaves(page, 'station-hot-sf')).toEqual(oracle.hovered);
      await page.getByTestId('station-search').hover();
      expect(await leaves(page, 'row-sf')).toEqual(oracle.hovered);
      expect(await page.getByTestId('station-hot-sf').count()).toBe(0);
      expect(errors).toEqual([]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);

  test.skipIf(!publication)(`${mode} hover delivers the latest sample once per frame`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `hover-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage();
            try {
              if (seeded) {
                const anchor = 'function queueHover(node,deliver,event){';
                await interceptPublication(page, site.url.href, anchor,
                  anchor + "deliver(event);return;");
              }
              const errors = [];
              page.on('pageerror', error => errors.push(error.message));
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              await page.mouse.move(700, 600);
              const {work, ms} = await page.evaluate(async () => {
                const count = () => Number(document.querySelector('[data-testid="count"]').textContent);
                await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
                const before = count();
                const start = performance.now();
                const send = (id, type, pointerType = 'mouse') => {
                  document.querySelector(`[data-testid="${id}"]`).dispatchEvent(new PointerEvent(type, {pointerType}));
                };
                send('first', 'pointerenter');
                send('first', 'pointerleave');
                send('second', 'pointerenter');
                send('second', 'pointerleave', 'touch');
                await new Promise(requestAnimationFrame);
                return {work: count() - before, ms: performance.now() - start};
              });
              expect(work).toBe(seeded ? 3 : 1);
              expect(await page.getByTestId('hot').textContent()).toBe('second');
              expect(errors).toEqual([]);
              console.log(JSON.stringify({mode, rows, seeded, turns: work, ms}));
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
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} shares the hover queue through handoff and settles removed targets`, async () => {
    const browser = await suiteBrowser();
    try {
      const failures = [];
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `hover-route-${mode}-${rows}`));
        const page = await browser.newPage();
        try {
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          page.on('console', message => { if (message.type() === 'error') errors.push(message.text()); });
          const chunks = await openRoutedSample(page, site.url.href, mode);
          expect(await page.getByTestId('retained').count()).toBe(rows);
          await page.getByTestId('first').evaluate(node => { self.oldHoverTarget = node; });
          await page.getByTestId('link').evaluate(node => node.click());
          await page.getByTestId('second').waitFor({timeout: 2500}).catch(error => {
            throw Error(errors.join('\n') || error.message);
          });
          await page.getByTestId('second').evaluate(node => node.click());
          expect(await page.getByTestId('pressed').textContent()).toBe('true');
          expect(await page.getByTestId('first').evaluate(node => node === self.oldHoverTarget)).toBe(true);
          expect(chunks.length).toBe(new Set(chunks).size);
          expect(chunks.length).toBe(mode === 'release' ? 3 : 0);

          const result = await page.evaluate(async () => {
            const element = id => document.querySelector(`[data-testid="${id}"]`);
            const count = () => Number(element('count').textContent);
            const send = (id, type, pointerType = 'mouse') => element(id).dispatchEvent(new PointerEvent(type, {pointerType}));
            const frame = () => new Promise(requestAnimationFrame);
            const readings = [];
            async function check(name, perform) {
              const before = count(), start = performance.now();
              perform();
              await frame();
              readings.push({name, turns: count() - before, hot: element('hot').textContent, ms: performance.now() - start});
            }

            await check('handoff', () => {
              send('first', 'pointerenter');
              send('first', 'pointerleave');
              send('second', 'pointerenter');
            });
            await check('retire hot', () => element('retire').click());
            element('restore').click();
            await check('enter first', () => send('first', 'pointerenter'));
            await check('retire pending enter', () => {
              send('first', 'pointerleave');
              send('second', 'pointerenter');
              element('retire').click();
            });
            await check('mouse enter', () => send('first', 'pointerenter'));
            await check('touch leave', () => send('first', 'pointerleave', 'touch'));
            await check('touch enter', () => send('first', 'pointerenter', 'touch'));
            return readings;
          });
          const expected = [['handoff', 1, 'second'], ['retire hot', 1, ''], ['enter first', 1, 'first'],
            ['retire pending enter', 1, ''], ['mouse enter', 1, 'first'], ['touch leave', 1, ''], ['touch enter', 0, '']];
          const readings = result.map(({name, turns, hot}) => [name, turns, hot]);
          if (JSON.stringify(readings) !== JSON.stringify(expected)) failures.push({rows, readings});
          expect(errors).toEqual([]);
          console.log(JSON.stringify({mode, rows, result}));
        } finally {
          await page.context().close();
          site.stop(true);
        }
      }
      expect(failures).toEqual([]);
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} preserves a pending leave for the hot target`, async () => {
    const browser = await suiteBrowser();
    const readings = [];
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `hover-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage();
            try {
              if (seeded) await interceptPublication(page, site.url.href,
                "if(event.type==='pointerleave'&&hover.hot?.node===node)hover.exit=hover.latest;",
                "if(event.type==='pointerleave')hover.exit=hover.latest;");
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              await page.getByTestId('first').hover();
              await page.waitForFunction(() => document.querySelector('[data-testid=hot]').textContent === 'first');
              const reading = await page.evaluate(async () => {
                const element = id => document.querySelector(`[data-testid="${id}"]`);
                const send = (id, phase) => element(id).dispatchEvent(new PointerEvent('pointer' + phase, {pointerType: 'mouse'}));
                const before = Number(element('count').textContent), start = performance.now();
                send('first', 'leave');
                send('second', 'enter');
                send('second', 'leave');
                element('remove').click();
                await new Promise(requestAnimationFrame);
                return {hot: element('hot').textContent, turns: Number(element('count').textContent) - before, ms: performance.now() - start};
              });
              expect(await page.getByTestId('second').count()).toBe(0);
              readings.push([rows, seeded, reading.hot, reading.turns]);
              console.log(JSON.stringify({mode, rows, seeded, ...reading}));
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
      expect(readings).toEqual([8, 64].flatMap(rows => [[rows, false, '', 1], [rows, true, 'first', 0]]));
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} ships only reachable hover transaction helpers`, async () => {
    const browser = await suiteBrowser();
    const selections = [];
    try {
      for (const rows of [8, 64]) {
        const sample = join(publication, `hover-${mode}-${rows}`);
        const routed = join(publication, `hover-cold-${mode}-${rows}`);
        for (const [kind, site] of [['hover-only', sample], ['cold', routed]]) {
          const html = await Bun.file(join(site, 'index.html')).text();
          const brotli = brotliCompressSync(html, {
            params: {[constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 22},
          }).length;
          const delivery = ['function carry(', 'function decodeReply(', 'function schedule('].filter(text => html.includes(text));
          const retirement = ['function retireEvents(', 'node._retired'].filter(text => html.includes(text));
          console.log(JSON.stringify({mode, rows, kind, raw: Buffer.byteLength(html), brotli, delivery, retirement}));
          selections.push([rows, kind, delivery.length, retirement.length]);
        }
        const site = serve(routed);
        const page = await browser.newPage();
        try {
          await page.goto(site.url.href);
          expect(await page.getByTestId('retained').count()).toBe(rows);
          await page.getByTestId('first').click();
          expect(await page.getByTestId('pressed').textContent()).toBe('true');
          await page.getByTestId('link').click();
          await page.getByTestId('second').hover();
          await page.waitForFunction(() => document.querySelector('[data-testid=hot]').textContent === 'second');
        } finally {
          await page.context().close();
          site.stop(true);
        }
      }
      expect(selections).toEqual([8, 64].flatMap(rows => [
        [rows, 'hover-only', 0, 2], [rows, 'cold', 0, mode === 'release' ? 0 : 2],
      ]));
    } finally {
      await browser.close();
    }
  }, 15_000);
}
