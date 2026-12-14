import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;
const color = page => page.getByTestId('caltrain-main').evaluate(root => getComputedStyle(root).backgroundColor);

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} applies Home's option-valued root color`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const cold = await browser.newPage({javaScriptEnabled: false, colorScheme: 'light'});
      await cold.goto(site.url.href);
      expect(await color(cold)).toBe('rgb(5, 8, 26)');
      const page = await browser.newPage({colorScheme: 'light'});
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      await page.goto(site.url.href);
      expect(await color(page)).toBe(await color(cold));
      const scroll = await page.getByTestId('sky').elementHandle();
      await page.getByTestId('sky-toggle').click();
      expect(await color(page)).not.toBe('rgb(5, 8, 26)');
      expect(await scroll.evaluate(el => el.isConnected && el.dataset.testid)).toBe('plain-scroll');
      await page.getByTestId('sky-toggle').click();
      expect(await color(page)).toBe('rgb(5, 8, 26)');
      expect(await scroll.evaluate(el => el.isConnected && el.dataset.testid)).toBe('sky');
      expect(errors).toEqual([]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

function measureRootWrites(seed) {
  const set = Element.prototype.setAttribute;
  globalThis.rootWrites = 0;
  Element.prototype.setAttribute = function (name, value) {
    if (name !== 'style' || this.dataset.testid !== 'root-color') return set.call(this, name, value);
    globalThis.rootWrites++;
    if (seed === 'drop') return;
    set.call(this, name, value);
    if (seed === 'duplicate') {
      globalThis.rootWrites++;
      set.call(this, name, value);
    }
  };
  globalThis.pressRoot = id => {
    const before = globalThis.rootWrites, started = performance.now();
    document.querySelector(`[data-testid="${id}"]`).click();
    return {writes: globalThis.rootWrites - before, ms: performance.now() - started};
  };
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} root styles agree with cold publications and bound writes`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const rows of [8, 64]) {
        const live = serve(join(publication, `style-${mode}-${rows}`));
        const plain = serve(join(publication, `style-plain-${mode}-${rows}`));
        const read = page => page.getByTestId('root-color').evaluate(root => getComputedStyle(root).backgroundColor);
        try {
          const cold = await browser.newPage({javaScriptEnabled: false});
          await cold.goto(plain.url.href);
          const expected = await read(cold);
          expect(expected).not.toBe('rgb(5, 8, 26)');
          await cold.context().close();
          for (const seed of ['', 'drop', 'duplicate']) {
            const page = await browser.newPage();
            try {
              const errors = [];
              page.on('pageerror', error => errors.push(error.message));
              await page.addInitScript(measureRootWrites, seed);
              await page.goto(live.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              expect(await read(page)).toBe('rgb(5, 8, 26)');
              const unchanged = await page.evaluate(() => globalThis.pressRoot('tick'));
              expect(unchanged.writes).toBe(0);
              const switched = await page.evaluate(() => globalThis.pressRoot('toggle'));
              expect(switched.writes).toBe(seed === 'duplicate' ? 2 : 1);
              expect(await read(page)).toBe(seed === 'drop' ? 'rgb(5, 8, 26)' : expected);
              const back = await page.evaluate(() => globalThis.pressRoot('toggle'));
              expect(back.writes).toBe(seed === 'drop' ? 0 : switched.writes);
              expect(await read(page)).toBe('rgb(5, 8, 26)');
              expect(errors).toEqual([]);
              console.log(JSON.stringify({mode, rows, seed, unchanged, switched, back}));
            } finally {
              await page.context().close();
            }
          }
        } finally {
          live.stop(true);
          plain.stop(true);
        }
      }
    } finally {
      await browser.close();
    }
  }, 15_000);
}
