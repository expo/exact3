import { expect, test } from 'bun:test';
import { rejectionMessage } from './differential.mjs';

async function firstMeasuredPaint(page, size) {
  const readWork = () => page.getByTestId('list').evaluate(list => list.windowRowWork ?? null);
  const before = await readWork();
  const started = performance.now();
  await page.evaluate(() => {
    const rail = document.querySelector('[data-k=window-rail]');
    window.firstMeasuredBand = new Promise(resolve => {
      const mounting = new MutationObserver(() => {
        const [first, second] = rail.children;
        if (!second) return;
        mounting.disconnect();
        const painted = new ResizeObserver(() => {
          painted.disconnect();
          const firstBox = first.getBoundingClientRect(), secondBox = second.getBoundingClientRect();
          resolve({ firstHeight: firstBox.height, distance: secondBox.top - firstBox.top });
        });
        painted.observe(second);
      });
      mounting.observe(rail, { childList: true });
    });
  });
  await page.getByTestId('fill-' + size).click();
  const { firstHeight, distance } = await page.evaluate(() => window.firstMeasuredBand);
  expect(firstHeight).toBe(131);
  expect(distance, 'adjacent rows in the first measured paint').toBe(firstHeight);
  if (before) {
    await page.evaluate(() => new Promise(resolve =>
      requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(resolve)))));
    const after = await readWork();
    const work = Object.fromEntries(Object.keys(before).map(key => [key, after[key] - before[key]]));
    console.info('WINDOW_FIRST_PAINT=' + JSON.stringify({ size, ...work, ms: performance.now() - started }));
    // One discovery per incoming row. Publication and measurements are bounded by
    // the initial band of at most seven slots, including its measured correction.
    expect(work.discovered, 'first-paint discoveries').toBe(size);
    expect(work.frames, 'first-paint reconciliation passes').toBeLessThanOrEqual(6);
    expect(work.positions, 'first-paint slot visits').toBeLessThanOrEqual(28);
    expect(work.measurements, 'first-paint measurements').toBeLessThanOrEqual(14);
    const steps = Math.ceil(Math.log2(size + 1));
    const prefixQueries = work.positions + 3 * work.measurements + 8 * work.frames + 8;
    expect(work.prefix, 'first-paint prefix steps').toBeLessThanOrEqual(prefixQueries * steps);
  }
}

export function registerFirstMeasuredPaint(withPage, seed, engine) {
  for (const port of ['document', 'element']) for (const mode of ['release', 'development']) {
    test(port + ' ' + mode + ' keeps adjacent rows apart in the first measured paint', async () => {
      for (const size of [24, 840]) {
        await withPage(port, mode, page => firstMeasuredPaint(page, size), '-tall');
      }
    });
  }

  test('deferring measured placement fails the first-paint check', async () => {
    seed('element', 'release', 'deferred-measurement',
      '&&state.rows===state.next)windowBand(node,state,undefined,true);', ')void 0;', '-tall');
    expect(await rejectionMessage(withPage('element', 'release', page => firstMeasuredPaint(page, 24), '-deferred-measurement')))
      .toMatch('adjacent rows in the first measured paint');
  });

  if (engine === 'webkit') test('rebuilding the band during resize delivery causes an undelivered notification', async () => {
    seed('document', 'development', 'resize-rebuild',
      'windowBand(node,state,undefined,true);', 'windowBand(node,state);', '-tall');
    expect(await rejectionMessage(withPage('document', 'development', page => firstMeasuredPaint(page, 24), '-resize-rebuild')))
      .toMatch('ResizeObserver loop completed with undelivered notifications');
  });

  test('replaying the measured reconciliation fails the first-paint work bound', async () => {
    const settle = 'if(state.resize(entries)&&state.rows===state.next)windowBand(node,state,undefined,true);';
    seed('element', 'development', 'replay-measurement', settle,
      'if(state.resize(entries)&&state.rows===state.next)for(let pass=0;pass<8;pass++)windowBand(node,state,undefined,true);', '-tall');
    expect(await rejectionMessage(withPage('element', 'development', page => firstMeasuredPaint(page, 24), '-replay-measurement')))
      .toMatch('first-paint reconciliation passes');
  });
}
