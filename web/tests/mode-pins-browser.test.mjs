import { afterAll, beforeAll, expect, test } from 'bun:test';
import { mkdirSync } from 'node:fs';
import { join } from 'node:path';
import { inBrowsers, modePublications } from './mode-pins/publications.mjs';
import { modeInkTests } from './mode-pins/ink.mjs';
import { windowModeTests, windowOrderTests, windowRepairTests, windowWriteBackTests } from './mode-pins/window-browser.mjs';

let sites, directory, server;
beforeAll(() => {
  sites = modePublications();
  ({ directory, server } = sites);
});
afterAll(() => sites?.close());

const publish = (...args) => sites.publish(...args);

test('the inherited colour crosses a scheme boundary before and after activation', async () => {
  await publish('scheme_boundary_publications');
  await inBrowsers(async (browser, name) => {
    const readings = [];
    for (const development of [false, true]) {
      for (const javaScriptEnabled of [false, true]) {
        const page = await browser.newPage({ javaScriptEnabled });
        try {
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          await page.goto(new URL(`scheme-${development}/`, server.url).href);
          const colors = await page.locator('[data-testid]').evaluateAll(nodes => nodes.map(n => getComputedStyle(n).color));
          readings.push({ development, javaScriptEnabled, colors, errors });
          if (development && javaScriptEnabled) {
            const seed = await page.locator('[data-testid=inherited]').evaluate(node => {
              const was = node.parentElement.style.removeProperty('color');
              return { was, color: getComputedStyle(node).color };
            });
            expect(seed.was).toContain('var(--exact-mode-c');
            expect(seed.color).toBe('rgb(17, 17, 17)');
            expect(() => expect(seed.color).toBe(colors[0])).toThrow();
          }
        } finally {
          await page.close();
        }
      }
    }
    console.log(name, JSON.stringify(readings));
    for (const row of readings) {
      expect(row.errors).toEqual([]);
      expect(row.colors).toEqual(['rgb(238, 238, 238)', 'rgb(238, 238, 238)']);
    }
    const expected = await Bun.file(join(directory, 'live-scheme.json')).json();
    for (const development of [false, true]) {
      const page = await browser.newPage();
      try {
        await page.goto(new URL(`live-scheme-${development}/`, server.url).href);
        for (const [step, want] of expected.entries()) {
          const colors = await page.evaluate(() => ['inherited', 'late', 'fixed'].map(id => {
            const node = document.querySelector('[data-testid="' + id + '"]');
            if (!node) return null;
            return '#' + getComputedStyle(node).color.match(/\d+/g).slice(0, 3).map(value => Number(value).toString(16).padStart(2, '0')).join('');
          }));
          console.log(name, 'live scheme', development, step, JSON.stringify(colors));
          expect(colors).toEqual(want);
          if (step < 2) await page.locator('[data-testid=flip]').click();
        }
      } finally {
        await page.close();
      }
    }
  });
}, 120000);

function assertWork(reading, writes, gap) {
  expect(reading).toMatchObject({ writes, gap, scans: 0, prepared: 0, serialized: 0, other: 0 });
}

function measureModeTurns({ boundaryId, measureId = boundaryId, commands, seeded, afterSeed = [] }) {
  const node = id => document.querySelector('[data-testid="' + id + '"]');
  const boundary = node(boundaryId), measured = node(measureId);
  const children = Object.getOwnPropertyDescriptor(Element.prototype, 'children');
  const set = Element.prototype.setAttribute;
  const store = Map.prototype.set, lookup = Map.prototype.get;
  const stringify = JSON.stringify;
  const retained = row => row?.attrs?.['data-testid']?.startsWith?.('retained-');
  let count;
  Object.defineProperty(Element.prototype, 'children', { ...children, get() {
    if (count && measured.contains(this)) count.scans++;
    return children.get.call(this);
  } });
  Element.prototype.setAttribute = function (key, value) {
    if (count && key === 'data-exact-mode') count.writes++;
    else if (count && measured.contains(this)) count.other++;
    return set.call(this, key, value);
  };
  Map.prototype.get = function (key) {
    const entry = lookup.call(this, key);
    if (count && retained(entry?.value)) count.prepared++;
    return entry;
  };
  Map.prototype.set = function (key, entry) {
    if (count && retained(entry?.value)) count.prepared++;
    return store.call(this, key, entry);
  };
  JSON.stringify = function (value, replacer, space) {
    if (!count || Array.isArray(replacer)) return stringify(value, replacer, space);
    return stringify(value, function (key, item) {
      if (retained(item)) count.serialized++;
      return replacer ? replacer.call(this, key, item) : item;
    }, space);
  };
  function turn(id, seed = false) {
    count = { writes: 0, scans: 0, prepared: 0, serialized: 0, other: 0 };
    const start = performance.now();
    if (seed) node(id).addEventListener('click', () => measured.children.length, { once: true });
    node(id).click();
    const { rowGap: gap, color } = getComputedStyle(boundary);
    const result = { ...count, gap, color, text: node('edited')?.textContent ?? null,
      revision: document.body.sessionHost?.frame().at.applied ?? null, ms: performance.now() - start };
    count = null;
    return result;
  }
  try {
    const readings = commands.map(id => turn(id));
    if (seeded) readings.push(turn(seeded, true));
    return readings.concat(afterSeed.map(id => turn(id)));
  } finally {
    Object.defineProperty(Element.prototype, 'children', children);
    Element.prototype.setAttribute = set;
    Map.prototype.set = store;
    Map.prototype.get = lookup;
    JSON.stringify = stringify;
  }
}

for (const [group, placements] of [
  ['document shapes', ['alone', 'ink', 'nested', 'keyed', 'scroller', 'routed']],
  ['wide parents', ['nested-wide', 'nested-wide-keyed', 'nested-wide-scroller', 'nested-wide-routed']],
  ['leaf subscriber', ['leaf']],
]) {
  test(`a pin turn writes only its changed boundaries at both retained sizes with ${group}`, async () => {
    await publish('changing_mode_count_fixtures_publish');
    await inBrowsers(async (browser, name) => {
      const failures = [];
      const context = await browser.newContext();
      const page = await context.newPage();
      const cold = await browser.newPage({ javaScriptEnabled: false });
      for (const placement of placements) {
        for (const size of [8, 512]) {
          for (const development of [false, true]) {
            const label = `${placement}-${size}-${development}`;
            const errors = [];
            const errorListener = error => errors.push(error.message);
            page.on('pageerror', errorListener);
            try {
              await page.goto(new URL(`/?fixture=${label}`, server.url).href, { timeout: 6000 });
              const wide = placement.startsWith('nested-wide');
              if (placement.endsWith('routed')) {
                await page.locator('[data-testid=show-other]').click({ timeout: 6000 });
                await page.locator('[data-testid=show-home]').click({ timeout: 6000 });
                expect(await page.evaluate(() => !!document.querySelector('[data-testid=other]')?.closest('[inert]'))).toBe(true);
              }
              const boundarySize = await page.evaluate(wide => {
                const node = document.querySelector(wide ? '[data-testid=outer]' : '[data-testid=boundary]');
                return wide ? node.querySelectorAll(':scope > [data-testid^=retained-]').length : 1 + node.querySelectorAll('*').length;
              }, wide);
              expect(boundarySize).toBe(size);
              if (placement === 'nested-wide-keyed') {
                expect(await page.evaluate(() => document.querySelector('[data-testid=retained-0]').textContent)).toBe('const child=mounted.get(key);');
              }
              const coldStates = size === 8 && ['nested', 'keyed', 'routed'].includes(placement);
              const readColor = p => p.evaluate(() => getComputedStyle(document.querySelector('[data-testid=boundary]')).color);
              const rebuilt = [];
              if (coldStates) for (const suffix of ['', '-on']) {
                await cold.goto(new URL(`/?fixture=${label}${suffix}`, server.url).href, { timeout: 6000 });
                rebuilt.push(await readColor(cold));
              }
              const before = await readColor(page);
              const measure = () => page.evaluate(measureModeTurns, {
                boundaryId: 'boundary', measureId: wide ? 'outer' : 'boundary',
                commands: ['flip', 'idle', 'flip'], seeded: 'flip', afterSeed: ['idle'],
              });
              const readings = await measure();
              console.log(name, label, JSON.stringify(readings));
              expect(errors).toEqual([]);
              const writes = placement.startsWith('nested') ? 2 : 1;
              assertWork(readings[0], writes, '8px');
              assertWork(readings[1], 0, '8px');
              if (placement === 'leaf') {
                expect(readings.slice(0, 3).map(row => row.text)).toEqual(['before', 'after', 'after']);
                if (development) {
                  expect(readings[1].revision).toBe(readings[0].revision + 1);
                  expect(readings[4].revision).toBe(readings[3].revision);
                }
              }
              assertWork(readings[2], writes, '4px');
              if (['ink', 'nested', 'keyed', 'scroller', 'routed'].includes(placement)) {
                const on = placement === 'nested' ? 'rgb(187, 204, 221)' : 'rgb(170, 187, 204)';
                const off = 'rgb(17, 34, 51)';
                const want = [off, on, on, off];
                expect([before, ...readings.slice(0, 3).map(row => row.color)]).toEqual(want);
                if (coldStates) expect(rebuilt).toEqual([off, on]);
                await page.evaluate(() => document.querySelector('[data-testid=boundary]').removeAttribute('data-exact-ink'));
                const seed = await readColor(page);
                expect(seed).toBe(placement === 'nested' ? 'rgb(170, 187, 204)' : off);
                expect(() => expect(seed).toBe(on)).toThrow();
                console.log(name, label, 'colour seed', JSON.stringify({ before, rebuilt, seed }));
              }
              expect(readings[3]).toMatchObject({ writes, scans: 1, gap: '8px' });
              expect(() => assertWork(readings[3], writes, '8px')).toThrow();
              if (placement === 'nested-wide' && size === 8) {
                const read = p => p.evaluate(() => {
                  const node = id => document.querySelector(`[data-testid="${id}"]`);
                  return {
                    tuples: ['outer', 'boundary'].map(id => node(id).dataset.exactMode),
                    gap: getComputedStyle(node('boundary')).rowGap,
                    state: node('limit').textContent,
                    revision: document.body.sessionHost?.frame().at.applied ?? null,
                  };
                });
                const before = await read(page);
                const cold = await browser.newPage({ javaScriptEnabled: false });
                try {
                  await cold.goto(new URL(`nested-wide-cold-${development}/`, server.url).href);
                  expect(await read(cold)).toEqual({ ...before, revision: null });
                } finally {
                  await cold.close();
                }
                await page.locator('[data-testid=reject]').click();
                expect(await read(page)).toEqual(before);
                if (development) expect(await page.evaluate(() => document.body.sessionHost.frame().verdict)).toBe('CommitRefused');
                await page.evaluate(() => {
                  sessionStorage.removeItem('wide-abort');
                  addEventListener('unload', () => {});
                  addEventListener('pagehide', event => {
                    const node = document.querySelector('[data-testid=boundary]');
                    document.querySelector('[data-testid=flip]').click();
                    sessionStorage.setItem('wide-abort', JSON.stringify({
                      tuple: node.dataset.exactMode,
                      revision: document.body.sessionHost?.frame().at.applied ?? null,
                      verdict: document.body.sessionHost?.frame().verdict,
                      persisted: event.persisted,
                    }));
                  }, { once: true });
                });
                await page.goto(new URL("away", server.url).href);
                const aborted = await page.evaluate(() => JSON.parse(sessionStorage.getItem('wide-abort')));
                expect(aborted).toMatchObject({ tuple: before.tuples[1], revision: before.revision, persisted: false });
                if (development) expect(aborted.verdict).toBe('OwnerGone');
                console.log(name, label, 'attached pins retain accepted tuples on refusal and retirement');
              }
              const mutations = placement === 'nested-wide'
                ? [['const child=mounted.get(key);', 'const child=Array.from(node.children).find(n=>n.dataset.k===key);']]
                : placement === 'leaf' && development ? [
                  ['if(clean&&old?.rows===rows)return old;', ''],
                  ['if(clean&&before?.row===row)return before;', ''],
                ] : [];
              if (mutations.length) {
                let html = await Bun.file(join(directory, label, 'index.html')).text();
                for (const [anchor, replacement] of mutations) {
                  expect(html.split(anchor)).toHaveLength(2);
                  html = html.replace(anchor, replacement);
                }
                const seedLabel = label + '-seed';
                mkdirSync(join(directory, seedLabel), { recursive: true });
                await Bun.write(join(directory, seedLabel, 'index.html'), html);
                await page.goto(new URL(`/?fixture=${seedLabel}`, server.url).href, { timeout: 6000 });
                const seeded = (await measure())[wide ? 0 : 1];
                if (wide) {
                  expect(seeded.scans).toBe(1);
                  expect(() => assertWork(seeded, 2, '8px')).toThrow();
                } else {
                  expect(seeded.serialized).toBe(size - 1);
                  expect(() => assertWork(seeded, 0, '8px')).toThrow();
                }
                console.log(name, label, 'work seed refused', JSON.stringify(seeded));
              }

            } catch (error) {
              failures.push(label + ': ' + error.stack);
            } finally {
              page.off('pageerror', errorListener);
            }
          }
        }
      }
      await cold.close();
      await context.close();
      expect(failures).toEqual([]);
    });
  }, 180000);
}

test('the mode fixture and its nested readers match the engine through cold and live turns', async () => {
  await publish('changing_modes_publish_engine_readings');
  await inBrowsers(async (browser, name) => {
    const page = await browser.newPage();
    const cold = await browser.newPage({ javaScriptEnabled: false });
    const values = async (page, expected, why) => page.evaluate(({ ids, why }) =>
      Object.fromEntries(ids.map(id => {
        const node = document.querySelector('[data-testid="' + id + '"]');
        const host = node?.closest('body').sessionHost;
        return [id, node ? { value: getComputedStyle(node).rowGap, selection: why ? host.styleTrace(id, 'row_gap')[0].selection : null } : null];
      })), { ids: Object.keys(expected), why });
    for (const fixture of ['full', 'nested']) {
      for (const development of [false, true]) {
        for (const initial of [false, true]) {
          const label = `${fixture}-${initial}`;
          const expected = await Bun.file(join(directory, label + '.json')).json();
          const why = development && fixture === 'full';
          const errors = [];
          const onError = error => errors.push(error.message);
          page.on('pageerror', onError);
          try {
            await page.goto(new URL(label + '-' + development + '/', server.url).href, { timeout: 6000 });
            for (const [step, rows] of expected.entries()) {
              const coldInitial = step === 1 ? !initial : initial;
              await cold.goto(new URL(`${fixture}-${coldInitial}-${development}/`, server.url).href, { timeout: 6000 });
              const want = Object.fromEntries(Object.entries(rows).map(([id, reading]) => [id, reading && { ...reading, selection: why ? reading.selection : null }]));
              const presentation = await values(page, rows, why);
              console.log(name, label, development, step, JSON.stringify(presentation));
              expect(presentation).toEqual(want);
              expect(await values(cold, rows, false)).toEqual(Object.fromEntries(Object.entries(want).map(([id, reading]) => [id, reading && { ...reading, selection: null }])));
              if (step < 2) await page.locator('[data-testid=flip]').click({ timeout: 6000 });
            }
            if (fixture === 'nested') expect(await page.locator('[data-testid=authored]').textContent({ timeout: 6000 })).toBe('const stamp=JSON.stringify(prepared);');
            if (why) {
              const accepted = expected[2].mode;
              await page.locator('[data-testid=mode]').evaluate((node, good) => {
                node.style.rowGap = good;
                node.dataset.exactMode = good === '4px' ? 'density=roomy' : 'density=compact';
              }, accepted.value);
              const seeded = (await values(page, expected[2], true)).mode;
              expect(seeded.value).toBe(accepted.value);
              expect(seeded.selection.winner).toBe(1 - accepted.selection.winner);
              expect(() => expect(seeded).toEqual(accepted)).toThrow();
            }
            expect(errors).toEqual([]);
          } finally {
            page.off('pageerror', onError);
          }
        }
      }
    }
    await page.close();
    await cold.close();
    for (const dev of [false, true]) {
      const page = await browser.newPage();
      try {
        await page.goto(new URL(`refused-${dev}/`, server.url).href, { timeout: 6000 });
        const refused = await page.evaluate(() => {
          const read = () => {
            const host = document.body.sessionHost;
            const boundary = document.querySelector('[data-testid=boundary]');
            return { tuple: boundary.dataset.exactMode, gap: getComputedStyle(boundary).rowGap, color: getComputedStyle(boundary).color, at: host?.frame().at.applied ?? null };
          };
          const before = read();
          document.querySelector('[data-testid=refuse]').click({ timeout: 6000 });
          const after = read();
          const verdict = document.body.sessionHost?.frame().verdict;
          addEventListener('unload', () => {});
          addEventListener('pagehide', event => {
            const before = read();
            document.querySelector('[data-testid=flip]').click({ timeout: 6000 });
            sessionStorage.setItem('aborted-pin', JSON.stringify({ before, after: read(), persisted: event.persisted, verdict: document.body.sessionHost?.frame().verdict }));
          }, { once: true });
          return { before, after, verdict };
        });
        expect(refused.before.gap).toBe('4px');
        expect(refused.before.color).toBe('rgb(17, 34, 51)');
        expect(refused.after).toEqual(refused.before);
        if (dev) expect(refused.verdict).toBe('CommitRefused');
        await page.locator('[data-testid=flip]').click({ timeout: 6000 });
        await page.goto(new URL('full-false-false/', server.url).href, { timeout: 6000 });
        const aborted = await page.evaluate(() => JSON.parse(sessionStorage.getItem('aborted-pin')));
        expect(aborted.persisted).toBe(false);
        expect(aborted.before.gap).toBe('8px');
        expect(aborted.before.color).toBe('rgb(170, 187, 204)');
        expect(aborted.after).toEqual(aborted.before);
        if (dev) expect(aborted.verdict).toBe('OwnerGone');
        console.log(name, dev, 'pin refusal and page retirement', JSON.stringify({ refused, aborted }));
      } finally {
        await page.close();
      }
    }
  });

  const { brotliCompressSync, constants } = await import('node:zlib');
  const score = source => [
    Buffer.byteLength(source),
    brotliCompressSync(source, { params: { [constants.BROTLI_PARAM_QUALITY]: 11, [constants.BROTLI_PARAM_LGWIN]: 22 } }).length,
  ];
  const scripts = html => Array.from(html.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/g), parts => parts[1]).join('');
  for (const dev of [false, true]) {
    const original = await Bun.file(join(directory, `full-false-${dev}`, 'index.html')).text();
    console.log('original fixture script', dev, JSON.stringify(score(scripts(original))));
    const read = dynamic => Bun.file(join(directory, `bytes-${dynamic}-${dev}`, 'index.html')).text();
    const literal = score(scripts(await read(false)));
    const dynamic = await read(true);
    const script = score(scripts(dynamic));
    const css = score(Array.from(dynamic.matchAll(/\[data-exact-mode[^{}]+\{--exact-mode-\d+:[^}]+\}/g), match => match[0]).join(''));
    console.log('mode bytes', JSON.stringify({ dev, literal, script, css, delta: script[1] - literal[1] }));
    expect(css[0]).toBeGreaterThan(0);
    if (!dev) expect(script[1] - literal[1]).toBeLessThanOrEqual(80);
  }
}, 120000);

test('a trap in a pin accepts the state and presents the outer tuple', async () => {
  await publish('trapping_pin_publications');
  await inBrowsers(async (browser, name) => {
    for (const id of ['range', 'division']) {
      const expected = await Bun.file(join(directory, `trap-${id}-initial.json`)).json();
      const fresh = await Bun.file(join(directory, `trap-${id}-cold.json`)).json();
      expect(fresh[0]).toEqual(expected[1]);
      for (const dev of [false, true]) {
        const page = await browser.newPage();
        const cold = await browser.newPage({ javaScriptEnabled: false });
        try {
          const errors = [];
          page.on('pageerror', e => errors.push(e.message));
          const read = page => page.evaluate(() => {
            const boundary = document.querySelector('[data-testid=boundary]');
            return { state: document.querySelector('[data-testid=state]').textContent,
              tuple: boundary.dataset.exactMode, gap: getComputedStyle(boundary).rowGap };
          });
          await page.goto(new URL(`trap-${id}-initial-${dev}/`, server.url).href);
          await cold.goto(new URL(`trap-${id}-cold-${dev}/`, server.url).href);
          expect(await read(cold)).toEqual(fresh[0]);
          const revision = () => page.evaluate(() => document.body.sessionHost?.frame().at.applied);
          const start = await revision();
          expect(await read(page)).toEqual(expected[0]);
          await page.locator('[data-testid=flip]').click();
          const after = await read(page);
          console.log(name, id, dev, JSON.stringify({ after, applied: await revision(), expected: expected[1] }));
          expect(after).toEqual(expected[1]);
          if (dev) expect(await revision()).toBe(start + 1);
          await page.locator('[data-testid=reset]').click();
          expect(await read(page)).toEqual(expected[2]);
          if (dev) expect(await revision()).toBe(start + 2);
          expect(errors).toEqual([]);
          if (id === 'range') {
            await page.route('**/trap-range-initial-*/', async route => {
              const response = await route.fetch();
              const html = await response.text();
              const anchor = 'catch{return "density=compact"}';
              expect(html.split(anchor)).toHaveLength(2);
              await route.fulfill({ response, body: html.replace(anchor, 'catch(error){throw error}') });
            }, { times: 1 });
            await page.reload();
            expect(await read(page)).toEqual(expected[0]);
            await page.locator('[data-testid=flip]').click();
            const seeded = await read(page);
            expect(seeded).toEqual(expected[0]);
            expect(() => expect(seeded).toEqual(expected[1])).toThrow();
            console.log(name, dev, 'trap seed refused: state and tuple rolled back');
          }
        } finally {
          await page.close();
          await cold.close();
        }
      }
    }
  });
}, 120000);

test('why uses the folded pin and the default tuple beside a changing pin', async () => {
  await publish('folded_pin_trace_publications');
  const expected = await Bun.file(join(directory, 'folded.json')).json();
  await inBrowsers(async (browser, name) => {
    for (const development of [false, true]) {
      const page = await browser.newPage();
      try {
        await page.goto(new URL(`folded-${development}/`, server.url).href);
        const read = () => page.evaluate(dev => Object.fromEntries(['folded', 'default', 'changing'].map(id => {
          const node = document.querySelector(`[data-testid="${id}"]`);
          const selection = dev ? document.body.sessionHost.styleTrace(id, 'row_gap')[0].selection : null;
          return [id, { value: getComputedStyle(node).rowGap, selection }];
        })), development);
        for (const [step, rows] of expected.entries()) {
          const wanted = Object.fromEntries(Object.entries(rows).map(([id, row]) => [
            id, { value: row.value, selection: development ? row.selection : null },
          ]));
          const observed = await read();
          console.log(name, development, step, 'mode winners', JSON.stringify(Object.values(observed).map(row => row.selection?.winner ?? null)));
          expect(observed).toEqual(wanted);
          if (step < 2) await page.locator('[data-testid=flip]').click();
        }
        if (development) {
          await page.route('**/folded-true/', async route => {
            const response = await route.fetch();
            const html = await response.text();
            const anchor = 'hostSites[node.dataset.site].tuple??';
            expect(html.split(anchor)).toHaveLength(2);
            await route.fulfill({ response, body: html.replace(anchor, '') });
          }, { times: 1 });
          await page.reload();
          const seeded = await read();
          for (const id of ['folded', 'default']) {
            expect(seeded[id].value).toBe(expected[0][id].value);
            expect(seeded[id].selection).toBeUndefined();
            expect(() => expect(seeded[id]).toEqual(expected[0][id])).toThrow();
          }
          expect(seeded.changing).toEqual(expected[0].changing);
          console.log(name, 'folded tuple seed refused: both static winners missing');
        }
      } finally {
        await page.close();
      }
    }
  });
}, 120000);

test('a changing token edit tells the truth about the painted value', async () => {
  await publish('changing_pin_token_edit_publications');
  const expected = await Bun.file(join(directory, 'edit.json')).json();
  await inBrowsers(async (browser, name) => {
    for (const development of [false, true]) {
      const page = await browser.newPage();
      try {
        const read = id => page.locator(`[data-testid="${id}"]`).evaluate(node => getComputedStyle(node).rowGap);
        await page.goto(new URL(`edit-fresh-${development}/`, server.url).href);
        expect(await read('boundary')).toBe(expected.gap);
        await page.goto(new URL(`edit-live-${development}/`, server.url).href);
        const revision = () => page.evaluate(() => document.body.sessionHost.frame().at.applied);
        const apply = table => page.evaluate(table => document.body.sessionHost.setTokens(table.styles, table.sites), table);
        expect(await read('boundary')).toBe('4px');
        if (development) {
          const before = await revision();
          if (expected.edit.kept) {
            await apply(expected.edit.kept);
            console.log(name, 'edit reported kept; browser paints', await read('boundary'), 'engine paints', expected.gap);
            expect(await read('boundary')).toBe(expected.gap);
          } else {
            expect(expected.edit.refused).toContain('space:');
            expect(expected.edit.refused).toContain('rebuild the page');
            expect(await revision()).toBe(before);
            expect(await read('boundary')).toBe('4px');
            console.log(name, expected.edit.refused, 'live 4px, rebuilt 6px');
            await apply(expected.seed);
            const seeded = await read('boundary');
            expect(seeded).toBe('4px');
            expect(() => expect(seeded).toBe(expected.gap)).toThrow();
            console.log(name, 'kept edit without mode CSS seed refused');
          }
          await apply(expected.spare);
          expect(await read('spare')).toBe('3px');
        }
        await page.locator('[data-testid=flip]').click();
        expect(await read('boundary')).toBe('8px');
      } finally {
        await page.close();
      }
    }
  });
}, 120000);

test('a host mode rule cannot supply the fragment token with the same ordinal', async () => {
  await publish('two_app_mode_publications');
  const expected = await Bun.file(join(directory, 'two-apps.json')).json();
  await inBrowsers(async (browser, name) => {
    for (const dev of [false, true]) {
      for (const javaScriptEnabled of [false, true]) {
        const page = await browser.newPage({ javaScriptEnabled });
        const label = `two-apps-${dev}`;
        try {
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          const read = id => page.locator(`[data-testid="${id}"]`).evaluate(node => getComputedStyle(node).rowGap);
          await page.goto(new URL(label + '/', server.url).href);
          for (let step = 0; step < (javaScriptEnabled ? 3 : 1); step++) {
            const host = await read('host'), guest = await read('guest');
            console.log(name, dev, javaScriptEnabled, step, JSON.stringify({ host, guest }));
            expect(host).toBe(expected.host[0].host.value);
            expect(guest).toBe(expected.guest[step].guest.value);
            if (javaScriptEnabled && step < 2) await page.locator('#guest-app [data-testid=flip]').click();
          }
          expect(errors).toEqual([]);
          if (javaScriptEnabled) {
            await page.route('**/' + label + '/', async route => {
              const response = await route.fetch();
              const html = await response.text();
              for (const value of ['4px', '8px']) expect(html.split('--exact-mode-guest-app--0:' + value)).toHaveLength(2);
              const patched = html.replaceAll('--exact-mode-guest-app--0', '--exact-mode-0');
              await route.fulfill({ response, body: patched });
            }, { times: 1 });
            await page.reload();
            const seeded = await read('guest');
            expect(seeded).toBe(expected.host[0].host.value);
            expect(() => expect(seeded).toBe(expected.guest[0].guest.value)).toThrow();
            console.log(name, dev, 'shared token name seed refused: guest paints host value');
          }
        } finally {
          await page.close();
        }
      }
    }
  });
}, 120000);

test('only the computed region arm selects mode delivery', async () => {
  await publish('mode_delivery_is_selected', false);
  await inBrowsers(async (browser, name) => {
    for (const kind of ['axes', 'literal', 'mixed']) {
      const expected = await Bun.file(join(directory, 'selection-' + kind + '.json')).json();
      for (const development of [false, true]) {
        const page = await browser.newPage();
        const cold = await browser.newPage({ javaScriptEnabled: false });
        try {
          const url = new URL(`selection-${kind}-${development}/`, server.url).href;
          const read = p => p.locator('[data-testid=choice]').evaluate(node => ({
            gap: getComputedStyle(node).rowGap, tuple: node.dataset.exactMode ?? null,
          }));
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          await cold.goto(url);
          await page.goto(url);
          expect(await read(page)).toEqual(await read(cold));
          for (const [step, row] of expected.entries()) {
            const actual = await read(page);
            expect(actual.gap).toBe(row.choice.value);
            expect(actual.tuple).toBe(kind === 'mixed' && step === 1 ? 'density=compact' : null);
            expect(await page.locator('[data-testid=state]').textContent()).toBe(step === 1 ? '1' : '0');
            if (step < 2) await page.getByTestId('flip').evaluate(node => node.click(), undefined, { timeout: 6000 });
          }
          if (development && kind === 'literal') {
            const wanted = expected[0].choice.selection;
            const trace = await page.evaluate(() => document.body.sessionHost.styleTrace('choice', 'row_gap')[0]);
            expect(trace.origin).toMatchObject({ kind: 'token', name: 'space' });
            expect(wanted.winner).toBe(1);
            // The development mode table is selected only by a changing pin.
            expect(trace.selection).toBeUndefined();
            expect(() => expect(trace.selection).toEqual(wanted)).toThrow();
            console.log(name, 'awaited: a folded pin reports its winning token declaration');
          }
          expect(errors).toEqual([]);
          console.log(name, development, kind, expected.map(row => row.choice.value).join(' '));
        } finally {
          await page.close();
          await cold.close();
        }
      }
    }
  });
}, 120000);

test('scheme boundaries preserve the pressable reset and the native cascade', async () => {
  await publish('pressable_boundary_publications');
  const expected = await Bun.file(join(directory, 'pressable.json')).json();
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      const url = new URL(`pressable-${dev}/`, server.url).href;
      const cold = await browser.newPage({ javaScriptEnabled: false });
      const page = await browser.newPage();
      try {
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        await cold.goto(url);
        await page.goto(url);
        await page.getByTestId('flip').click();
        expect(await page.getByRole('checkbox').isChecked()).toBe(true);
        for (const [id, engine] of expected) {
          const reading = node => '#' + getComputedStyle(node).color.match(/\d+/g).slice(0, 3)
            .map(value => Number(value).toString(16).padStart(2, '0')).join('');
          const before = await cold.getByTestId(id).evaluate(reading);
          const after = await page.getByTestId(id).evaluate(reading);
          // Native elements keep the browser cascade when the engine sets no local row.
          const want = ['literal', 'themed', 'disabled'].includes(id) ? engine : before;
          console.log(name, dev, id, JSON.stringify({ engine, before, after, want }));
          if (before !== want || after !== want) failures.push({ dev, id, before, after, want });
          if (id === 'literal') {
            await page.getByTestId(id).evaluate(node => node.style.color = 'var(--c,revert)');
            const seeded = await page.getByTestId(id).evaluate(reading);
            expect(seeded).not.toBe(want);
            expect(() => expect(seeded).toBe(want)).toThrow();
          }
        }
        expect(errors).toEqual([]);
      } finally {
        await page.close();
        await cold.close();
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('a covered pin mounts its child when the route is revealed', async () => {
  await publish('covered_pin_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      const page = await browser.newPage();
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      try {
        await page.setExtraHTTPHeaders({ 'x-mode-fixture': `covered-pin-${dev}` });
        await page.goto(server.url.href);
        const parent = page.getByTestId('parent'), child = page.getByTestId('child');
        const covered = await parent.evaluate(node => !!node.closest('[inert]'));
        const attached = await child.count();
        await page.getByTestId('flip').click({ timeout: 3000 });
        const state = await page.getByTestId('state').textContent();
        expect({ covered, attached: dev ? null : attached, state, errors }).toEqual({
          covered: true, attached: dev ? null : 0, state: 'roomy', errors: [],
        });
        const childMode = () => child.evaluate(node => [getComputedStyle(node).rowGap, node.dataset.exactMode]);
        const revealed = ['8px', 'density=roomy'];
        await page.getByTestId('other').click();
        expect(await childMode()).toEqual(revealed);
        expect(await parent.evaluate(node => !!node.closest('[inert]'))).toBe(false);
        expect(errors).toEqual([]);
        if (!dev) {
          await page.route('**/?covered-seed', async route => {
            const response = await route.fetch();
            const html = await response.text();
            const anchor = "if(child&&child.getAttribute('data-exact-mode')";
            expect(html.split(anchor)).toHaveLength(2);
            await route.fulfill({ response, body: html.replace(anchor, "if(child.getAttribute('data-exact-mode')") });
          }, { times: 1 });
          await page.goto(new URL('/?covered-seed', server.url).href);
          await page.getByTestId('flip').click({ timeout: 3000 });
          await page.getByTestId('other').click();
          const seeded = await childMode();
          expect(seeded).toEqual(['4px', 'density=compact']);
          expect(() => expect(seeded).toEqual(revealed)).toThrow();
        }
        console.log(name, dev, 'covered pin revealed');
      } catch (error) {
        failures.push({ dev, errors, error: String(error) });
      } finally {
        await page.close();
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('total comparisons preserve both reachable shadow shapes', async () => {
  await publish('total_pin_publications', false);
  await inBrowsers(async (browser, name) => {
    for (const comparison of ['equal', 'greater']) {
      for (const dev of [false, true]) {
        const page = await browser.newPage();
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        try {
          const url = new URL(`total-${comparison}-${dev}/`, server.url).href;
          await page.goto(url);
          const read = () => page.getByTestId('boundary').evaluate(node => {
            const style = getComputedStyle(node);
            return [node.dataset.exactMode, style.rowGap, style.boxShadow.match(/rgb\([^)]+\)/)?.[0]];
          });
          expect(await read()).toEqual(['density=cozy', '4px', 'rgb(34, 34, 34)']);
          await page.getByTestId('flip').click();
          expect(await page.getByTestId('state').textContent()).toBe('1');
          expect(await read()).toEqual(['density=roomy', '8px', 'rgb(17, 17, 17)']);
          expect(errors).toEqual([]);
          console.log(name, dev, comparison, 'total pin published and painted');
        } finally {
          await page.close();
        }
      }
    }
  });
}, 120000);

test('a fragment removes the loading placeholder and keeps the newest sheet', async () => {
  await publish('fragment_sheet_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      const page = await browser.newPage();
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      try {
        await page.goto(new URL(`initial-sheet-${dev}/`, server.url).href);
        const state = () => page.evaluate(() => {
          const mount = document.getElementById('guest-app');
          return {
            loading: mount.querySelectorAll('[data-testid=loading]').length,
            sheets: mount.querySelectorAll(':scope > style').length,
            gap: getComputedStyle(mount.querySelector('[data-testid=guest]')).rowGap,
          };
        });
        const first = await state();
        await page.getByTestId('flip').click();
        const changed = await state();
        const replacement = await Bun.file(join(directory, `rebuilt-sheet-${dev}`, 'index.html')).text();
        await page.evaluate(html => {
          const mount = document.getElementById('guest-app');
          const insert = document.createRange();
          insert.selectNodeContents(mount);
          mount.append(insert.createContextualFragment(html));
        }, replacement);
        const rebuilt = await state();
        await page.getByTestId('flip').click();
        const rebuiltChanged = await state();
        const expected = ['4px', '8px', '6px', '12px'].map(gap => ({ loading: 0, sheets: 1, gap }));
        expect({ frames: [first, changed, rebuilt, rebuiltChanged], errors }).toEqual({ frames: expected, errors: [] });
        await page.route(`**/initial-sheet-${dev}/`, async route => {
          const response = await route.fetch();
          const html = await response.text();
          const anchor = "Array.from(r.children).findLast(n=>n.matches('style[data-exact-mode-sheet]'))";
          expect(html.split(anchor)).toHaveLength(2);
          await route.fulfill({ response, body: html.replace(anchor, 'r.firstElementChild') });
        }, { times: 1 });
        await page.reload();
        const seeded = await state();
        expect(seeded).toEqual({ loading: 1, sheets: 0, gap: 'normal' });
        expect(() => expect(seeded).toEqual(expected[0])).toThrow();
        expect(errors).toEqual([]);
        console.log(name, dev, 'fragment placeholder removed and sheet replaced; positional seed refused');
      } catch (error) {
        failures.push({ dev, error: String(error), errors });
      } finally {
        await page.close();
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('sibling pins index the mounted children in one pass and skip an unrelated edit', async () => {
  await publish('sibling_pin_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const size of [8, 512]) {
      for (const dev of [false, true]) {
        const page = await browser.newPage();
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        try {
          await page.addInitScript(() => {
            const children = Object.getOwnPropertyDescriptor(Element.prototype, 'children');
            const attribute = Element.prototype.getAttribute;
            const work = window.pinWork = { scans: 0, children: 0, reads: 0 };
            Object.defineProperty(Element.prototype, 'children', { ...children, get() {
              const list = children.get.call(this);
              if (this.dataset.testid === 'outer') {
                work.scans++;
                work.children += list.length;
              }
              return list;
            } });
            Element.prototype.getAttribute = function(key) {
              if (key === 'data-exact-mode' && this.dataset.testid?.startsWith('pin-')) work.reads++;
              return attribute.call(this, key);
            };
          });
          const start = performance.now();
          await page.goto(new URL(`siblings-${size}-${dev}/`, server.url).href);
          const mountMs = performance.now() - start;
          const result = await page.evaluate(() => {
            const { pinWork: work } = window;
            const find = id => document.querySelector(`[data-testid="${id}"]`);
            const mount = { ...work }, start = performance.now();
            find('quiet').click();
            const quiet = { scans: work.scans - mount.scans, reads: work.reads - mount.reads, ms: performance.now() - start };
            const beforeEdit = work.reads;
            find('touch').click();
            const child = { reads: work.reads - beforeEdit, opacity: getComputedStyle(find('pin-0')).opacity };
            const parent = find('outer'), pins = Array.from(parent.querySelectorAll('[data-testid^=pin-]'));
            const first = pins.map(n => getComputedStyle(n).rowGap);
            find('flip').click();
            return { mount, quiet, child, opacity: getComputedStyle(parent).opacity,
              before: [...new Set(first)], after: [...new Set(pins.map(n => getComputedStyle(n).rowGap))], count: pins.length };
          });
          console.log(name, size, dev, JSON.stringify({ ...result, mountMs, errors }));
          const law = work => {
            expect(work.quiet).toMatchObject({ scans: 0, reads: 0 });
            expect(work.mount.scans).toBeLessThanOrEqual(2);
            expect(work.mount.children).toBeLessThanOrEqual(2 * size);
          };
          expect(result).toMatchObject({ opacity: '0.5', child: { opacity: '0.5', reads: 0 }, before: ['4px'], after: ['8px'], count: size });
          law(result);
          expect(errors).toEqual([]);
          await page.route(`**/siblings-${size}-${dev}/`, async route => {
            const response = await route.fetch();
            let html = await response.text();
            for (const [anchor, mutation] of [
              ['if(!remount&&pins===before?.pins)return;', ''],
              ['if(!remount&&tuple===before?.pins?.[i][1])continue;', ''],
              ['const child=mounted.get(key);', 'const child=Array.from(node.children).find(n=>n.dataset.k===key);'],
            ]) {
              expect(html.split(anchor)).toHaveLength(2);
              html = html.replace(anchor, mutation);
            }
            await route.fulfill({ response, body: html });
          }, { times: 1 });
          await page.reload();
          const seeded = await page.evaluate(() => {
            const mount = { ...window.pinWork };
            document.querySelector('[data-testid=quiet]').click();
            return { mount, quiet: { scans: window.pinWork.scans - mount.scans, reads: window.pinWork.reads - mount.reads } };
          });
          expect(seeded.mount.scans).toBe(size + 2);
          expect(seeded.quiet.reads).toBe(size);
          expect(() => law(seeded)).toThrow();
          expect(errors).toEqual([]);
        } catch (error) {
          failures.push({ size, dev, error: String(error), errors });
        } finally {
          await page.close();
        }
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('the emitter combines a fragment sheet with a viewport carrier', async () => {
  await publish('mode_sheet_and_viewport_use_the_same_patch_loop', false, ['--lib']);
  await inBrowsers(async (browser, name) => {
    for (const dev of [false, true]) {
      const page = await browser.newPage({ viewport: { width: 640, height: 400 } });
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      try {
        await page.goto(new URL(`mode-viewport-${dev}/`, server.url).href);
        const read = () => page.getByTestId('boundary').evaluate(node => getComputedStyle(node).rowGap);
        await page.getByTestId('width').filter({ hasText: /^640$/ }).waitFor({ timeout: 3000 });
        expect(await read()).toBe('4px');
        const count = () => page.locator('#guest-app').evaluate(node => node.turnWork?.domScans ?? null);
        const before = await count();
        if (dev) expect(before).toBeGreaterThan(0);
        else expect(before).toBeNull();
        await page.getByTestId('flip').click();
        expect(await read()).toBe('8px');
        if (dev) expect(await count()).toBeGreaterThan(before);
        expect(errors).toEqual([]);
        console.log(name, dev, 'viewport carrier and fragment sheet emitted together');
      } finally {
        await page.close();
      }
    }
  });
}, 120000);

test('editing a fragment token keeps mode properties local to its mount', async () => {
  await publish('fragment_token_edit_publications');
  const table = await Bun.file(join(directory, 'fragment-edit.json')).json();
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      const page = await browser.newPage(), cold = await browser.newPage({ javaScriptEnabled: false });
      const errors = [];
      page.on('pageerror', error => errors.push(error.message));
      try {
        const read = p => p.evaluate(() => ['boundary', 'spare'].map(id =>
          getComputedStyle(document.querySelector(`[data-testid="${id}"]`)).rowGap));
        await cold.goto(new URL(`fragment-edit-fresh-${dev}/`, server.url).href);
        expect(await read(cold)).toEqual(['4px', '3px']);
        await page.goto(new URL(`fragment-edit-live-${dev}/`, server.url).href);
        expect(await read(page)).toEqual(['4px', '2px']);
        const apply = table => page.locator('#guest-app').evaluate((mount, table) =>
          mount.sessionHost.setTokens(table.styles, table.sites), table);
        if (dev) {
          await apply(table);
          expect(await read(page)).toEqual(await read(cold));
        }
        await page.getByTestId('flip').click();
        expect(await read(page)).toEqual(['8px', dev ? '3px' : '2px']);
        if (dev) {
          const unqualified = structuredClone(table);
          const readers = Object.keys(unqualified.styles).filter(key => unqualified.styles[key].includes('var(--exact-mode-guest-app--0)'));
          expect(readers).toHaveLength(1);
          const site = readers[0];
          unqualified.styles[site] = unqualified.styles[site].replaceAll('var(--exact-mode-guest-app--0)', 'var(--exact-mode-0)');
          await apply(unqualified);
          const seeded = await read(page);
          expect(seeded).toEqual(['99px', '3px']);
          expect(() => expect(seeded).toEqual(['8px', '3px'])).toThrow();
        }
        expect(errors).toEqual([]);
        console.log(name, dev, 'fragment token edit retains the mounted gap');
      } catch (error) {
        failures.push({ dev, error: String(error), errors });
      } finally {
        await page.close();
        await cold.close();
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('a pin re-reads inherited ink through cold and live states', async () => {
  await publish('pinned_ink_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      for (const starting of ['off', 'on', 'literal']) {
        const want = await Bun.file(join(directory, `pin-ink-${starting}.json`)).json();
        const url = state => new URL(`pin-ink-${state}-${dev}/`, server.url).href;
        const cold = await browser.newPage({ javaScriptEnabled: false });
        const page = await browser.newPage();
        try {
          const errors = [];
          page.on('pageerror', error => errors.push(error.message));
          const read = on => on.evaluate(() => ['ink', 'literal-parent', 'own'].map(id =>
            '#' + getComputedStyle(document.querySelector(`[data-testid="${id}"]`)).color
              .match(/\d+/g).slice(0, 3).map(n => Number(n).toString(16).padStart(2, '0')).join('')));
          await page.goto(url(starting));
          expect(await page.getByTestId('own').textContent()).toBe('--exact-mode-c-1:initial;');
          for (const [step, expected] of want.entries()) {
            await cold.goto(url(step === 0 ? starting : starting === 'on' ? 'off' : 'on'));
            const before = await read(cold), after = await read(page);
            console.log(name, dev, starting, step, JSON.stringify({ expected, before, after }));
            if (JSON.stringify(before) !== JSON.stringify(expected) || JSON.stringify(after) !== JSON.stringify(expected)) {
              failures.push({ dev, starting, step, expected, before, after });
            }
            if (step === 0 && starting !== 'literal') await page.getByTestId('flip').click();
          }
          if (starting === 'off' && !failures.length) {
            await page.getByTestId('ink').evaluate(node => {
              node.style.removeProperty('color');
              node.removeAttribute('data-exact-ink');
            });
            const seeded = await read(page);
            expect(seeded[0]).toBe(want[0][0]);
            expect(() => expect(seeded).toEqual(want[1])).toThrow();
          }
          expect(errors).toEqual([]);
        } finally {
          await page.close();
          await cold.close();
        }
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('mounted fragments read only their own themed colour', async () => {
  await publish('fragment_ink_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    for (const dev of [false, true]) {
      const page = await browser.newPage();
      try {
        const errors = [];
        page.on('pageerror', error => errors.push(error.message));
        const files = await Promise.all(['a', 'b', 'b-off', 'b-large'].map(app =>
          Bun.file(join(directory, `fragment-ink-${app}-${dev}`, 'index.html')).text()));
        await page.goto(new URL(`fragment-ink-host-${dev}/`, server.url).href);
        const add = (root, html) => page.locator(root).evaluate((node, html) => { node.innerHTML = html; }, html);
        const activate = root => page.locator(`${root} > script`).evaluateAll(scripts => {
          if (!scripts.length) throw Error('Missing fragment activation');
          for (const old of scripts) {
            const script = document.createElement('script');
            for (const attr of old.attributes) script.setAttribute(attr.name, attr.value);
            script.textContent = old.textContent;
            old.replaceWith(script);
          }
        });
        const read = ids => page.evaluate(ids => ids.map(id =>
          '#' + getComputedStyle(document.querySelector(`[data-testid="${id}"]`)).color
            .match(/\d+/g).slice(0, 3).map(n => Number(n).toString(16).padStart(2, '0')).join('')), ids);
        const aIds = ['host-themed', 'a-bare', 'a-themed'];
        await add('#slice-a', files[0]);
        const aCold = await read(aIds);
        await activate('#slice-a');
        const aLive = await read(aIds);
        const ids = [...aIds, 'b-bare', 'b-themed', 'b-pin'];
        await add('#slice-b', files[1]);
        const bCold = await read(ids);
        await activate('#slice-b');
        const bLive = await read(ids);
        const wanted = ['#dddddd', '#232323', '#aabbcc', '#334455', '#ccddee', '#228844'];
        const measure = seeded => page.evaluate(measureModeTurns, {
          boundaryId: 'b-pin', commands: ['b-flip'], seeded: seeded ? 'b-flip' : null,
        });
        const size = () => page.getByTestId('b-pin').evaluate(node => 1 + node.querySelectorAll('*').length);
        expect(await size()).toBe(8);
        const [small] = await measure(false);
        assertWork(small, 1, '4px');
        const changed = await read(ids);
        const rows = { aCold, aLive, bCold, bLive, changed, errors };
        console.log(name, dev, 'fragment ink', JSON.stringify(rows));
        const expected = {
          aCold: wanted.slice(0, 3), aLive: wanted.slice(0, 3),
          bCold: wanted, bLive: wanted, changed: [...wanted.slice(0, 4), '#556677', '#556677'], errors: [],
        };
        try {
          expect(rows).toEqual(expected);
        } catch (error) {
          failures.push({ dev, message: error.message });
        }
        if (!failures.length) {
          await page.getByTestId('b-flip').click();
          const copyToken = (sheet, copy) => {
            const rules = [...sheet.sheet.cssRules[0].cssRules].filter(rule =>
              rule.style?.getPropertyValue('--exact-mode-slice-a--0'));
            for (const { style } of rules) {
              if (copy) style.setProperty('--exact-mode-slice-b--0', style.getPropertyValue('--exact-mode-slice-a--0'));
              else style.removeProperty('--exact-mode-slice-b--0');
            }
            return rules.length;
          };
          const outerSheet = page.locator('#slice-a > style');
          expect(await outerSheet.evaluate(copyToken, true)).toBe(2);
          const competing = await read(ids);
          expect(competing.at(-1)).toBe('#cc2244');
          expect(() => expect(competing).toEqual(expected.bLive)).toThrow();
          expect(await outerSheet.evaluate(copyToken, false)).toBe(2);

          await page.locator('#slice-b > style').evaluate(sheet => sheet.remove());
          const missing = await read(ids);
          expect(missing.at(-1)).toBe('#334455');
          expect(() => expect(missing).toEqual(expected.bLive)).toThrow();
          console.log(name, dev, 'fragment seeds', JSON.stringify({ competing, missing }));
          await add('#slice-b', files[2]);
          expect(await read(ids)).toEqual(expected.changed);
          await add('#slice-b', files[3]);
          expect(await read(ids)).toEqual(expected.bCold);
          await activate('#slice-b');
          expect(await read(ids)).toEqual(expected.bLive);
          expect(await size()).toBe(512);
          const [large, excess] = await measure(true);
          assertWork(large, 1, '4px');
          expect(large.color).toBe('rgb(85, 102, 119)');
          expect(excess).toMatchObject({ writes: 1, scans: 1, color: 'rgb(34, 136, 68)' });
          expect(() => assertWork(excess, 1, '4px')).toThrow();
          console.log(name, dev, 'fragment work', JSON.stringify({ small, large, excess }));

        }
      } finally {
        await page.close();
      }
    }
    expect(failures).toEqual([]);
  });
}, 120000);

test('scheme re-reads and host colours survive changing pins', async () => {
  await publish('pin_cascade_publications');
  await inBrowsers(async (browser, name) => {
    const failures = [];
    const cold = await browser.newPage({ javaScriptEnabled: false });
    const page = await browser.newPage();
    for (const kind of ['pin', 'vary', 'scheme']) for (const dev of [false, true]) {
      const errors = [];
      const onError = error => errors.push(error.message);
      page.on('pageerror', onError);
      try {
        await page.mouse.move(0, 0);
        const url = new URL(`cascade-${kind}-${dev}/`, server.url).href;
        const ids = ['bare', 'below', 'both', 'link', 'select', 'direct', 'under-pin', 'under-scheme'];
        const css = '#bare-owner{color:navy;--c:red} #pin:hover{color:red} #wrapper:hover{color:red!important} @media(min-width:1400px){#pin{color:red}}';
        const load = async (p, address) => {
          await p.goto(address, { timeout: 6000 });
          await p.evaluate(css => {
            const style = document.createElement('style');
            style.textContent = css;
            document.head.append(style);
          }, css);
        };
        await load(cold, url);
        await load(page, url);
        const read = p => p.evaluate(ids => ids.map(id =>
          getComputedStyle(document.querySelector(`[data-testid="${id}"]`)).color), ids);
        const dark = 'rgb(170, 187, 204)', light = 'rgb(17, 34, 51)', red = 'rgb(255, 0, 0)';
        const start = ['rgb(0, 0, 128)', dark, dark, dark, dark, light, light, dark];
        const before = await read(cold), live = await read(page);
        await page.getByTestId('flip').click({ timeout: 3000 });
        const flip = await read(page);
        await load(cold, new URL(`cascade-${kind}-${dev}-on/`, server.url).href);
        const rebuilt = await read(cold);
        expect(await page.getByRole('checkbox').isChecked()).toBe(true);
        await page.setViewportSize({width: 1500, height: 720});
        const media = (await read(page))[5];
        await page.setViewportSize({width: 1280, height: 720});
        await page.getByTestId('direct').hover({ timeout: 3000 });
        const direct = (await read(page))[5];
        await page.locator('#wrapper').hover({ timeout: 3000 });
        const hover = (await read(page)).slice(-2);
        const wrapper = await page.locator('#wrapper').evaluate(node => getComputedStyle(node).color);
        const rows = { before, live, flip, rebuilt, direct, media, wrapper, hover, errors };
        console.log(name, kind, dev, JSON.stringify(rows));
        const want = {
          before: start, live: start, flip: [start[0], light, light, light, light, light, light, dark],
          rebuilt: [start[0], light, light, light, light, light, light, dark],
          direct: red, media: red, wrapper: red, hover: [kind === 'vary' ? light : red, dark], errors: [],
        };
        for (const key of Object.keys(want)) {
          if (JSON.stringify(rows[key]) !== JSON.stringify(want[key])) {
            failures.push({kind, dev, key, actual: rows[key], expected: want[key]});
          }
        }
        if (kind === 'pin') {
          await page.getByTestId('flip').click({ timeout: 3000 });
          await page.getByTestId('below').evaluate(node => node.style.removeProperty('color'));
          const seed = (await read(page))[1];
          expect(seed).toBe(light);
          expect(() => expect(seed).toBe(want.live[1])).toThrow();
          console.log(name, dev, 'scheme reread seed', seed);
        }
        if (kind === 'scheme') {
          await page.getByTestId('bare').evaluate(node => node.style.color = 'var(--c,revert-layer)');
          const seed = (await read(page))[0];
          expect(seed).toBe(red);
          expect(() => expect(seed).toBe(want.live[0])).toThrow();
          console.log(name, dev, 'site property seed', seed);
        }
        if (kind === 'vary') {
          const pin = page.getByTestId('direct');
          await pin.hover({ timeout: 3000 });
          await pin.evaluate((node, color) => node.style.color = color, light);
          const seed = (await read(page))[5];
          expect(seed).toBe(light);
          expect(() => expect(seed).toBe(want.direct)).toThrow();
          console.log(name, dev, 'author cascade seed', seed);
        }
      } catch (error) {
        failures.push({kind, dev, message: error.message});
      } finally {
        page.off('pageerror', onError);
      }
    }
    await page.close();
    await cold.close();
    expect(failures).toEqual([]);
  });
}, 120000);

test('spacing pins and sibling labels use no colour carrier', async () => {
  await publish('pin_cascade_publications');
  await inBrowsers(async (browser, name) => {
    const page = await browser.newPage();
    const cold = await browser.newPage({ javaScriptEnabled: false });
    for (const kind of ['sibling', 'literal-sibling', 'no-boundary']) for (const dev of [false, true]) {
      const url = new URL(`cascade-${kind}-${dev}/`, server.url).href;
      const read = p => p.getByTestId('label').evaluate(node => ({
        color: getComputedStyle(node).color,
        carriers: [...node.style].filter(name => name.startsWith('--exact-mode-c')),
      }));
      const expected = { color: 'rgb(170, 85, 34)', carriers: [] };
      await cold.goto(url, { timeout: 6000 });
      await page.goto(url, { timeout: 6000 });
      const before = await read(cold), after = await read(page);
      await page.getByTestId('flip').click({ timeout: 6000 });
      const flip = await read(page);
      expect([before, after, flip]).toEqual([expected, expected, expected]);
      if (kind === 'sibling') {
        expect(await page.getByTestId('space').evaluate(node => getComputedStyle(node).rowGap)).toBe('8px');
        await page.getByTestId('label').evaluate(node => node.style.setProperty('--exact-mode-c-0', 'initial'));
        const seed = await read(page);
        expect(seed).toEqual({ ...expected, carriers: ['--exact-mode-c-0'] });
        expect(() => expect(seed).toEqual(expected)).toThrow();
      }
      console.log(name, kind, dev, JSON.stringify({ before, after, flip }));
    }
    await cold.close();
    await page.close();
  });
}, 120000);

modeInkTests({
  publish, inBrowsers,
  fixture: (...parts) => Bun.file(join(directory, ...parts)),
  address: path => new URL(path, server.url).href,
});
windowModeTests(publish, inBrowsers, () => ({ directory, server }));
windowRepairTests(publish, inBrowsers, () => ({ directory, server }));
windowOrderTests(publish, inBrowsers, () => ({ directory, server }));
windowWriteBackTests(publish, inBrowsers, () => ({ directory, server }));
