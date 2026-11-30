import {expect} from 'bun:test';

const settled = page => page.evaluate(() => new Promise(resolve =>
  requestAnimationFrame(() => requestAnimationFrame(resolve))));
const press = (page, id) => page.evaluate(id => probe.press(id), id);

async function ready(page, url, id = 'reveal') {
  await page.goto(url);
  await page.waitForFunction(id => !!probe.by(id)?.onclick, id);
}

const hold = 'if(dialogBusy){dialogBusy.push(body);return;}';
const cache = 'if(cacheUndo){queueMicrotask(()=>turn(body));return;}';
const scope = 'routeSeen=scopeNew();';
const replay = 'if(due)for(const body of due)queueMicrotask(()=>turn(body));';

export function dialogStaging(addCase, todo) {
  const add = (name, fixture, run, seed) => {
    addCase('dialog staging ' + name, fixture, run);
    addCase('dialog staging ' + name + ' (seed)', fixture, run, undefined, seed);
  };

  add('discards preparation and restoration focus actions', 'dialog-cache', async (page, url, mode) => {
    await ready(page, url);
    await press(page, 'other');
    await page.waitForURL('**/other');

    const snapshot = () => page.evaluate(() => ({
      active: document.activeElement.dataset.testid,
      first: probe.by('first').open,
      second: probe.by('second').open,
      opened: probe.by('opened').textContent,
      restored: probe.by('restored').textContent,
    }));
    const panes = await page.getByTestId('pane').evaluateAll(panes =>
      panes.map(pane => [pane.textContent, pane.inert]));
    expect(panes).toEqual([['list', true], ['other', false]]);
    await page.evaluate(() => {
      const first = probe.by('first'), native = first.showModal;
      const child = probe.by('child'), opener = probe.by('opener');
      child.addEventListener('focus', () => probe.faults.push('child focused'));
      opener.focus();
      opener.addEventListener('focus', () => probe.faults.push('opener restored'));
      first.showModal = function () {
        first.showModal = native;
        native.call(this);
        throw new DOMException('Refuse after opening', 'InvalidStateError');
      };
    });
    const before = await snapshot();
    expect(before).toEqual({active: 'opener', first: false, second: false, opened: '0', restored: '1'});
    const verdict = await press(page, 'reveal');
    if (mode === 'development') expect(verdict).toBe('CommitRefused');
    await settled(page);
    const refused = await snapshot();
    const faults = await page.evaluate(() => [...probe.faults]);
    expect(faults).toEqual(['child focused', 'opener restored']);
    expect(await page.evaluate(() => probe.errors)).toEqual([]);

    // The same native opening can accept and deliver the focus action once.
    if (refused.second) await page.evaluate(() => probe.by('second').close());
    await press(page, 'reveal');
    await settled(page);
    const accepted = await snapshot();
    return {
      before: {refused: before, accepted: {active: 'second', first: true, second: true, opened: '1', restored: '1'}},
      after: {refused, accepted},
      detail: {before, refused, accepted, faults},
    };
  }, {from: hold + cache, to: cache + hold, failures: ['accepted', 'refused']});

  async function keyedScope(page, url, mode) {
    const trace = [], work = [];
    for (const rows of [8, 64]) {
      await ready(page, url);
      expect(await page.getByTestId('marker').textContent()).toBe('/*cache.entry*/ /*events.after-dialog*/');
      if (rows === 64) await press(page, 'expand');
      expect(await page.getByTestId('row').count()).toBe(rows);
      await press(page, 'row');
      const first = await page.getByTestId('row').first().textContent();
      expect(first).toBe('1');
      const start = await page.evaluate(() => ({
        turns: document.body.turnWork?.turns, ms: performance.now(),
      }));
      const verdict = await press(page, 'reveal');
      if (mode === 'development') expect(verdict).toBe('Accepted');
      await settled(page);
      const measured = await page.evaluate(start => ({
        turns: document.body.turnWork?.turns - start.turns,
        ms: performance.now() - start.ms,
      }), start);
      work.push({rows, ...measured, turns: mode === 'development' ? measured.turns : null});
      const focused = await page.getByTestId('focused').textContent();
      expect(focused).toBe('1');
      expect(await page.evaluate(() => document.activeElement.dataset.testid)).toBe('child');
      const kept = await page.getByTestId('row').first().textContent();
      await page.evaluate(() => probe.by('dialog').close());
      await press(page, 'row');
      await settled(page);
      trace.push([rows, kept, await page.getByTestId('row').first().textContent()]);
    }
    expect(await page.evaluate(() => probe.errors)).toEqual([]);
    return {
      before: {trace: [[8, '1', '2'], [64, '1', '2']]},
      after: {trace},
      extra: {work: mode === 'release' || work.every(row => row.turns === 3)},
      detail: {trace, work},
    };
  }
  add('keeps the live keyed scope', 'dialog-rows', keyedScope,
    {from: hold + scope, to: scope + hold, failures: ['trace']});
  addCase('dialog staging detects an extra turn', 'dialog-rows', keyedScope, ['development'], {
    from: replay, to: replay + 'if(due)queueMicrotask(()=>turn(()=>{}));', failures: ['work'],
  });

  add('delivers focus before retired blur', 'dialog-order', async (page, url, mode) => {
    await ready(page, url);
    const result = await page.evaluate(async () => {
      const child = probe.by('child');
      let native = '';
      child.addEventListener('focus', () => native += 'F');
      child.addEventListener('blur', () => native += 'B');
      const verdict = probe.press('reveal');
      await new Promise(resolve => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      return {verdict, native, log: probe.by('log').textContent,
        detached: !child.isConnected, open: probe.by('dialog').open};
    });
    if (mode === 'development') expect(result.verdict).toBe('Accepted');
    expect(result).toMatchObject({native: 'FB', detached: true, open: true});
    expect(await page.evaluate(() => probe.errors)).toEqual([]);
    return {before: {log: 'FB'}, after: {log: result.log}, detail: result};
  }, {from: replay + 'releaseBlur();', to: 'releaseBlur();' + replay, failures: ['log']});

  todo('a refused timer turn restores paint and the focused editor', 'dialog-clock', async (page, url, mode) => {
    await clock(page, url);
    await page.evaluate(() => { clockProbe.refusal = 'focus'; });
    const verdict = await press(page, 'reveal');
    if (mode === 'development') expect(verdict).toBe('Accepted');
    await settled(page);
    const focused = await page.getByTestId('focused').textContent();
    expect(await page.evaluate(() => clockProbe.attempts)).toEqual([
      [0, 30, '0', false], [0, 30, '1', true],
    ]);
    await ready(page, url);
    await page.evaluate(() => { clockProbe.refusal = 'outer'; });
    await page.getByTestId('editor').focus();
    await page.keyboard.insertText('typed draft');
    await page.evaluate(() => { probe.editor = probe.by('editor'); });
    const removed = await press(page, 'remove');
    if (mode === 'development') expect(removed).toBe('CommitRefused');
    await settled(page);
    const restored = await page.evaluate(() => ({
      same: probe.editor === probe.by('editor'),
      active: document.activeElement === probe.editor,
      value: probe.editor.value,
      open: probe.by('dialog').open,
    }));
    expect({focused, restored}).toEqual({
      focused: '0', restored: {same: true, active: true, value: 'typed draft', open: false},
    });
  });

  todo('a refused held focus action keeps the accepted opener timer', 'dialog-clock', async (page, url, mode) => {
    await clock(page, url);
    await page.evaluate(() => { clockProbe.refusal = 'focus'; });
    const verdict = await press(page, 'reveal');
    if (mode === 'development') expect(verdict).toBe('Accepted');
    await settled(page);
    expect(await page.evaluate(() => clockProbe.attempts)).toEqual([
      [0, 30, '0', false], [0, 30, '1', true],
    ]);
    await page.evaluate(() => clockProbe.advance(30));
    await settled(page);
    expect(await page.getByTestId('beats').textContent()).toBe('1');
  });
}

async function clock(page, url) {
  await page.addInitScript(() => {
    let now = 0, next = 0;
    const attempts = [], handles = new Map();
    globalThis.exactClock = {
      now: () => now,
      clear: handle => handles.delete(handle),
      set(callback, delay) {
        const focused = probe.by('focused').textContent;
        const rejects = clockProbe.refusal === 'outer' ||
          clockProbe.refusal === 'focus' && focused === '1';
        attempts.push([now, now + delay, focused, rejects]);
        if (rejects) throw Error('Timer arm refused');
        handles.set(++next, {at: now + delay, callback});
        return next;
      },
    };
    globalThis.clockProbe = {
      attempts,
      advance(time) {
        now = time;
        for (const [handle, timer] of [...handles]) if (timer.at <= now) {
          handles.delete(handle);
          timer.callback();
        }
      },
    };
  });
  await ready(page, url);
}
