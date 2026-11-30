import { expect } from 'bun:test';
import { fixtureReady } from './browser.mjs';

export async function coveredRequestDraft(mode, evaluate, send, holdChunk, { during, measureDraft }) {
  const click = id => evaluate(`click('${id}')`);
  async function arrived(id) {
    const path = '/' + id;
    await fixtureReady({ evaluate }, path, `errors.length > 0 ||
      (location.pathname === '${path}' && get('route')?.textContent === '${id}')`);
    expect(await evaluate('errors')).toEqual([]);
  }
  async function go(id) {
    await click(id);
    await arrived(id);
  }
  async function type(text) {
    await evaluate("get('draft').focus();get('draft').select()");
    await send('Input.insertText', { text });
    await fixtureReady({ evaluate }, 'draft action', `get('edited').textContent === '${text}'`);
    return readDraft();
  }
  const readDraft = () => evaluate("[get('draft').value,get('edited').textContent,globalThis.draftWrites??null]");

  await click('increment');
  expect(await evaluate("get('count').textContent")).toBe('1');
  await go('home');
  if (mode === 'release') {
    expect(await evaluate("performance.getEntriesByType('resource').filter(entry=>new URL(entry.name).pathname.startsWith('/regions/')).length"))
      .toBeGreaterThanOrEqual(2);
  }
  if (!during) {
    await go('detail');
    expect(await evaluate("get('detail-row').textContent")).toBe('Detail row');
  }
  await go('away');
  if (!during) expect(await evaluate("!!get('detail-row')?.closest('[inert]')")).toBe(true);
  const first = await type('k');
  await click('toggle');
  let latest = first;
  if (during && mode === 'release') {
    const held = holdChunk();
    await click('detail');
    await held.requested.promise;
    expect(await evaluate("[location.pathname,get('route').textContent]")).toEqual(['/away','away']);
    latest = await type('m');
    held.reply.resolve();
    await arrived('detail');
  } else {
    if (during) latest = await type('m');
    await go('detail');
  }
  expect(await evaluate("[!!get('detail-row'),get('nested-row').textContent]"))
    .toEqual([false, 'Nested row']);
  await go('away');
  const settled = await readDraft();
  const expected = during ? ['m', 'm', measureDraft ? 2 : null] : ['k', 'k', null];
  if (settled[0] !== expected[0]) throw Error(`draft after the covered gate flip: expected ${expected[0]}, received ${JSON.stringify(settled)}`);
  expect({ first, latest, settled }).toEqual({
    first: ['k', 'k', measureDraft ? 1 : null],
    latest: expected,
    settled: expected,
  });
}
