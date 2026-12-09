import { expect, test } from 'bun:test';
import { copyFileSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { resolve } from 'node:path';
import { createDocument } from './dom.js';
import { standIns } from '../web/tests/stand-ins.mjs';

// `mde` (pieces.js) on rows of a keyed `each` (mount.js), the runtime's own modules on the render DOM: the Markdown
// editor replaces a row's only element, a textarea, so the row's moves and its removal must reach the editor on the
// page; and the editor, its attribute observer and an install still waiting end with the row. The editor's module is
// a stand-in that replaces the textarea as markup-editor.js does, in both of its orders (installing, the swap and then
// `host.replace`; falling back to a native field, `host.replace` and then the swap), and counts what it makes and
// ends.
// With `editor` false the same lists hold plain elements, and the runtime must keep and write nothing for an editor:
// `writes` counts the row records stored in any WeakMap and the `$rows` properties on the page's nodes.
// `scale`: sizes to build once the steps are done, each with the row records kept while it is built: of the same list
// where there is no editor, and where there is, of a second list of plain elements, mounted afterwards by the same
// module instance.
// `adopt`: the page as a render left it, the rows adopted, `eager` or past the adoption's budget (`lazy`, the second
// row waiting for its slice until the next pass).
async function rows(edit = {}, editor = true, scale = [], adopt = null) {
  const dir = mkdtempSync(resolve(import.meta.dir, '../../target/mde-rows-test-'));
  const saved = { document: globalThis.document, raf: globalThis.requestAnimationFrame, exact: globalThis.exact, observer: globalThis.MutationObserver, location: globalThis.location };
  const doc = createDocument(), made = [], observers = { made: 0, disconnected: 0 }, writes = { rowRecords: 0, rowsProperties: 0 };
  const weakSet = WeakMap.prototype.set, now = performance.now;
  WeakMap.prototype.set = function (key, value) {
    if (value && typeof value === 'object' && 'k' in value && 'item' in value && 'index' in value) writes.rowRecords++;
    return weakSet.call(this, key, value);
  };
  globalThis.document = doc;
  globalThis.requestAnimationFrame = f => setTimeout(f, 0);
  globalThis.exact = {};
  globalThis.location = new URL('http://rows.test/');
  // The editor's attribute observers watch a field; the runtime's own (tree.js) watches the page.
  globalThis.MutationObserver = class {
    observe(target) { if ((this.field = target.localName === 'textarea')) observers.made++; }
    disconnect() { if (this.field) observers.disconnected++; }
  };
  try {
    const real = ['rt.js', 'clock.js', 'resources.js', 'tree.js', 'events.js', 'pieces.js', 'mount.js', 'strings.js', 'elements.js', 'shape.js', 'overlay.js', 'held.js', 'roster.js', 'budget.js', 'rows.js'];
    for (const name of real) {
      let source = readFileSync(resolve(import.meta.dir, name), 'utf8');
      for (const [from, to] of edit[name] ?? []) {
        const parts = source.split(from);
        if (parts.length !== 2) throw new Error(`seed anchor in ${name} must match once: ${from}`);
        source = parts.join(to);
      }
      writeFileSync(resolve(dir, name), source);
    }
    for (const [name, source] of standIns(real, { 'navigation.js': { viewChildren: '() => []' } })) writeFileSync(resolve(dir, name), source);
    writeFileSync(resolve(dir, 'markup-editor.js'), `globalThis.exact.installMarkupEditor = Promise.resolve((textarea, host) => {
  const el = document.createElement('div');
  el.setAttribute('id', textarea.getAttribute('id'));
  const editor = { destroyed: false, destroy() { editor.destroyed = true; } };
  el.exactMarkup = editor;
  const replaceFirst = globalThis.madeEditors.push([el, editor]) % 2 === 0;
  if (replaceFirst) host.replace(el);
  textarea.before(el);
  textarea.remove();
  if (!replaceFirst) host.replace(el);
  return el;
});\n`);
    globalThis.madeEditors = made;
    const rt = await import(resolve(dir, 'rt.js'));
    const settle = () => new Promise(ok => setTimeout(ok, 5));
    const root = doc.getElementById('exact-root');
    const items = rt.sig(['b', 'c']), show = rt.sig(true);
    let list, solo, skew = 0;
    if (adopt) {
      const page = (parent, tag, id) => { const e = doc.createElement(tag); if (id) e.setAttribute('id', id); parent.append(e); return e; };
      const rendered = page(root, 'div', 'list');
      for (const id of ['row-b', 'row-c']) page(rendered, 'textarea', id);
      page(page(root, 'div', 'when'), 'textarea', 'solo');
      const script = page(doc.body, 'script');
      script.setAttribute('type', 'application/vnd.exact.checkpoint');
      script.textContent = JSON.stringify({ answers: [], open: [], readers: [] });
      // (the render's document answers no other selector: mount.js `checkpoint` asks for this one)
      const query = doc.querySelector;
      doc.querySelector = selector => (selector === 'script[type="application/vnd.exact.checkpoint"]' ? script : query(selector));
      if (adopt === 'lazy') performance.now = () => now.call(performance) + skew;
    }
    rt.mount(() => {
      list = rt.h(root, 'div', 0, { id: 'list' }, 0);
      rt.each(list, items, item => item(), (p, item) => {
        const field = rt.h(p, editor ? 'textarea' : 'div', 0, { id: 'row-' + item() }, 0);
        if (editor) rt.mde(field);
        // (the adoption's budget spent once the first row is adopted)
        if (adopt === 'lazy') skew = 1e9;
      });
      solo = rt.h(root, 'div', 0, { id: 'when' }, 0);
      rt.when(solo, show, p => (editor ? rt.mde : () => {})(rt.h(p, 'textarea', 0, { id: 'solo' }, 0)));
    });
    await settle();
    const ids = () => list.childNodes.filter(n => n.nodeType === 1).map(n => `${n.localName}#${n.getAttribute('id')}`);
    const live = () => made.filter(([, editor]) => !editor.destroyed).map(([el]) => el.getAttribute('id')).sort();
    if (adopt) {
      performance.now = now;
      const adopted = { journal: rt.journal.filter(line => /adopt/.test(line)) };
      // A waiting row adopts as the list's next pass begins.
      rt.commit(() => rt.W(items, ['b', 'c']));
      await settle();
      adopted.mounted = ids();
      rt.commit(() => rt.W(items, ['c', 'b']));
      adopted.reordered = ids();
      rt.commit(() => rt.W(items, ['c']));
      adopted.removed = ids();
      adopted.live = live();
      return adopted;
    }
    const steps = { mounted: ids() };
    rt.commit(() => rt.W(items, ['a', 'b', 'c']));
    await settle();
    steps.inserted = ids();
    rt.commit(() => rt.W(items, ['c', 'a', 'b']));
    steps.reordered = ids();
    rt.commit(() => rt.W(items, ['c', 'a']));
    steps.removed = ids();
    // (looked for while rows are on the page, and again once they are gone)
    const every = n => [n, ...(n.childNodes ?? []).flatMap(every)];
    const scaled = (sig, parent) => Object.fromEntries(scale.map(n => {
      const from = writes.rowRecords;
      rt.commit(() => rt.W(sig, Array.from({ length: n }, (_, i) => `k${i}`)));
      const built = [parent.childNodes.filter(n => n.nodeType === 1).length, writes.rowRecords - from];
      rt.commit(() => rt.W(sig, []));
      return [n, built];
    }));
    const stamped = () => every(root).filter(n => Object.hasOwn(n, '$rows')).length;
    writes.rowsProperties += stamped();
    steps.liveAfterRemove = live();
    rt.commit(() => { rt.W(show, false); rt.W(items, []); });
    steps.cleared = ids();
    steps.liveAfterClear = live();
    writes.rowsProperties += stamped();
    steps.writes = { ...writes };
    if (!editor) {
      if (scale.length) steps.scaled = scaled(items, list);
      return steps;
    }
    // A field whose scope ends before the editor's module answers is never replaced.
    const before = made.length;
    rt.commit(() => rt.W(show, true));
    rt.commit(() => rt.W(show, false));
    await settle();
    steps.lateInstalls = made.length - before;
    // A scope that ends while its field is still on the page (a row leaving through its exit) installs nothing when
    // the module answers.
    const kept = doc.createElement('textarea');
    kept.setAttribute('id', 'kept');
    root.append(kept);
    const ending = made.length;
    rt.end(rt.scope(() => rt.mde(kept)));
    await settle();
    steps.endedInstalls = made.length - ending;
    steps.observers = observers;
    if (scale.length) {
      const second = doc.createElement('section'), plainItems = rt.sig([]);
      root.append(second);
      let plain;
      rt.mount(() => {
        plain = rt.h(second, 'div', 0, { id: 'plain' }, 0);
        rt.each(plain, plainItems, item => item(), (p, item) => { rt.h(p, 'div', 0, { id: 'plain-' + item() }, 0); });
      }, second);
      steps.scaled = scaled(plainItems, plain);
    }
    return steps;
  } finally {
    WeakMap.prototype.set = weakSet;
    performance.now = now;
    Object.assign(globalThis, { document: saved.document, requestAnimationFrame: saved.raf, exact: saved.exact, MutationObserver: saved.observer, location: saved.location });
    delete globalThis.madeEditors;
    rmSync(dir, { recursive: true, force: true });
  }
}

const expected = {
  mounted: ['div#row-b', 'div#row-c'],
  inserted: ['div#row-a', 'div#row-b', 'div#row-c'],
  reordered: ['div#row-c', 'div#row-a', 'div#row-b'],
  removed: ['div#row-c', 'div#row-a'],
  liveAfterRemove: ['row-a', 'row-c', 'solo'],
  cleared: [],
  liveAfterClear: [],
  lateInstalls: 0,
  endedInstalls: 0,
  observers: { made: 4, disconnected: 4 },
  // No row is kept anywhere: each editor holds the row it was built in.
  writes: { rowRecords: 0, rowsProperties: 0 },
};

test("a Markdown editor on an each row moves and leaves with its row, and ends with its scope", async () => {
  expect(await rows()).toEqual(expected);
});

// Seeds: the row keeps the replaced textarea as its anchor; the editor outlives its scope.
const STUCK = ['div#row-b', 'div#row-c', 'div#row-a', 'textarea#row-c'];
test('seed: a row anchored on the replaced textarea is refused', async () => {
  const seeded = await rows({ 'pieces.js': [['        if (row?.start === cur) {', '        if (false) {']] });
  // Moving and removing the rows moves the textareas no longer on the page: every editor stays where it was.
  expect([seeded.reordered, seeded.removed]).toEqual([STUCK, STUCK]);
});
test('seed: an editor that is not ended with its scope is refused', async () => {
  const seeded = await rows({ 'pieces.js': [['    cur?.exactMarkup?.destroy();\n', '']] });
  expect(seeded.liveAfterClear).toEqual(['row-a', 'row-b', 'row-c', 'solo']);
});
test('seed: an editor that does not take the row it was built in is refused', async () => {
  const seeded = await rows({ 'pieces.js': [['  const row = Owner?.row;\n', '  const row = null;\n']] });
  expect([seeded.reordered, seeded.removed, seeded.writes]).toEqual([STUCK, STUCK, { rowRecords: 0, rowsProperties: 0 }]);
});
test('seed: a row built fresh whose build names no row is refused', async () => {
  const seeded = await rows({ 'mount.js': [['          r.s = buildRow(frag, r);', '          r.s = scope(() => row(frag, r.item, r.index, r.k), own);']] });
  expect([seeded.reordered, seeded.removed]).toEqual([STUCK, STUCK]);
});

// P9: lists of plain elements, and no editor anywhere: no row is kept for one, and no node is stamped.
const LIST_ONLY = { mounted: ['div#row-b', 'div#row-c'], inserted: ['div#row-a', 'div#row-b', 'div#row-c'], reordered: ['div#row-c', 'div#row-a', 'div#row-b'],
  removed: ['div#row-c', 'div#row-a'], liveAfterRemove: [], cleared: [], liveAfterClear: [], writes: { rowRecords: 0, rowsProperties: 0 } };
test('a list in an app with no Markdown editor keeps and writes nothing for one', async () => {
  expect(await rows({}, false)).toEqual(LIST_ONLY);
});
// The law, per pass of a list in such an app: rows built, and none kept for an editor, at sizes eightfold apart.
test('a list with no editor keeps no row at any size', async () => {
  expect((await rows({}, false, [4, 32])).scaled).toEqual({ 4: [4, 0], 32: [32, 0] });
});
// The same, for a list of plain elements mounted after a list with editors, by the same module instance: the editors
// keep nothing on the module that the later list then pays for.
test('a list mounted after an editor list, in the same module, keeps no row at any size', async () => {
  const out = await rows({}, true, [4, 32]);
  expect([out.writes, out.scaled]).toEqual([{ rowRecords: 0, rowsProperties: 0 }, { 4: [4, 0], 32: [32, 0] }]);
});
// The defect itself: the first editor switches on a module-wide table every row built afterwards is kept in.
const MODULE_WIDE = {
  'mount.js': [['/** Prepare keys before new slots.', 'let RowsAt = null;\nexport const keepRows = () => { RowsAt ??= new WeakMap(); };\n/** Prepare keys before new slots.'],
    ['      Owner.row = r;\n', '      Owner.row = r;\n      RowsAt?.set(r, r);\n']],
  'pieces.js': [["import { start } from './mount.js';", "import { start, keepRows } from './mount.js';"], ['  const row = Owner?.row;\n', '  keepRows();\n  const row = Owner?.row;\n']],
};
test('seed: rows kept module-wide once an editor asked is refused', async () => {
  const seeded = await rows(MODULE_WIDE, true, [4, 32]);
  expect(seeded.scaled).toEqual({ 4: [4, 4], 32: [32, 32] });
});
test("seed: each list's end stamped with its rows is refused", async () => {
  const seeded = await rows({ 'mount.js': [['      b ??= mark(p);\n    });\n  });\n  update.$r', '      (b ??= mark(p)).$rows = rows;\n    });\n  });\n  update.$r']] }, false);
  // The list's end, stamped while its rows are there and still once they are gone.
  expect(seeded.writes).toEqual({ rowRecords: 0, rowsProperties: 2 });
});
test('seed: an install that looks only at whether the field is on the page is refused', async () => {
  const seeded = await rows({ 'pieces.js': [['    if (dead || own?.gone || !e.isConnected) return;\n', '    if (!e.isConnected) return;\n']] });
  expect(seeded.endedInstalls).toBe(1);
});
test("seed: a field's attribute observer left watching after its scope is refused", async () => {
  const seeded = await rows({ 'pieces.js': [['    obs?.disconnect();\n    obs = null;\n', '    obs = null;\n']] });
  expect(seeded.observers).toEqual({ made: 4, disconnected: 0 });
});

// A rendered page's rows, adopted rather than built: the first at once and the next within the budget, or the next
// waiting for its slice; the editor that replaces an adopted row's field moves and leaves with the row.
test('a Markdown editor on an adopted each row moves and leaves with its row', async () => {
  const out = { eager: await rows({}, true, [], 'eager'), lazy: await rows({}, true, [], 'lazy') };
  expect(out).toEqual(Object.fromEntries(['eager', 'lazy'].map(k => [k, {
    journal: [expect.stringMatching(/ adopted the document$/)],
    mounted: ['div#row-b', 'div#row-c'], reordered: ['div#row-c', 'div#row-b'], removed: ['div#row-c'], live: ['row-c', 'solo'],
  }])));
});
test('seed: a row adopted at once whose build names no row is refused', async () => {
  const seeded = await rows({ 'mount.js': [['            r.s = buildRow(p, r);', '            r.s = scope(() => row(p, r.item, r.index, r.k), own);']] }, true, [], 'eager');
  // Both rows' textareas are what the list moves; the editors stay where they were.
  expect([seeded.reordered, seeded.removed]).toEqual([['div#row-b', 'div#row-c', 'textarea#row-c'], ['div#row-b', 'div#row-c', 'textarea#row-c']]);
});
test('seed: a row adopted in its slice whose build names no row is refused', async () => {
  const seeded = await rows({ 'mount.js': [['lazy([p, r, buildRow, own]);', 'lazy([p, r, (at, r) => scope(() => row(at, r.item, r.index, r.k), own), own]);']] }, true, [], 'lazy');
  // The waiting row's editor stays behind; the row adopted at once moves.
  expect([seeded.reordered, seeded.removed]).toEqual([['textarea#row-c', 'div#row-b', 'div#row-c'], ['textarea#row-c', 'div#row-c']]);
});
