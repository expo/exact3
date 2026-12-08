import { expect, test } from 'bun:test';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { spawnSync } from 'node:child_process';
import { resolve } from 'node:path';
import { createDocument } from './dom.js';
import { webCompiler } from './module.mjs';
import { standIns } from '../web/tests/stand-ins.mjs';

// A text field whose `input` action rewrites what was typed (field.rs, events.js `filterInput`, tree.js `fieldValue`),
// the runtime's own modules on the render DOM. The field is a model of HTML's text control: its value, its selection
// in UTF-16 offsets and direction, `setRangeText` and `setSelectionRange`, and whether it has focus; its listeners are
// kept, so a test fires `input` and composition events through the handlers the runtime registered. `edit` mutates a
// module's source, for the seeds below; each anchor must match once.
const ROOT = resolve(import.meta.dir, '../..');
const REAL = ['rt.js', 'clock.js', 'resources.js', 'tree.js', 'events.js', 'pieces.js', 'mount.js', 'strings.js', 'elements.js', 'shape.js', 'overlay.js', 'held.js', 'roster.js', 'budget.js'];
async function staged(edit, run) {
  const dir = mkdtempSync(resolve(ROOT, 'target/filtered-field-test-'));
  const saved = { document: globalThis.document, location: globalThis.location };
  const doc = createDocument();
  globalThis.document = doc;
  globalThis.location = new URL('http://fields.test/');
  // The render DOM's listeners are inert; these are kept on the element, to be fired.
  const proto = Object.getPrototypeOf(doc.createElement('input')), own = Object.hasOwn(proto, 'addEventListener'), had = proto.addEventListener;
  proto.addEventListener = function (type, f) { ((this.$heard ??= {})[type] ??= []).push(f); };
  try {
    for (const name of REAL) {
      let source = readFileSync(resolve(import.meta.dir, name), 'utf8');
      for (const [from, to] of edit[name] ?? []) {
        const parts = source.split(from);
        if (parts.length !== 2) throw new Error(`seed anchor in ${name} must match once: ${from}`);
        source = parts.join(to);
      }
      writeFileSync(resolve(dir, name), source);
    }
    for (const [name, source] of standIns(REAL)) writeFileSync(resolve(dir, name), source);
    return await run({ dir, doc, rt: await import(resolve(dir, 'rt.js')) });
  } finally {
    if (own) proto.addEventListener = had; else delete proto.addEventListener;
    Object.assign(globalThis, saved);
    rmSync(dir, { recursive: true, force: true });
  }
}
const fire = (el, type) => { for (const f of el.$heard?.[type] ?? []) f({ type, target: el, isComposing: false }); };
const settle = () => new Promise(ok => setTimeout(ok, 5));
/** `el` as a text control of `type` that `focus` says has focus or not. */
function textControl(el, focus, type = 'text') {
  let value = el.value ?? '', start = value.length, end = value.length, direction = 'none';
  Object.defineProperties(el, {
    type: { value: type },
    ownerDocument: { value: focus },
    value: { get: () => value, set: v => { value = String(v); start = end = value.length; } },
    selectionStart: { get: () => start },
    selectionEnd: { get: () => end },
    selectionDirection: { get: () => direction },
  });
  el.setSelectionRange = (a, b, way = 'none') => { [start, end, direction] = [Math.min(a, value.length), Math.min(b, value.length), way]; };
  el.setRangeText = (text, a, b) => {
    const delta = text.length - (b - a);
    value = value.slice(0, a) + text + value.slice(b);
    const move = p => (p <= a ? p : p >= b ? p + delta : a);
    [start, end] = [move(start), move(end)];
  };
  // The person types `text` over `at`..`to`, as a browser edits the field before its `input` event; `after`, a
  // selection the edit leaves (`[start, end, direction]`), else the caret after the text.
  el.type_ = (at, text, to = at, after = null) => {
    focus.activeElement = el;
    value = value.slice(0, at) + text + value.slice(to);
    [start, end, direction] = after ?? [at + text.length, at + text.length, 'none'];
  };
  return el;
}

async function fields(edit = {}) {
  return staged(edit, async ({ rt, doc }) => {
    const root = doc.getElementById('exact-root');
    const focus = { activeElement: null };
    const control = (type = 'text') => textControl(rt.h(root, type === 'textarea' ? 'textarea' : 'input', 0, type === 'textarea' ? {} : { type }, 0), focus, type);
    const digits = rt.sig('40'), upper = rt.sig('A'), committed = rt.sig('kept'), draft = rt.sig(''), area = rt.sig('a\r\nb');
    const mail = rt.sig('ab'), query = rt.sig('');
    // A resource: what it shows answers later, in a commit of its own, whatever its arguments are now.
    const found = rt.memo(() => (query(), 'server'));
    found.n.resource = { name: 'found' };
    const runs = { committed: 0 };
    const field = {};
    rt.mount(() => {
      const bind = (name, el, slot, action) => {
        el.$field = rt.fieldValue(el, () => slot());
        field[name] = { el, input: rt.filterInput(el, rt.act(action)) };
      };
      bind('digits', control(), digits, v => rt.W(digits, v.replace(/[^0-9]/g, '')));
      bind('upper', control('search'), upper, v => rt.W(upper, v.toUpperCase()));
      // A draft beside a committed value: the action's write reaches none of the field's text.
      bind('commitOnly', control(), committed, v => { runs.committed++; rt.W(draft, v); });
      bind('cap', control('textarea'), area, v => rt.W(area, v.slice(0, 4)));
      bind('mail', control('email'), mail, v => rt.W(mail, v.toLowerCase()));
      // A search whose text is a resource's: the action writes its argument, and the field keeps what was typed.
      bind('found', control(), found, v => rt.W(query, v));
    });
    const shown = name => { const e = field[name].el; return [e.value, e.selectionStart, e.selectionEnd]; };
    const type = (name, at, text, to, after) => {
      const { el, input } = field[name];
      el.type_(at, text, to, after);
      input(el.value);
      return shown(name);
    };
    const out = { initial: ['digits', 'upper', 'commitOnly', 'cap', 'mail', 'found'].map(n => field[n].el.value) };
    // A refused key leaves the state as it was: the field shows it again, the caret where the key was typed.
    out.refusedAtEnd = type('digits', 2, 'a');
    out.refusedInside = type('digits', 1, 'a');
    out.refusedOverSelection = type('digits', 0, 'a', 1);
    out.accepted = type('digits', 1, '7');
    // A rewrite to new text: the rewritten text, the caret carried through it.
    out.rewritten = type('upper', 1, 'b');
    // A selection made backward keeps its direction through the rewrite.
    out.backward = [...type('upper', 2, 'cd', 2, [2, 4, 'backward']), field.upper.el.selectionDirection];
    // The draft keeps what was typed.
    out.commitOnly = type('commitOnly', 4, 'x');
    out.committedRuns = runs.committed;
    // A cap: the textarea shows its text with `\n` line endings, as the control keeps them.
    out.capped = type('cap', 3, 'cd');
    // An email field reports no selection: it takes the accepted text whole.
    out.mail = type('mail', 1, 'X');
    // A write that reaches the field's text only through a resource leaves what was typed until the resource answers.
    out.found = type('found', 6, 'x');
    // A composition: what the action accepts while text composes is held, the last of it, and shown once the
    // composition has ended, with an `input` after its end racing that deferred write.
    fire(field.digits.el, 'compositionstart');
    out.composing = type('digits', 1, 'ｘ');
    fire(field.digits.el, 'compositionend');
    out.beforeSettled = type('digits', 0, '5');
    await settle();
    out.composed = shown('digits');
    // An unfocused field takes the accepted text whole.
    focus.activeElement = null;
    field.digits.el.value = '9z9';
    field.digits.el.setSelectionRange(0, 0);
    field.digits.input('9z9');
    out.unfocused = shown('digits');
    out.state = [digits(), upper(), committed(), draft(), area(), mail(), query()];
    return out;
  });
}

const expected = {
  initial: ['40', 'A', 'kept', 'a\nb', 'ab', 'server'],
  refusedAtEnd: ['40', 2, 2],
  refusedInside: ['40', 1, 1],
  refusedOverSelection: ['0', 0, 0],
  accepted: ['07', 2, 2],
  rewritten: ['AB', 2, 2],
  backward: ['ABCD', 2, 4, 'backward'],
  commitOnly: ['keptx', 5, 5],
  committedRuns: 1,
  capped: ['a\nbc', 4, 4],
  mail: ['axb', 3, 3],
  found: ['serverx', 7, 7],
  composing: ['0ｘ7', 2, 2],
  beforeSettled: ['50ｘ7', 1, 1],
  composed: ['507', 1, 1],
  unfocused: ['99', 2, 2],
  state: ['99', 'ABCD', 'kept', 'keptx', 'a\nbc', 'axb', 'serverx'],
};

test('a text field shows the text its input action accepted, with the selection carried through it', async () => {
  expect(await fields()).toEqual(expected);
});

// Seeds: the field is never shown again after its action; every write counts as reaching the field; the
// selection is not carried.
test('seed: a field left showing a refused key is refused', async () => {
  const seeded = await fields({ 'events.js': [['if (ok && !field.binding.gone) field.show();', '']] });
  expect(seeded.refusedAtEnd).toEqual(['40a', 3, 3]);
});
test('seed: a draft beside a committed value that is shown the committed value is refused', async () => {
  const seeded = await fields({ 'events.js': [['        if (assigned.has(n)) {', '        if (assigned.size) {']] });
  expect(seeded.commitOnly).toEqual(['kept', 4, 4]);
});
test('seed: a rewrite that puts the caret at the end is refused', async () => {
  const seeded = await fields({ 'events.js': [['  const markup = el.exactMarkup ?? el.$markup;\n', '  el.value = value;\n  return;\n']] });
  expect(seeded.refusedInside).toEqual(['40', 2, 2]);
});
test('seed: an email field given a carried selection it cannot report is refused', async () => {
  const seeded = await fields({ 'events.js': [["el.localName === 'input' && el.type !== 'email' && TextFieldType.test(el.type)", "el.localName === 'input' && TextFieldType.test(el.type)"]] });
  expect(seeded.mail).toEqual(['axb', 2, 2]);
});
test('seed: an unfocused field given a carried selection is refused', async () => {
  const seeded = await fields({ 'events.js': [['if (el.ownerDocument?.activeElement !== el || (', 'if (false || (']] });
  expect(seeded.unfocused).toEqual(['99', 0, 0]);
});
test("seed: a field shown its resource's old answer when the action writes the resource's argument is refused", async () => {
  const seeded = await fields({ 'events.js': [['if (seen.has(n) || n.resource) continue;', 'if (seen.has(n)) continue;']] });
  expect(seeded.found).toEqual(['server', 6, 6]);
});
test("seed: a rewrite that drops a backward selection's direction is refused", async () => {
  const seeded = await fields({ 'events.js': [['el.setSelectionRange(carry(start), carry(end), direction);', 'el.setSelectionRange(carry(start), carry(end));']] });
  expect(seeded.backward).toEqual(['ABCD', 2, 4, 'none']);
});
test('seed: a write shown while text composes is refused', async () => {
  const seeded = await fields({ 'tree.js': [['  if (e.value !== v && Composing.has(e)) return Held.set(e, [v, replace]);\n', '']] });
  expect(seeded.composing).toEqual(['07', 1, 1]);
});
test('seed: a held write shown without its selection carried is refused', async () => {
  const seeded = await fields({ 'tree.js': [['if (Held.has(e)) writeValue(e, ...Held.get(e));', 'if (Held.has(e)) writeValue(e, Held.get(e)[0]);']] });
  expect(seeded.composed).toEqual(['507', 3, 3]);
});

// The generated app: the compiler's own output for a field that filters, mounted on the runtime, its `input` heard
// through the handler the emitter registered (`on(e, "input", filterInput(e, action), onValue)`), composition and all.
const CONTRACT = `component App
  state digits = "40"
  action editDigits(v: string)
    digits = v.split("").filter(c => "0123456789".includes(c)).join("")
  view
    column
      input value=digits input=editDigits testId="digits" aria-label="Digits"
`;
async function generated(edit = {}, emitted = []) {
  const { cmd, pre = [], env } = webCompiler();
  if (cmd === 'cargo') throw new Error('build the compiler first: cargo build -p exact-web-js');
  return staged(edit, async ({ dir, doc }) => {
    mkdirSync(resolve(dir, 'gen'));
    writeFileSync(resolve(dir, 'gen/app.contract'), CONTRACT);
    const run = spawnSync(cmd, [...pre, 'js', resolve(dir, 'gen/app.contract'), '-o', resolve(dir, 'gen')], { env: env ?? process.env, cwd: ROOT, encoding: 'utf8' });
    if (run.status !== 0) throw new Error(run.stderr);
    let app = readFileSync(resolve(dir, 'gen/app.js'), 'utf8');
    for (const [from, to] of emitted) {
      const parts = app.split(from);
      if (parts.length !== 2) throw new Error(`seed anchor in the emitted app must match once: ${from}`);
      app = parts.join(to);
    }
    writeFileSync(resolve(dir, 'app.js'), app);
    const out = { wraps: /on\((e\d+),"input",filterInput\(\1,a_0\),onValue\)/.test(app) };
    (await import(resolve(dir, 'app.js'))).default();
    const focus = { activeElement: null };
    const el = textControl(doc.getElementById('exact-root').getElementsByTagName('*').find(e => e.getAttribute('data-testid') === 'digits'), focus);
    const shown = () => [el.value, el.selectionStart, el.selectionEnd];
    const type = (at, text, to) => { el.type_(at, text, to); fire(el, 'input'); return shown(); };
    out.initial = shown();
    out.refused = type(1, 'a');
    out.accepted = type(2, '7');
    fire(el, 'compositionstart');
    out.composing = type(1, 'ｘ');
    fire(el, 'compositionend');
    out.beforeSettled = type(0, '5');
    await settle();
    out.composed = shown();
    return out;
  });
}
const GENERATED = {
  wraps: true,
  initial: ['40', 2, 2],
  refused: ['40', 1, 1],
  accepted: ['407', 3, 3],
  composing: ['4ｘ07', 2, 2],
  beforeSettled: ['54ｘ07', 1, 1],
  composed: ['5407', 1, 1],
};
test("the generated field's own input handler shows the accepted text, composition and all", async () => {
  expect(await generated()).toEqual(GENERATED);
}, 60000);
test('seed: a generated input handler that does not filter is refused', async () => {
  const seeded = await generated({}, [['filterInput(e1,a_0)', 'a_0']]);
  expect([seeded.wraps, seeded.refused]).toEqual([false, ['4a0', 2, 2]]);
}, 60000);
