import { expect, test } from 'bun:test';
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

async function firstCoveredRequestEdits(mode, evaluate, send, holdChunk, { late = false, refuse = false } = {}) {
  const arrived = () => fixtureReady({ evaluate }, 'first covered arrival',
    `errors.length > 0 || (location.pathname === '/home' && !navigation.transition &&
      get('route')?.textContent === '${refuse ? 'start' : 'home'}')`);
  const read = () => evaluate(`[get('bound').value,get('accepted-bound').textContent,
    get('delayed').value,get('accepted-delayed').textContent,get('unbound').value,get('heard').textContent]`);
  await evaluate(`globalThis.sourceInputs=[];
    document.addEventListener('input', e=>sourceInputs.push([
      e.target.dataset.testid, e.isTrusted, location.pathname, !!navigation.transition,
    ]), true);
    click('revise');`);
  expect(await read()).toEqual(['a', 'a', 'b', 'b', '', '0']);
  if (refuse) await evaluate("click('reject')");
  let held;
  if (mode === 'release') {
    held = holdChunk();
    await evaluate("click('home')");
    await held.requested.promise;
    if (late) {
      held.reply.resolve();
      await arrived();
    }
  }
  const draft = refuse ? 'x' : 'a';
  for (const [id, text] of [['unbound', 'k'], ['bound', 'k'], ['delayed', draft]]) {
    await evaluate(`get('${id}').focus();get('${id}').select()`);
    await send('Input.insertText', { text });
  }
  const inputs = await evaluate('sourceInputs');
  if (mode === 'release' && inputs.some(([, , path, pending]) => path !== '/' || !pending)) {
    throw Error('Source controls must be typed while the first continuation is pending');
  }
  expect(inputs).toEqual(['unbound', 'bound', 'delayed'].map(id => [id, true, '/', mode === 'release']));
  expect(await evaluate("[get('route').textContent,document.activeElement===get('delayed'),get('delayed').defaultValue]"))
    .toEqual(['start', true, 'a']);
  expect(await read()).toEqual(['k', 'k', draft, 'b', 'k', '1']);
  if (held) held.reply.resolve();
  else await evaluate("click('home')");
  await arrived();
  expect(await evaluate('errors')).toEqual([]);
  const arrival = await read();
  const hold = await evaluate("get('delayed')._hold === true");
  await evaluate("get('delayed').blur()");
  return { arrived: arrival, hold, settled: await read() };
}


export function firstCoveredRequestChecks(page, holdChunk) {
  const firstHandoff = (mode, options) => page(mode, 0, (evaluate, send) =>
    firstCoveredRequestEdits(mode, evaluate, send, holdChunk, options), { fixture: 'member-request-first' });

  test('development settles all three source edits across the first route change', async () => {
    const { arrived, settled } = await firstHandoff('dev');
    expect(arrived).toEqual(['k', 'k', 'a', 'b', 'k', '1']);
    expect(settled).toEqual(['k', 'k', 'a', 'a', 'k', '1']);
  }, 30000);

  test('release types into all three source controls during the first continuation', async () => {
    const { arrived, settled } = await firstHandoff('release');
    expect(arrived.slice(0, 2)).toEqual(['k', 'k']);
    // Awaited: handing off must keep the pending change and deliver the input only once.
    expect(arrived.slice(2)).toEqual(['b', 'b', 'k', '2']);
    expect(settled.slice(2)).toEqual(['b', 'b', 'k', '2']);
  }, 30000);

  test('the first continuation check refuses typing after its response', async () => {
    await expect(firstHandoff('release', { late: true })).rejects.toThrow('Source controls must be typed while the first continuation is pending');
  }, 30000);

  test('development delivers the pending change after a refused destination turn', async () => {
    const { arrived, hold, settled } = await firstHandoff('dev', { refuse: true });
    expect(arrived).toEqual(['k', 'k', 'x', 'b', 'k', '1']);
    expect(hold).toBe(false);
    expect(settled).toEqual(['k', 'k', 'x', 'x', 'k', '1']);
  }, 30000);

  test('release records the leftover activation after a refused first destination', async () => {
    const { arrived, hold, settled } = await firstHandoff('release', { refuse: true });
    // Awaited: a refused destination must leave the source editor's hold and delivery count alone.
    expect(arrived).toEqual(['k', 'k', 'x', 'b', 'k', '2']);
    expect(hold).toBe(true);
    expect(settled).toEqual(['k', 'k', 'x', 'x', 'k', '2']);
  }, 30000);
}
