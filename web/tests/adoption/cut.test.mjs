import {afterAll, beforeAll, expect, test} from 'bun:test';
import {readFileSync} from 'node:fs';
import {join} from 'node:path';
import {suiteBrowser} from '../../../tools/browser/launch.mjs';
import {publications, site} from './sites.mjs';

// An admitted page ships only the parts of its control writer that the five facts of its
// structure can reach (LLP 1172.011.000 §9). Every page here is admitted and has no router,
// so each fact reads what the page's own structure says. A fact has a pair of pages. On the
// first the fact reads true and its part is needed: a row passes on the published writer and
// fails once the part's text is taken out of the script the browser receives. On its twin the
// fact reads false and the part is not shipped, and the page still does all it can: early
// input delivered in order, a focused draft kept, a history return restoring its one field.
const notes = `type Note = { id: string, title: string }

source rename(title: string) -> Note:
  url "https://feed.example/notes"
  method "PATCH"
  body json

source load() -> Note:
  url "https://feed.example/note"

`;
const field = 'input value=draft input=edit testId="field" aria-label="Draft"';
const page = ({sources = '', declarations = '', actions = '', view}) => `${sources}component App:
  state draft = "A"
  state sent = ""
${declarations}  action edit(v: string):
    draft = v
  action send:
    sent = draft
${actions}  view:
    column:
${view}      button press=send testId="send":
        text "Send"
      text draft testId="draft"
      text sent testId="sent"
`;
const saved = {sources:notes, declarations:'  mutation saved as shape Note\n', actions:'  action act:\n    send saved = rename(draft)\n'};
const act = '      button press=act testId="act":\n        text "Act"\n';
const sources = {
  // One field, mounted once, never closed, read at input: every fact reads false.
  plain: page({view:`      ${field}\n`}),
  // The same beside a send whose pending state nothing on the page reads.
  open: page({...saved, view:`      ${field}\n${act}`}),
  removable: page({sources:notes, declarations:'  resource note = load() as shape Note else empty()\n',
    view:`      if pending(note):\n        ${field}\n`}),
  disabled: page({...saved, view:`      ${field} disabled=pending(saved)\n${act}`}),
  inert: page({...saved, view:`      column inert=pending(saved):\n        ${field}\n${act}`}),
  many: page({declarations:'  state other = "A"\n', actions:'  action another(v: string):\n    other = v\n',
    view:`      ${field}\n      input value=other input=another testId="second" aria-label="Other"\n      text other testId="other"\n`}),
  // A field with a handler and no reader is managed, and its row installs no reader.
  unread: page({declarations:'  state touched = 0\n', actions:'  action touch:\n    touched = touched + 1\n',
    view:`      ${field}\n      input blur=touch testId="free" aria-label="Free"\n`}),
};

// Each fact's part as this carrier spells it: the text the fact adds, and the text the writer
// prints in its place where the fact reads false.
const closed = selector => [
  [`if(n.matches('${selector}'))return controlRepair(n),'Dropped';`, ''],
  [`,disabled=n.matches('${selector}');`, ';'],
  ['p.value===n.defaultValue||disabled;', 'p.value===n.defaultValue;'],
  ['if(!disabled)readers.set(', 'readers.set('],
];
const order = [
  ['const active=document.activeElement;let last;', ''],
  ['if(n===active)last=n;else edit(n);', 'edit(n);'],
  ['if(last)edit(last);', ''],
  ['[...staged].sort(([a],[b])=>(a===focus)-(b===focus))', 'staged'],
  ['rows.sort(([a],[b])=>(a===active)-(b===active))', 'rows'],
];
const pairs = {
  removable: {twin:'plain', label:'a removed field delivers nothing', parts:[
    ['controlDrop(node);', ''],
    ["function controlDrop(n){if(n._control)n._retired=true;else for(const c of n.querySelectorAll('input'))c._retired=true;}", ''],
    ["if(n._retired||!r.isConnected||!r.contains(n))return 'Dropped';", ''],
    ['finally{if(!n._retired)controlRepair(n);}', 'finally{controlRepair(n);}'],
    ['n._hold=false;if(!n._retired)controlRepair(n);}', 'n._hold=false;controlRepair(n);}'],
    ['if(!n.composing||n._retired)return;', 'if(!n.composing)return;'],
  ]},
  disabled: {twin:'open', label:'a closed field delivers nothing', parts:closed(':disabled')},
  inert: {twin:'open', label:'a closed field delivers nothing', parts:closed('[inert],[inert] *')},
  many: {twin:'plain', label:'the focused field is delivered last', parts:order},
  unread: {twin:'plain', label:'a field nothing reads runs no reader', parts:[
    ['const cold=!read||', 'const cold='],
    ['if(read)readers.set(', 'readers.set('],
    ['if(!n._input)controlRepair(n);else ', ''],
  ]},
};
// A page that keeps the order among fields for another fact's sake ships these beside its own.
const alsoOrdered = ['removable', 'unread'];
const modes = ['release', 'development'];
const engines = ['chromium', 'firefox'];

let docs;
const browsers = new Map();
beforeAll(() => { docs = publications(sources); }, 240000);
afterAll(async () => {
  for (const browser of browsers.values()) await browser.close();
  docs?.close();
});
async function browserFor(engine) {
  // A history return recreates its document in both engines.
  const options = engine === 'firefox'
    ? {firefoxUserPrefs:{'browser.sessionhistory.max_total_viewers':0, 'fission.bfcacheInParent':false}} : {};
  if (!browsers.has(engine)) browsers.set(engine, await suiteBrowser(engine, options));
  return browsers.get(engine);
}
const html = (name, mode) => readFileSync(join(docs.dirs.get(name + '/' + mode), 'index.html'), 'utf8');
const count = (text, part) => text.split(part).length - 1;
const seeded = parts => text => parts.reduce((text, [part, without]) => text.replaceAll(part, without), text);

test('each page is admitted, and ships a fact\'s part only where the fact reads true', () => {
  for (const mode of modes) {
    for (const name of Object.keys(sources)) {
      const verdict = JSON.parse(readFileSync(join(docs.dirs.get(name + '/' + mode), 'early-control.json'), 'utf8'));
      expect([name, mode, verdict], 'the page is admitted').toEqual([name, mode, {class:'editors'}]);
      expect([name, mode, count(html(name, mode), 'function textEarly(')], 'the admitted writer').toEqual([name, mode, 1]);
    }
    for (const [fact, {twin, parts}] of Object.entries(pairs)) {
      const shipped = new Set(parts.map(([part]) => part));
      expect([fact, mode, parts.map(([part]) => count(html(fact, mode), part))]).toEqual([fact, mode, parts.map(() => 1)]);
      expect([fact, mode, parts.filter(([part]) => html(twin, mode).includes(part))]).toEqual([fact, mode, []]);
      // The page ships no other fact's part, but for the order a second field needs.
      for (const [other, {parts}] of Object.entries(pairs)) {
        if (other === fact || other === 'many' && alsoOrdered.includes(fact)) continue;
        const foreign = parts.filter(([part]) => !shipped.has(part) && html(fact, mode).includes(part));
        expect([fact, mode, other, foreign]).toEqual([fact, mode, other, []]);
      }
    }
    for (const twin of ['plain', 'open']) for (const {parts} of Object.values(pairs))
      expect([twin, mode, parts.filter(([part]) => html(twin, mode).includes(part))]).toEqual([twin, mode, []]);
  }
});

const by = (tab, id) => tab.getByTestId(id);
const texts = (tab, ...ids) => Promise.all(ids.map(id => by(tab, id).textContent()));
// Types at the end of a field, wherever the engine puts the caret of a field it focuses.
async function append(tab, id, letters) {
  await by(tab, id).evaluate(n => { n.focus(); n.setSelectionRange(n.value.length, n.value.length); });
  await tab.keyboard.type(letters);
}
const settle = tab => tab.evaluate(() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done))));
async function eventually(tab, ids, expected, label) {
  let last;
  for (let turn = 0; turn < 80; turn++) {
    last = await texts(tab, ...ids);
    if (JSON.stringify(last) === JSON.stringify(expected)) break;
    await tab.waitForTimeout(25);
  }
  expect(last, label).toEqual(expected);
}
async function leaveAndReturn(tab, origin) {
  await tab.goto(origin.url + 'outside');
  await tab.goBack({waitUntil:'commit'});
  await tab.waitForFunction(() => location.pathname !== '/outside' && window.shown?.length);
  expect(await tab.evaluate(() => [shown.at(-1), performance.getEntriesByType('navigation')[0].type]),
    'the return recreates the document').toEqual([false, 'back_forward']);
}

// The journeys on the pages that need their part. Each ends in the assertion the seed breaks.
const needs = {
  // The reply ends the pending state and removes the field while it is composing. The field
  // is not the focus: an engine that blurs a focused field as it is removed ends the
  // composition inside the removing turn, where no delivery can start.
  async removable(tab, _origin, label, feed) {
    await tab.waitForLoadState('load');
    await tab.evaluate(() => {
      const n = window.held = document.querySelector('[data-testid=field]');
      n.dispatchEvent(new CompositionEvent('compositionstart', {bubbles:true}));
      n.value = 'B';
    });
    feed.answer();
    await by(tab, 'field').waitFor({state:'detached'});
    await tab.evaluate(() => held.dispatchEvent(new CompositionEvent('compositionend', {bubbles:true, data:'B'})));
    await settle(tab);
    expect(await texts(tab, 'draft'), label).toEqual(['A']);
  },
  // The send stays pending, which closes the field; an edit then reaches its listener.
  async closed(tab, _origin, label) {
    await tab.waitForLoadState('load');
    await by(tab, 'act').click();
    await tab.waitForFunction(() => document.querySelector('[data-testid=field]').matches(':disabled,[inert] *'));
    await tab.evaluate(() => {
      const n = document.querySelector('[data-testid=field]');
      n.value = 'B';
      n.dispatchEvent(new InputEvent('input', {bubbles:true, data:'B', inputType:'insertText'}));
    });
    await settle(tab);
    expect([...await texts(tab, 'draft'), await by(tab, 'field').inputValue()], label).toEqual(['A', 'A']);
  },
  // Both fields return restored, the first of them focused: its delivery is the later one.
  async many(tab, origin, label) {
    await tab.waitForLoadState('load');
    for (const [id, letter] of [['field', 'a'], ['second', 'b']]) {
      await by(tab, id).selectText();
      await tab.keyboard.type(letter);
    }
    await eventually(tab, ['draft', 'other'], ['a', 'b'], 'each edit reaches its reader');
    await leaveAndReturn(tab, origin);
    await eventually(tab, ['draft', 'other'], ['a', 'b'], 'the return delivers both restored fields');
    expect(await tab.evaluate(() => [document.activeElement.dataset.testid, delivered]), label).toEqual(['field', ['other', 'draft']]);
  },
  // Text typed into the field nothing reads, before the script arrives, has no reader to run.
  async unread(tab, origin, label) {
    await origin.requested;
    await append(tab, 'free', 'x');
    await append(tab, 'field', 'B');
    await by(tab, 'send').click();
    origin.release();
    await tab.waitForLoadState('load');
    await eventually(tab, ['draft', 'sent'], ['AB', 'AB'], label);
    expect(await by(tab, 'free').inputValue(), label).toBe('x');
  },
};
needs.disabled = needs.inert = needs.closed;

// What a page with none of the facts still does.
async function everything(tab, origin) {
  await origin.requested;
  await append(tab, 'field', 'B');
  await by(tab, 'send').click();
  await append(tab, 'field', 'C');
  origin.release();
  await tab.waitForLoadState('load');
  // The press read the field as it stood at the click, between the two edits.
  await eventually(tab, ['draft', 'sent'], ['ABC', 'AB'], 'early input is delivered in order');
  expect(await tab.evaluate(() => [document.activeElement.dataset.testid, document.activeElement.value]),
    'the focused draft is kept').toEqual(['field', 'ABC']);
  await append(tab, 'field', 'D');
  await eventually(tab, ['draft'], ['ABCD'], 'an edit after activation reaches its reader');
  await leaveAndReturn(tab, origin);
  await eventually(tab, ['draft', 'sent'], ['ABCD', ''], 'a history return restores its one field');
  expect(await by(tab, 'field').inputValue(), 'a history return restores its one field').toBe('ABCD');
}

// One document in a fresh context. A page that needs its part is held at its script only where
// its journey acts before the script arrives.
async function drive(engine, dir, hold, mutate, journey) {
  const browser = await browserFor(engine), context = await browser.newContext(), tab = await context.newPage();
  const origin = site(dir, hold ? 'script' : undefined, mutate);
  const faults = [], reply = Promise.withResolvers();
  tab.on('pageerror', error => faults.push(error.message));
  try {
    await tab.route('https://feed.example/**', async route => {
      if (route.request().method() === 'PATCH') return;
      await reply.promise;
      await route.fulfill({json:{id:'a', title:'T'}}).catch(() => {});
    });
    await tab.addInitScript(() => {
      window.shown = [];
      addEventListener('pageshow', e => shown.push(e.persisted));
      // The slots a delivery rendered, in order: every change of a slot's text after the
      // parser wrote it. On a return the first field takes the focus as soon as it is parsed,
      // before the page's script runs.
      window.delivered = [];
      const returning = performance.getEntriesByType('navigation')[0]?.type === 'back_forward';
      const parsed = new Set();
      new MutationObserver(records => {
        const first = document.querySelector('[data-testid=field]');
        if (returning && first && !window.focused) { window.focused = true; first.focus(); }
        for (const record of records) {
          const text = record.type === 'characterData';
          const slot = (text ? record.target.parentElement : record.target)?.dataset?.testid;
          if (!['draft', 'other'].includes(slot)) continue;
          const written = text || parsed.has(slot) || record.removedNodes.length > 0;
          parsed.add(slot);
          if (written && delivered.at(-1) !== slot) delivered.push(slot);
        }
      }).observe(document, {subtree:true, childList:true, characterData:true});
    });
    await tab.goto(origin.url, {waitUntil:'commit'});
    await journey(tab, origin, {answer:reply.resolve});
    return faults;
  } finally {
    reply.resolve();
    origin.close();
    await context.close();
  }
}

for (const engine of engines) for (const mode of modes) {
  for (const [fact, {label, parts}] of Object.entries(pairs)) {
    test([engine, mode, fact, 'the page needs the part'].join('/'), async () => {
      const dir = docs.dirs.get(fact + '/' + mode), hold = fact === 'unread';
      const journey = (tab, origin, feed) => needs[fact](tab, origin, label, feed);
      expect(await drive(engine, dir, hold, undefined, journey), 'uncaught page errors').toEqual([]);
      // Seed: the part taken away from the page that needs it.
      let refusal = null;
      try { await drive(engine, dir, hold, seeded(parts), journey); } catch (error) { refusal = String(error); }
      expect(refusal, `the ${fact} seed must fail its journey`).toContain(label);
      console.info([engine, mode, fact, 'seed refused:', refusal.replace(/\s+/g, ' ').slice(0, 150)].join(' '));
    }, 120000);
  }
  for (const twin of ['plain', 'open']) {
    test([engine, mode, twin, 'the page without the part does all it can'].join('/'), async () => {
      expect(await drive(engine, docs.dirs.get(twin + '/' + mode), true, undefined, everything), 'uncaught page errors').toEqual([]);
    }, 120000);
  }
}
