import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { describe, test } from 'bun:test';
import { games, gateSeams } from '../build.mjs';
import { poll } from '../gamepad.mjs';
import { devicePage, sources } from './device-harness.mjs';
import { assertDeviceExports, DEVICE_EXPORTS } from './devices.mjs';
import { gameWorker, turns } from './lifecycle-cases.mjs';

describe('compile-time gated Web Gamepad support (LLP 1226.002 D3)', () => {
  test('the page and its Wasm must agree on the optional exports', () => {
    const pads = ['devices_pad_join', 'devices_pad_leave', 'devices_pad_button', 'devices_pad_axis', 'devices_pad_resume'];
    const all = [...DEVICE_EXPORTS, ...pads];
    const enabled = { ...games.greybox, gamepad: true };
    assertDeviceExports(enabled, all);
    for (const name of pads) {
      assert.throws(() => assertDeviceExports(enabled, all.filter(n => n !== name)), /export_gamepad/);
    }
    const disabled = { ...enabled, gamepad: false };
    assertDeviceExports(disabled, DEVICE_EXPORTS);
    assert.throws(() => assertDeviceExports(disabled, all), /export_gamepad/);
  });

  test('poll emits PadJoin, PadButton, PadAxis deltas, and PadLeave on disconnect', () => {
    const sent = [];
    const abort = new AbortController();
    let pads = [{
      index: 0,
      mapping: 'standard',
      connected: true,
      buttons: [{ pressed: true }, { pressed: false }],
      axes: [0.75, -0.5, 0, 0],
    }];
    const env = {
      navigator: { getGamepads: () => pads },
      addEventListener() {},
    };
    const handle = poll(e => sent.push(e), abort.signal, env);
    assert.deepEqual(sent, [
      { name: 'PadJoin', 0: 0 },
      { name: 'PadButton', 0: 0, 1: 0, 2: true },
      { name: 'PadAxis', 0: 0, 1: 0, 2: 0.75 },
      { name: 'PadAxis', 0: 0, 1: 1, 2: -0.5 },
    ]);

    // Unchanged state sends nothing.
    sent.length = 0;
    handle.step();
    assert.deepEqual(sent, []);

    // Disconnect emits PadLeave.
    pads = [];
    handle.step();
    assert.deepEqual(sent, [{ name: 'PadLeave', 0: 0 }]);
    abort.abort();
  });

  test('standard trigger buttons also report their analog axes, including release', () => {
    const sent = [], abort = new AbortController(), buttons = [];
    buttons[6] = { pressed: false, value: 0.25 };
    buttons[7] = { pressed: true, value: 0.75 };
    const pad = { index: 0, connected: true, mapping: 'standard', buttons, axes: [] };
    const handle = poll(e => sent.push(e), abort.signal, { navigator: { getGamepads: () => [pad] }, addEventListener() {} });
    handle.step();
    buttons.length = 0;
    handle.step();
    abort.abort();
    assert.deepEqual(sent.filter(e => e.name === 'PadAxis').map(e => [e[1], e[2]]), [[4, 0.25], [5, 0.75], [4, 0], [5, 0]]);
  });
});

const refusalSource = await readFile('game/web/refusal.mjs', 'utf8');

test('Grey box delivers the poller in its host and other games omit both halves', () => {
  assert.equal(games.greybox.gamepad, true);
  for (const gamepad of [true, false]) {
    const built = { './host.mjs': sources.host, './worker.mjs': sources.worker };
    gateSeams(built, { ...games.greybox, pointerLock: true, gamepad, startText: '{}' }, true, false, true);
    assert.doesNotMatch(built['./host.mjs'], /import\(.+gamepad\.mjs/);
    assert.equal(built['./host.mjs'].includes('getGamepads'), gamepad);
    assert.equal(built['./worker.mjs'].includes('devices_pad_'), gamepad);
    assert.equal(built['./worker.mjs'].includes('gamepadShape'), gamepad);
  }
});

async function controllerPage({ pointerLock = true, held = true, now = () => 0, refuseSample = false, refuseRestored = false, live, clock, missing, mutate = source => source } = {}) {
  let next, snapshot, epoch = 0;
  const gamepadShape = {};
  const calls = [], resumed = [], replacements = [];
  const pad = { index: 3, connected: true, mapping: 'standard', buttons: [{pressed: true}], axes: [0.75] };
  const pads = [null, null, null, pad];
  const page = await devicePage({
    pointerLock, gamepad: true, bridge: true, held,
    browser: {
      performance: { timeOrigin: performance.timeOrigin, now },
      navigator: { getGamepads: () => pads },
      requestAnimationFrame(fn) {
        assert.equal(next, undefined, 'one pending poll per page');
        next = fn;
        return 1;
      },
      cancelAnimationFrame() { next = undefined; },
    },
    connect: (built, receive) => gameWorker(mutate(built['./worker.mjs']), {
      refusalSource, flags: {BRIDGE: true, GAMEPAD: true},
      env: {gamepadShape, decode: () => [{player: 0, kind: {name: 'Pressed', 0: 'jump'}}]},
      receive(data) {
        // Keep the old generation on the page until the releases have crossed.
        if (data.type === 'pointerWanted') replacements.push(data.world);
        else receive(data);
      },
      wasm: (_, output) => ({
        ...(live ? {live: () => live(output)} : {}),
        ...(clock ? {clock} : {}),
        input() { calls.push(['synthetic action']); return 0; },
        devices_pad_resume() {
          resumed.push(snapshot);
          return refuseRestored === 'button' && epoch ? 1 : 0;
        },
        devices_epoch: () => epoch,
        devices_wants: () => 1,
        load() { calls.push(['load']); epoch++; return 0; },
        advance() { calls.push(['tick']); return 0; },
        devices_focus(_, on) { calls.push(['focus', !!on]); return 0; },
        devices_pad_join(_, i) { calls.push(['join', i]); return 0; },
        devices_pad_button(_, i, button, down) {
          calls.push(['button', i, button, down]);
          return refuseSample && !epoch && button === 1 && down ? 1 : 0;
        },
        devices_pad_axis(_, i, axis, value) {
          calls.push(['axis', i, axis, value]);
          return refuseRestored === 'stick' && epoch ? 1 : 0;
        },
        devices_pad_leave(_, i) { calls.push(['leave', i]); return 0; },
        ...(missing ? { [missing]: false } : {}),
      }),
    }),
  });
  page.worker.port.env.encode = (value, shape) => {
    assert.equal(shape, gamepadShape);
    snapshot = value;
    return [];
  };
  const sample = async () => {
    assert(next, 'page schedules the next pad sample');
    const callback = next;
    next = undefined;
    callback();
    await turns();
  };
  return { ...page, calls, resumed, replacements, pad, pads, sample, polling: () => !!next };
}

const sampleOf = (pads, keys = [], actions = [], buttons = []) => ({keys, actions, buttons, pads});
const down = [['button', 3, 0, 1], ['axis', 3, 0, 0.75]];

test('load samples releases and stick centering before the next frame', async () => {
  const p = await controllerPage();
  try {
    p.calls.length = 0;
    p.pad.buttons[0].pressed = false;
    p.pad.axes[0] = 0;
    await Promise.all([p.game.load([]), p.game.advance(1)]);
    assert.deepEqual(p.resumed, [sampleOf([[3, 0]])]);
    assert.deepEqual(p.calls.slice(-2), [['load'], ['tick']]);
    p.calls.length = 0;
    await p.sample();
    assert.deepEqual(p.calls, []);
  } finally {
    await p.game.close();
  }
});

test('controller handoff never releases a held button between owners in either index order', async () => {
  for (const index of [0, 4]) {
    const p = await controllerPage();
    try {
      const other = { ...p.pad, index, buttons: [], axes: [] };
      p.pads[index] = other;
      p.pad.buttons[1] = {pressed: true};
      await p.sample();
      p.calls.length = 0;
      other.buttons[1] = {pressed: true};
      p.pad.buttons[1].pressed = false;
      await p.sample();
      assert.deepEqual(p.calls, [['button', index, 1, 1], ['button', 3, 1, 0]]);
    } finally {
      await p.game.close();
    }
  }
});

test('disconnect samples a new owner before releasing the old pad', async () => {
  const p = await controllerPage();
  try {
    p.calls.length = 0;
    p.pads[4] = { ...p.pad, index: 4, axes: [] };
    p.win.dispatch('gamepaddisconnected', {gamepad: p.pad});
    await turns();
    assert.deepEqual(p.calls, [['join', 4], ['button', 4, 0, 1], ['leave', 3]]);
  } finally {
    await p.game.close();
  }
});

test('releasing E between frames lets a newly held East take over at the same timestamp', async () => {
  let time = 0;
  const p = await controllerPage({held: false, now: () => time});
  try {
    p.canvas.dispatch('keydown', {code: 'KeyE', timeStamp: 10});
    time = 25;
    p.clear();
    p.pad.buttons[1] = {pressed: true};
    p.canvas.dispatch('keyup', {code: 'KeyE', timeStamp: 20});
    await turns();
    assert.deepEqual(p.sent.map(m => [m.event.name, m.at]), [['PadButton', 25], ['Key', 25]]);
  } finally {
    await p.game.close();
  }
});

test('late pointer and disconnect callbacks cannot put new controller levels before old ones', async () => {
  let time = 0;
  const p = await controllerPage({held: false, now: () => time});
  try {
    p.canvas.dispatch('pointerdown', {pointerId: 1, buttons: 1, timeStamp: 10});
    p.clear();
    time = 20;
    p.pad.axes[0] = -1;
    await p.sample();
    time = 25;
    p.pad.axes[0] = 0;
    p.canvas.dispatch('pointerup', {pointerId: 1, buttons: 0, timeStamp: 15});
    time = 30;
    p.win.dispatch('gamepaddisconnected', {gamepad: p.pad, timeStamp: 16});
    await turns();
    const changes = p.sent.filter(m => m.event?.name !== 'Pointer');
    assert.deepEqual(changes.map(m => [m.event.name, m.at]), [['PadAxis', 20], ['PadAxis', 25], ['Button', 25], ['PadLeave', 30]]);
  } finally {
    await p.game.close();
  }
});

test('fatal worker failure stops gamepad polling even without pointer lock', async () => {
  for (const end of ['error', 'failure']) {
    const p = await controllerPage({ pointerLock: false });
    p.canvas.dispatch('keydown', {code: 'KeyW'});
    if (end === 'error') p.worker.onerror({message: 'worker stopped', preventDefault() {}});
    else p.worker.onmessage({data: {type: 'failure', error: 'worker stopped'}});
    await turns();
    assert.equal(p.errors.length, 1, 'a fatal error also rejected the pending key');
    assert(!p.polling());
    p.clear();
    p.win.dispatch('gamepaddisconnected', {gamepad: p.pad});
    assert.deepEqual(p.events(), []);
    await p.game.close();
  }
});

test('the worker refuses missing gamepad exports before playing', async () => {
  for (const missing of ['devices_pad_resume', 'devices_pad_axis']) {
    await assert.rejects(controllerPage({ missing }), /export_gamepad/);
  }
});

test('a refused East press before a load reports once and leaves the replacement and next tick intact', async () => {
  const p = await controllerPage({refuseSample: true});
  try {
    p.calls.length = 0;
    p.pad.buttons[1] = {pressed: true};
    await Promise.all([p.game.load([]), p.game.advance(1)]);
    assert.equal(p.errors.length, 1);
    assert.deepEqual(p.calls, [['button', 3, 1, 1], ['load'], down[1], ['tick']]);
    assert.deepEqual(p.resumed, [sampleOf([[3, 3]])]);
    assert.equal(p.replacements.at(-1), 1);
  } finally {
    await p.game.close();
  }
});

test('a deferred controller refusal reports once, leaves requests alone and schedules the next live tick', async () => {
  let turnsRun = 0;
  const p = await controllerPage({held: false, live(output) {
    if (++turnsRun === 1) return 1;
    output(Uint8Array.of(2, 0, 0, 0, 0, 1, 0, 0, 0));
    return 0;
  }});
  try {
    await p.game.load([]);
    p.pad.buttons[1] = {pressed: true};
    await p.sample();
    p.worker.port.frame();
    await p.game.barrier();
    assert.equal(p.errors.length, 1);
    assert(p.polling());
    p.worker.port.frame();
    await p.game.barrier();
    assert.equal(turnsRun, 2);
    p.pad.buttons[1].pressed = false;
    await p.sample();
    assert.deepEqual(p.calls.at(-1), ['button', 3, 1, 0]);
    assert.equal(p.errors.length, 1);
  } finally {
    await p.game.close();
  }
});

test('a refused clock flush still drains releases, stops the clock and lets a concurrent load finish', async () => {
  for (const transition of ['hidden', 'suspend', 'held']) {
    let flushes = 0;
    const p = await controllerPage({held: false, clock(_, how) {
      return how === 3 && ++flushes <= 2 ? 1 : 0;
    }});
    try {
      p.pad.buttons[1] = {pressed: true};
      await p.sample();
      let completion;
      if (transition === 'hidden') {
        p.doc.hidden = true;
        p.doc.dispatch('visibilitychange');
      } else completion = transition === 'suspend' ? p.game.suspend(true) : p.game.clock('held');
      await Promise.all([completion, p.game.load([])]);
      assert.equal(flushes, 3, transition);
      assert.equal(p.errors.length, 2, transition);
      assert.equal(p.replacements.at(-1), 1);
      assert(p.polling());
      assert.deepEqual(p.resumed, [sampleOf(transition === 'held' ? [[3, 3]] : [])]);
    } finally {
      await p.game.close();
    }
  }
});

test('an unexpected live trap still stops the worker and controller polling', async () => {
  const p = await controllerPage({held: false, live() { throw Error('live trap'); }});
  p.worker.port.frame();
  await turns();
  assert(!p.polling());
  assert.match(String(p.errors[0]), /live trap/);
  await p.game.close();
});

for (const refuseRestored of ['stick', 'button']) {
  test(`a refused ${refuseRestored} cannot undo a completed load`, async () => {
    const p = await controllerPage({ refuseRestored });
    await p.sample();
    p.calls.length = 0;
    await p.game.load([]);
    await p.game.advance(1);
    assert.equal(p.errors.length, 1);
    assert.deepEqual(p.calls, [['load'], down[1], ['tick']]);
    assert.equal(p.replacements.at(-1), 1);
    await p.game.close();
  });
}

test('a replacement reconciles all physical action sources together', async () => {
  const p = await controllerPage();
  p.pad.buttons.push({pressed: true});
  await p.sample();
  p.canvas.dispatch('keydown', {code: 'KeyE'});
  p.canvas.dispatch('pointerdown', {pointerId: 1, buttons: 2, clientX: 30, clientY: 40});
  await p.game.press('act');
  p.pad.buttons[1].pressed = false;
  await p.sample();
  await p.game.load([]);
  assert.deepEqual(p.resumed, [sampleOf([[3, 1]], ['KeyE'], ['act'], [2])]);
  await p.game.close();
});

test('a reused slot applies fresh levels and loses them when its mapping changes', async () => {
  const p = await controllerPage();
  await p.sample();
  p.calls.length = 0;
  p.pads[3] = { ...p.pad, id: 'second pad', buttons: [], axes: [-1] };
  await p.sample();
  assert.deepEqual(p.calls.splice(0), [['axis', 3, 0, -1], ['button', 3, 0, 0]]);
  p.pads[3].mapping = '';
  await p.sample();
  await p.game.load([]);
  assert.deepEqual(p.calls, [['leave', 3], ['load']]);
  await p.game.close();
});

test('an occupied slot can pass East to another pad or its replacement without a new press', async () => {
  for (const index of [0, 3, 4]) {
    const p = await controllerPage();
    try {
      p.pad.buttons[1] = {pressed: true};
      await p.sample();
      p.calls.length = 0;
      p.pads[3] = { ...p.pad, id: 'new controller', buttons: [{pressed: true}] };
      p.pads[index] ??= { ...p.pad, index, buttons: [], axes: [] };
      p.pads[index].buttons[1] = {pressed: true};
      await p.sample();
      p.win.dispatch('gamepaddisconnected', {gamepad: p.pad});
      await turns();
      assert.deepEqual(p.calls, index === 3 ? [] : [['join', index], ['button', index, 1, 1], ['button', 3, 1, 0]]);
    } finally {
      await p.game.close();
    }
  }
});

async function heldAcrossLoad(pointerLock, mutate) {
  const p = await controllerPage({ pointerLock, mutate });
  try {
    await p.sample();
    assert.deepEqual(p.calls.splice(0), [['join', 3], ...down]);
    await Promise.all([p.game.load([]), p.game.advance(1)]);
    assert.deepEqual(p.calls.splice(0), [['load'], down[1], ['tick']]);
    p.canvas.dispatch('keydown', {code: 'Space'});
    p.pad.buttons[0].pressed = false;
    await p.sample();
    await p.game.load([]);
    assert.deepEqual(p.calls.splice(0), [['button', 3, 0, 0], ['load'], down[1]]);
    p.canvas.dispatch('keyup', {code: 'Space'});
    p.win.dispatch('gamepaddisconnected', {gamepad: p.pad});
    p.pads[3] = null;
    await p.sample();
    await p.game.load([]);
    assert.deepEqual(p.calls, [['leave', 3], ['load']]);
    assert.deepEqual(p.resumed, [sampleOf([[3, 1]]), sampleOf([[3, 0]], ['Space']), sampleOf([])]);
  } finally {
    await p.game.close();
  }
  assert(!p.polling());
}

test('the first loaded tick sees only controls still held, with and without pointer capture', async () => {
  for (const lock of [true, false]) await heldAcrossLoad(lock);
});

for (const [change, mutation] of [['disconnect', 'pads.delete(index)'], ['button release', ' & ~(1 << code)']]) {
  test('seeded: the next load detects a missing ' + change, async () => {
    const remove = source => source.replace(mutation, '');
    await assert.rejects(heldAcrossLoad(true, remove), { name: 'AssertionError' });
  });
}

test('blur, leaving the game, hiding and suspension stop input and resample on return', async () => {
  const p = await controllerPage();
  for (const loss of ['blur', 'focusout', 'hidden', 'pause']) {
    await p.sample();
    assert.deepEqual(p.calls.splice(0).slice(-2), down);
    if (loss === 'hidden') {
      p.doc.hidden = true;
      p.doc.dispatch('visibilitychange');
    } else if (loss === 'pause') await p.game.suspend(true);
    else {
      p.doc.activeElement = loss === 'blur' ? null : {};
      (loss === 'blur' ? p.win : p.canvas).dispatch(loss);
    }
    await turns();
    assert(p.calls.some(([name, on]) => name === 'focus' && !on), loss);
    p.calls.length = 0;
    p.pad.axes[0] = 0.25;
    await p.sample();
    await p.game.load([]);
    assert.deepEqual(p.calls.splice(0), [['load']], loss);
    assert.deepEqual(p.resumed.pop(), sampleOf([]), loss);
    p.pad.axes[0] = 0.75;
    p.doc.activeElement = p.canvas;
    p.doc.hidden = false;
    if (loss === 'hidden') p.doc.dispatch('visibilitychange');
    if (loss === 'pause') await p.game.suspend(false);
    p.canvas.dispatch('focusin');
  }
  await p.game.close();
});
