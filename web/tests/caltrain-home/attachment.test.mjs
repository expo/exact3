import { expect, test } from 'bun:test';
import { join } from 'node:path';
import { suiteBrowser } from '../../../tools/browser/launch.mjs';
import { interceptPublication, serve } from './support.mjs';

const publication = process.env.EXACT_CALTRAIN_SITE;

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} retires the picker handlers and keeps document metadata`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      for (const seeded of [false, true]) {
        const page = await browser.newPage();
        try {
          if (seeded) await interceptPublication(page, site.url.href,
            'node._retired=true;', '', ['c._retired=true;', '']);
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          await page.goto(site.url.href);
          const description = page.locator('meta[name="description"]');
          const meta = await description.getAttribute('content');
          expect(meta).toContain('The next Caltrain departures');
          await page.getByTestId('change-station').click();
          const input = await page.getByTestId('station-search').elementHandle();
          expect(input).not.toBeNull();
          await page.getByTestId('station-paloalto').first().click();
          expect(await input.evaluate(node => node.isConnected)).toBe(false);
          await input.evaluate(node => {
            document.body.append(node);
            node.dispatchEvent(new KeyboardEvent('keydown', {key: 'Z'}));
            node.remove();
          });
          await page.getByTestId('change-station').click();
          await page.getByTestId('station-search').focus();
          expect(await page.getByTestId('search-hint').textContent()).toBe(
            seeded ? 'searching · last key Z' : 'searching · last key ');
          expect(await description.getAttribute('content')).toBe(meta);
          expect(errors).toEqual([]);
        } finally {
          await page.context().close();
        }
      }
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} retires only removed event owners`, async () => {
    const browser = await suiteBrowser();
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `attachment-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage();
            try {
              const anchor = 'for(const child of node.children??node._slots.values())retireEvents(child);';
              await interceptPublication(page, site.url.href, anchor,
                'globalThis.retireVisits=(globalThis.retireVisits??0)+1;' + anchor + (seeded ? anchor : ''));
              const errors = [];
              page.on('pageerror', error => errors.push(error.message));
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              expect(await page.getByTestId('literal').textContent()).toBe('/*control.after-patch*/');
              await page.mouse.move(700, 600);
              const before = await page.evaluate(() => globalThis.retireVisits ?? 0);
              await page.getByTestId('refuse').click();
              expect(await page.evaluate(() => globalThis.retireVisits ?? 0)).toBe(before);
              await page.getByTestId('key').press('K');
              expect(await page.getByTestId('last').textContent()).toBe('K');

              const {removed, work, ms} = await page.evaluate(async () => {
                const target = id => document.querySelector(`[data-testid="${id}"]`);
                const subtree = target('retiring');
                const removed = 1 + subtree.querySelectorAll('*').length;
                const before = globalThis.retireVisits ?? 0;
                const started = performance.now();
                target('hover').dispatchEvent(new PointerEvent('pointerenter', {pointerType: 'mouse'}));
                target('retire').click();
                const ms = performance.now() - started;
                await new Promise(requestAnimationFrame);
                return {removed, work: globalThis.retireVisits - before, ms};
              });
              expect(removed).toBeGreaterThan(1);
              expect(await page.getByTestId('retiring').count()).toBe(0);
              expect(await page.getByTestId('hovered').textContent()).toBe('false');
              expect(await page.getByTestId('last').textContent()).toBe('K');
              expect(work <= removed).toBe(!seeded);
              expect(errors).toEqual([]);
              console.log(JSON.stringify({mode, rows, removed, work, ms, seeded}));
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
  test.skipIf(!publication)(`${mode} publishes an authored title resembling the viewport hook and updates the head`, async () => {
    const site = serve(join(publication, `metadata-${mode}`));
    const browser = await suiteBrowser();
    try {
      for (const seeded of [false, true]) {
        const page = await browser.newPage({viewport: {width: 840, height: 700}});
        if (seeded) await interceptPublication(page, site.url.href, 'if(parent===r)documentHead();', '');
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await page.goto(site.url.href);
        const description = page.locator('meta[name="description"]');
        expect(await description.getAttribute('content')).toBe('Outer description');
        const change = page.getByTestId('change');
        expect(await change.textContent()).toBe('840');
        await change.click();
        expect(await description.getAttribute('content')).toBe(seeded ? 'Outer description' : 'Changed description');
        expect(await page.title()).toBe(seeded ? 'Home & room' : 'Changed');
        expect(errors).toEqual([]);
      }
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} rejects delivery to retired inputs`, async () => {
    const browser = await suiteBrowser();
    try {
      const failures = [];
      for (const rows of [8, 64]) {
        for (const hover of [false, true]) {
          const site = serve(join(publication, `${hover ? 'retired' : 'contained'}-input-${mode}-${rows}`));
          const page = await browser.newPage();
          try {
            if (hover) await interceptPublication(page, site.url.href, 'if(row.text!==undefined){',
              "if(row.attrs['data-testid']==='text-root'&&self.swapChildren)row.text='Replaced';if(row.text!==undefined){");
            await page.goto(site.url.href);
            expect(await page.getByTestId('retained').count()).toBe(rows);
            const input = await page.getByTestId('input').elementHandle();
            const nested = await page.getByTestId('text-input').elementHandle();
            await page.evaluate(() => { self.swapChildren = true; });
            await page.getByTestId('remove').click();
            const text = await page.getByTestId('text-root').textContent();
            if (hover && text !== 'Replaced') failures.push({rows, hover, text});
            expect(await input.evaluate(n => n.isConnected)).toBe(false);
            const detached = await nested.evaluate(n => !n.isConnected);
            if (hover && !detached) failures.push({rows, hover, target: 'text remains mounted'});
            for (const target of detached ? [input, nested] : [input]) {
              await target.evaluate((node, hover) => {
                if (hover) document.querySelector('main').append(node);
                node.value = 'Undelivered';
                node.dispatchEvent(new InputEvent('input', {data: 'Undelivered'}));
                node.dispatchEvent(new CompositionEvent('compositionend', {data: 'Undelivered'}));
                node.remove();
              }, hover);
              const query = await page.getByTestId('query').textContent();
              if (query !== '') failures.push({rows, hover, target: target === input ? 'key' : 'text', query});
            }
          } finally {
            await page.context().close();
            site.stop(true);
          }
        }
      }
      expect(failures).toEqual([]);
    } finally {
      await browser.close();
    }
  }, 15_000);

  test.skipIf(!publication)(`${mode} clears focused search state on browser Back`, async () => {
    const site = serve(join(publication, mode));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage();
      await page.goto(site.url.href);
      await page.getByTestId('change-station').click();
      await page.getByTestId('station-search').focus();
      expect(await page.getByTestId('search-hint').textContent()).toContain('searching');
      await page.evaluate(() => history.back());
      await page.getByTestId('change-station').waitFor();
      await page.getByTestId('change-station').click();
      await page.getByTestId('station-search').waitFor();
      expect(await page.getByTestId('search-hint').count()).toBe(0);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} retains authored source-looking text through route activation`, async () => {
    const site = serve(join(publication, `continuation-text-${mode}-8`));
    const browser = await suiteBrowser();
    try {
      const page = await browser.newPage();
      const chunks = new Set(), errors = [];
      page.on('pageerror', error => errors.push(error.message));
      page.on('request', request => {
        if (new URL(request.url()).pathname.startsWith('/regions/')) chunks.add(request.url());
      });
      await page.goto(site.url.href);
      const literal = 'routeInput(destination,owner); document.currentScript.remove(); adopt(r,view());turn(()=>{});';
      expect(await page.getByTestId('literal').textContent()).toBe(literal);
      await page.getByTestId('dark').click();
      await page.getByTestId('link').click();
      await page.getByTestId('detail').waitFor();
      expect(chunks.size).toBe(mode === 'release' ? 3 : 0);
      expect(await page.getByTestId('literal').textContent()).toBe(literal);
      expect(await page.locator('html').evaluate(node => node.style.colorScheme)).toBe('dark');
      expect(errors).toEqual([]);
    } finally {
      await browser.close();
      site.stop(true);
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} drops retired focus and hover callbacks from a departed visit`, async () => {
    const browser = await suiteBrowser();
    const observed = [];
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `retired-visit-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            for (const seat of ['blur', 'hover']) {
              const page = await browser.newPage();
              try {
                if (seeded) await interceptPublication(page, site.url.href,
                  'return()=>routeTop()[0]===visit;', 'return()=>true;');
                await page.goto(site.url.href);
                expect(await page.getByTestId('retained').count()).toBe(rows);
                await page.getByTestId('middle').click();
                await page.getByTestId('detail').click();
                const target = page.getByTestId(seat);
                if (seat === 'blur') {
                  await target.focus();
                  expect(await target.evaluate(node => node === document.activeElement)).toBe(true);
                } else {
                  await target.hover();
                  await page.waitForFunction(() => document.querySelector('[data-testid=entered]').textContent === 'true');
                }
                const started = performance.now();
                await page.evaluate(() => history.back());
                await target.waitFor({state: 'detached'});
                await page.evaluate(() => new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve))));
                const path = new URL(page.url()).pathname;
                const view = await page.getByTestId('route').textContent();
                observed.push([rows, seeded, seat, path, view]);
                console.log(JSON.stringify({mode, rows, seeded, seat, path, view, ms: performance.now() - started}));
              } finally {
                await page.context().close();
              }
            }
          }
        } finally {
          site.stop(true);
        }
      }
      expect(observed).toEqual([8, 64].flatMap(rows => [false, true].flatMap(seeded =>
        ['blur', 'hover'].map(seat => [rows, seeded, seat, seeded ? '/' : '/middle', seeded ? 'home' : 'middle']))));
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} rejects presses on reinserted retired shape rows`, async () => {
    const browser = await suiteBrowser();
    const readings = [];
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `retired-shape-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage();
            try {
              if (seeded) await interceptPublication(page, site.url.href,
                'r.contains(node)&&!node._retired&&node._press?', 'r.contains(node)&&node._press?');
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              const target = await page.getByTestId('shaped-second').elementHandle();
              expect(await target.evaluate(node => node._row.press.name)).toBe('shapeDoor');
              await page.getByTestId('shaped-second').click();
              expect(await page.getByTestId('count').textContent()).toBe('B');
              await page.getByTestId('remove').click();
              const {retired, ms} = await target.evaluate(node => {
                const start = performance.now();
                const retired = node._retired && !node.isConnected;
                document.querySelector('main').append(node);
                node.click();
                node.remove();
                return {retired, ms: performance.now() - start};
              });
              expect(retired).toBe(true);
              const count = await page.getByTestId('count').textContent();
              readings.push([rows, seeded, count]);
              console.log(JSON.stringify({mode, rows, seeded, count, ms}));
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
      expect(readings).toEqual([8, 64].flatMap(rows => [[rows, false, 'B'], [rows, true, 'BB']]));
    } finally {
      await browser.close();
    }
  }, 15_000);
}

for (const mode of ['release', 'development']) {
  test.skipIf(!publication)(`${mode} leaves authored instance-key text intact through activation`, async () => {
    const browser = await suiteBrowser();
    const results = [], text = '})([v,...items]))', changed = '})([v,...items],k))';
    try {
      for (const rows of [8, 64]) {
        const site = serve(join(publication, `instance-key-text-${mode}-${rows}`));
        try {
          for (const seeded of [false, true]) {
            const page = await browser.newPage();
            try {
              if (seeded) await interceptPublication(page, site.url.href,
                `write(0,"${text}");`, `write(0,"${changed}");`);
              await page.goto(site.url.href);
              expect(await page.getByTestId('retained').count()).toBe(rows);
              expect(await page.getByTestId('written').textContent()).toBe('Before');
              const literal = await page.getByTestId('literal').textContent();
              const retained = await page.getByTestId('retained').first().elementHandle();
              await page.getByTestId('write').click();
              const written = await page.getByTestId('written').textContent();
              results.push([rows, seeded, literal, written]);
              expect(await retained.evaluate(node => node === document.querySelector('[data-testid=retained]'))).toBe(true);
            } finally {
              await page.context().close();
            }
          }
        } finally {
          site.stop(true);
        }
      }
      expect(results).toEqual([8, 64].flatMap(rows => [[rows, false, text, text], [rows, true, text, changed]]));
    } finally {
      await browser.close();
    }
  }, 15_000);
}
