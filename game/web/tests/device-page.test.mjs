// A page played by its game's own bindings (`devices: true`): its host, compiled with the device seams over doubles of the
// page and the worker, and what each sequence of page events sends the worker. A pointer's buttons are read from `buttons` on
// each of its events (a touch's move reporting none aside) and released when its contact ends; one pointer's contact is admitted at a time; the page's own controls
// hold actions through the device rules beside its keys; the element keys are read from is never posted; and a key up on a
// control outside the canvas keeps its default while still ending what an admitted key down began. Each case has a seeded
// mutation of the seam that it refuses. `bun test game/web/tests/device-page.test.mjs`.
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { describe, test } from 'bun:test';
import { pageSeams } from '../pages.mjs';
import { compile, turns } from './lifecycle-cases.mjs';

const sources = { host: await readFile('game/web/host.mjs', 'utf8'), worker: await readFile('game/web/worker.mjs', 'utf8') };
const flags = { LOOKS: false, SOUND: false, ASSETS: false, MARKS: false, EMBED: false };

/** An event target whose listeners a case calls in order, as the page dispatches. */
function target(extra = {}) {
  const map = new Map();
  return Object.assign({
    addEventListener(type, fn, options) {
      if (options?.signal?.aborted) return;
      const set = map.get(type) ?? map.set(type, new Set()).get(type);
      set.add(fn);
      options?.signal?.addEventListener('abort', () => set.delete(fn), { once: true });
    },
    removeEventListener(type, fn) { map.get(type)?.delete(fn); },
    contains(other) { return other === this || other?.parent === this; },
    dispatch(type, fields = {}) {
      const event = { target: this, defaultPrevented: false, preventDefault() { this.defaultPrevented = true; }, ...fields };
      for (const fn of [...(map.get(type) ?? [])]) fn(event);
      return event;
    },
  }, extra);
}

/** A page's element: the canvas or a button inside the world, as `closest` finds it. */
const element = (tag, parent) => target({ parent, tag, isContentEditable: false, closest: selector => selector.split(', ').includes(tag) ? {} : null });

/**
 * A device page's host, built as `game/web/pages.mjs` builds one, with `mutate` applied to its source (a seed). The worker
 * double structures each message it is posted as a worker's `postMessage` does, and answers each request.
 */
async function devicePage({ bridge = false, mutate = source => source, keyTarget } = {}) {
  const built = { './host.mjs': sources.host, './worker.mjs': sources.worker };
  pageSeams(built, { name: 'devices', devices: true, startText: '{}' });
  const win = target(), doc = target({ hidden: false, querySelector: () => null }), sent = [];
  const canvas = element('canvas');
  Object.assign(canvas, { focus() {}, setPointerCapture() {}, dataset: {}, getBoundingClientRect: () => ({ left: 10, top: 20, width: 800, height: 600 }), transferControlToOffscreen: () => ({}) });
  class Worker {
    postMessage(data) {
      structuredClone({ ...data, canvas: undefined });
      sent.push(data);
      queueMicrotask(() => this.onmessage({ data: { type: 'reply', id: data.id, result: {}, error: '' } }));
    }
    terminate() {}
  }
  const env = { ...flags, BRIDGE: bridge, Worker, window: win, document: doc, navigator: {}, devicePixelRatio: 1, performance, actions: ['act'],
    record: (type, data) => ({ type, ...data }), console: { error() {} }, ResizeObserver: class { observe() {} disconnect() {} }, matchMedia: () => target() };
  const open = compile(mutate(built['./host.mjs']), env, 'open');
  const game = await open(canvas, { held: true, ...(keyTarget ? { keyTarget: keyTarget(canvas) } : {}) });
  await turns();
  const events = () => sent.filter(m => m.type === 'device').map(m => m.event);
  return { game, canvas, win, sent, events, clear: () => { sent.length = 0; } };
}

// A pointer's event: `button` is the one that changed (none for a move, which a chord's change still is), `buttons` what it holds.
const pointer = (id, buttons, at = [100, 50], changed = 0) => ({ pointerId: id, buttons, button: changed, clientX: at[0], clientY: at[1] });
const contact = (phase, at = [100, 50]) => ({ name: 'Pointer', 0: [...at, 10, 20, phase] });
const button = (number, down) => ({ name: 'Button', 0: number, 1: down });

/** Each case: a sequence of page events and what the worker must be sent for it, and a seed of the seam that it refuses. */
const cases = {
  // A cancel ends the contact and lets go of the button it held; so does a lost capture.
  async cancel(mutate) {
    const page = await devicePage({ mutate });
    page.canvas.dispatch('pointerdown', pointer(1, 1));
    page.canvas.dispatch('pointercancel', pointer(1, 0));
    page.canvas.dispatch('pointerdown', pointer(1, 1));
    page.canvas.dispatch('lostpointercapture', pointer(1, 0));
    assert.deepEqual(page.events(), [contact(0), button(0, true), contact(3), button(0, false), contact(0), button(0, true), contact(3), button(0, false)]);
  },
  // A second button pressed and released while the first is held arrives as moves whose `buttons` change.
  async chord(mutate) {
    const page = await devicePage({ mutate });
    page.canvas.dispatch('pointerdown', pointer(1, 1));
    page.canvas.dispatch('pointermove', pointer(1, 3));
    page.canvas.dispatch('pointermove', pointer(1, 1));
    page.canvas.dispatch('pointerup', pointer(1, 0));
    assert.deepEqual(page.events(), [contact(0), button(0, true), contact(1), button(2, true), contact(1), button(2, false), contact(2), button(0, false)]);
  },
  // A touch in contact holds its button until it lifts, though a move of it reports `buttons` 0 (as one browser's does); a
  // mouse's move that reports 0 lets go.
  async touch(mutate) {
    const page = await devicePage({ mutate });
    const touch = (id, buttons, at) => ({ ...pointer(id, buttons, at), pointerType: 'touch' });
    page.canvas.dispatch('pointerdown', touch(1, 1));
    page.canvas.dispatch('pointermove', touch(1, 0, [120, 60]));
    page.canvas.dispatch('pointerup', touch(1, 0, [120, 60]));
    page.canvas.dispatch('pointerdown', { ...pointer(2, 1), pointerType: 'mouse' });
    page.canvas.dispatch('pointermove', { ...pointer(2, 0, [120, 60]), pointerType: 'mouse' });
    assert.deepEqual(page.events(), [contact(0), button(0, true), contact(1, [120, 60]), contact(2, [120, 60]), button(0, false),
      contact(0), button(0, true), contact(1, [120, 60]), button(0, false)]);
  },
  // While a touch holds the contact, a mouse that moves, presses and lets go over the canvas is not sent.
  async another(mutate) {
    const page = await devicePage({ mutate });
    page.canvas.dispatch('pointerdown', pointer(1, 1));
    page.canvas.dispatch('pointermove', pointer(2, 0, [300, 300]));
    page.canvas.dispatch('pointerdown', pointer(2, 1, [300, 300]));
    page.canvas.dispatch('pointerup', pointer(2, 0, [300, 300]));
    page.canvas.dispatch('pointermove', pointer(1, 1, [120, 60]));
    page.canvas.dispatch('pointerup', pointer(1, 0, [120, 60]));
    page.canvas.dispatch('pointermove', pointer(2, 0, [300, 300]));
    assert.deepEqual(page.events(), [contact(0), button(0, true), contact(1, [120, 60]), contact(2, [120, 60]), button(0, false), contact(1, [300, 300])]);
  },
  // The page's own control holds its action through the device rules; a loss of focus lets go of it, so a press after it is sent.
  async controls(mutate) {
    const page = await devicePage({ bridge: true, mutate });
    await page.game.press('act');
    page.win.dispatch('blur');
    await page.game.press('act');
    await page.game.release('act');
    await turns();
    assert.deepEqual(page.sent.filter(m => ['input', 'device'].includes(m.type)).map(m => m.type === 'input' ? m.kind : m.event),
      [{ name: 'Action', 0: 'act', 1: true }, { name: 'Focus', 0: false }, { name: 'Action', 0: 'act', 1: true }, { name: 'Action', 0: 'act', 1: false }]);
  },
  // A page with no bridge reads keys from the element it names, and starts.
  async keyTarget(mutate) {
    const page = await devicePage({ mutate, keyTarget: () => element('section') });
    assert.equal(page.sent.find(m => m.type === 'start').options.keyTarget, undefined);
  },
  // Space on a focused button keeps its default (it activates on the up) and is not sent; a key down on the canvas is still
  // owed its up after focus moves to the button.
  async control(mutate) {
    const page = await devicePage({ bridge: true, mutate, keyTarget: canvas => { const world = element('div'); canvas.parent = world; return world; } });
    const pause = element('button', page.canvas.parent), world = page.canvas.parent;
    const down = world.dispatch('keydown', { code: 'KeyW', target: page.canvas });
    const space = [world.dispatch('keydown', { code: 'Space', target: pause }), world.dispatch('keyup', { code: 'Space', target: pause })];
    const up = world.dispatch('keyup', { code: 'KeyW', target: pause });
    assert.deepEqual([down, ...space, up].map(e => e.defaultPrevented), [true, false, false, true]);
    assert.deepEqual(page.events(), [{ name: 'Key', 0: 'KeyW', 1: true }, { name: 'Key', 0: 'KeyW', 1: false }]);
  },
};

/** Each case's seed: a mutation of the built host undoing what the case holds, as `[from, to]` text. */
const seeds = {
  cancel: ['const now = phase > 1 ? 0 :', 'const now = phase === 2 ? 0 : phase === 3 ? pressed :'],
  chord: [': touch && phase && !(event.buttons & 31) ? pressed : event.buttons & 31;', ': phase ? pressed : event.buttons & 31;'],
  touch: ['const now = phase > 1 ? 0 : touch && phase && !(event.buttons & 31) ? pressed : event.buttons & 31;', 'const now = phase > 1 ? 0 : event.buttons & 31;'],
  another: ["else if (owner !== event.pointerId) {", 'else if (owner !== event.pointerId && !phase) {'],
  controls: ["BRIDGE && buttons.clear(); device({ name: 'Focus', 0: false })", "device({ name: 'Focus', 0: false })"],
  keyTarget: ['const { onError: _, keyTarget: __, ...workerOptions } = options;', 'const { onError: _, ...workerOptions } = options;'],
  control: ["    if (ours(event)) event.preventDefault();\n    if (owed.delete(", "    if (!event.ctrlKey) event.preventDefault();\n    if (owed.delete("],
};

describe('a device page sends the worker what its page events mean', () => {
  for (const [name, run] of Object.entries(cases)) {
    test(name, () => run(source => source));
    test(`seeded: ${name} refuses its seed`, async () => {
      const [from, to] = seeds[name];
      const mutate = source => { assert.equal(source.split(from).length, 2, `the seed's text is in the host once: ${from}`); return source.replace(from, () => to); };
      await assert.rejects(run(mutate), error => !error.message.includes("the seed's text is in the host once"));
    });
  }
});
