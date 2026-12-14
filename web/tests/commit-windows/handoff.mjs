import {expect} from 'bun:test';
import {countDoors} from '../route-loading/literal-browser.mjs';

async function ready(page, url, handoff = false) {
  if (handoff) await page.addInitScript(countDoors);
  await page.goto(url);
  await page.waitForFunction(wait => !!probe.by('advance')?.onclick && (!wait || self.doors > 0), handoff);
}

export function handoff(add, {draft, recover, rejectHistory, settled}) {
  const stamp = (history, scrollTop) => async (page, url, mode) => {
    await ready(page, url, mode === 'release');
    const before = await draft(page, scrollTop);
    // Refuse installation on the destination, after the outgoing record was captured.
    await page.evaluate(`(${rejectHistory})('updateCurrentEntry', options =>
      !!options.state?.router && location.pathname === '/detail')`);
    const result = await page.evaluate(history => navigation.navigate('/detail', {history}).finished.then(
      () => 'finished', error => error.name), history);
    expect(await page.evaluate(() => probe.faults)).toEqual(['DataCloneError']);
    if (mode === 'release') {
      expect(result).toBe('DataCloneError');
      await page.waitForFunction(key => navigation.currentEntry.key === key && location.pathname === '/',
        before.history[1]);
    }
    await settled(page);
    const after = await page.evaluate(() => probe.snapshot());
    if (mode === 'release' && history === 'push') {
      const [length, key, index] = before.history;
      expect(after.history.slice(0, 3)).toEqual([length + 1, key, index]);
      const entries = after.history[3];
      expect(entries).toHaveLength(2);
      expect(entries[0][0]).toBe(url);
      expect(entries[0][1].router.stack.at(-1)[2]).toBe('/');
      expect(entries[1]).toEqual([new URL('/detail', url).href, null]);
    }
    const recovery = await recover(page, before);
    return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {result, recovery}};
  };
  add('handoff refused source stamp', 'handoff', async (page, url) => {
    await ready(page, url, true);
    const before = await draft(page);
    await page.evaluate(`(${rejectHistory})('updateCurrentEntry', options => !!options.state?.router)`);
    const result = await page.evaluate(() => {
      const attempt = navigation.navigate('/detail');
      attempt.committed.catch(() => {});
      return attempt.finished.then(() => 'finished', error => error.name);
    });
    expect(result).toBe('AbortError');
    expect(await page.evaluate(() => probe.faults)).toEqual(['DataCloneError']);
    await settled(page);
    const after = await page.evaluate(() => probe.snapshot());
    const recovery = await recover(page, before);
    return {before, after, extra: {recovery: recovery.fromSavedCount}, detail: {result, recovery}};
  }, ['release']);
  add('handoff install stamp', 'handoff', stamp('push'));
  add('handoff replace stamp', 'handoff', stamp('replace'), ['release']);
  add('handoff literal replace stamp', 'handoff-literal', stamp('replace', 0), ['release']);

  add('handoff aborted fetch control', 'handoff', async (page, url) => {
    let begin, resume;
    const started = new Promise(resolve => begin = resolve);
    const held = new Promise(resolve => resume = resolve);
    await ready(page, url, true);
    await page.route('**/regions/*.js', async route => {
      begin();
      await held;
      try { await route.continue(); } catch (error) {
        if (!/closed|abort|handled/i.test(error.message)) throw error;
      }
    });
    try {
      const before = await draft(page);
      const destination = await page.evaluate(() => {
        navigation.addEventListener('navigate', event => {
          if (new URL(event.destination.url).pathname === '/detail') {
            event.signal.addEventListener('abort', () => { probe.aborted = true; }, {once: true});
          }
        }, {once: true});
        const {committed, finished} = navigation.navigate('/detail');
        probe.finished = finished.then(() => 'finished', error => error.name);
        return committed.then(entry => entry.key);
      });
      await started;

      // The browser commits the push before the handler loads the destination (LLP 1212 D4).
      const [length, source, index, entries] = before.history;
      expect(destination).not.toBe(source);
      const outgoing = await page.evaluate(() => navigation.entries()[navigation.currentEntry.index - 1].getState());
      expect(outgoing.router.stack.at(-1)[2]).toBe('/');
      expect(outgoing.focus.length).toBeGreaterThan(0);
      const captured = entries.map(([href, state], i) => [href, i === index ? outgoing : state]);
      const committed = {
        ...before, address: '/detail',
        history: [length + 1, destination, index + 1, [...captured, [new URL('/detail', url).href, null]]],
      };
      expect(await page.evaluate(() => probe.snapshot())).toEqual(committed);
      await page.evaluate(() => window.stop());
      expect(await page.evaluate(() => probe.finished)).toBe('AbortError');
      expect(await page.evaluate(() => probe.aborted)).toBe(true);
      const after = await page.evaluate(() => probe.snapshot());
      const recovery = await recover(page, before);
      return {before: committed, after, extra: {recovery: recovery.fromSavedCount}, detail: {recovery}};
    } finally { resume(); }
  }, ['release']);
}
