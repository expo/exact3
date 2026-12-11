import assert from 'node:assert/strict';
import { poll } from './gamepad.mjs';

export const DEVICE_PAGE = game => `const keys = {}, target = options.keyTarget ?? canvas, device = (event, e) => request('device', { ${game.pointerLock ? 'event: {...event, world}' : 'event'}, at: Number.isFinite(e?.timeStamp) ? e.timeStamp : performance.now() }).catch(${game.gamepad ? 'error => !error.reported && report(error)' : 'failure'});
  // Each admitted key is owed its up. One pointer owns its contact and button chord until up, cancel or lost capture.
${game.pointerLock ? pointerPage(game.wheel) : ''}  const owed = new Set();
  ${game.gamepad ? 'let gamepads, padAt = -Infinity;\n  ' : ''}let owner = null, last = [0, 0], pressed = 0, touch = false;
  const release = e => { ${game.pointerLock ? 'settle(suspended ? "suspend" : "loss"); absolute = false; ' : ''}owed.clear(); owner = null; pressed = 0; BRIDGE && buttons.clear(); device({ name: 'Focus', 0: false }, e); ${game.gamepad ? 'gamepads?.reset(); ' : ''}};
  const outside = event => event.defaultPrevented || event.target.isContentEditable || event.target.closest?.('input, textarea, select') || (['Space', 'Enter'].includes(event.code) && event.target.closest?.('button, a[href]'));
  const ours = event => !outside(event) && !event.ctrlKey && !event.metaKey && !event.altKey && !/^(Tab|F\\d+)$/.test(event.code);
  listen(target, 'keydown', event => {
    if (outside(event)) return;
    if (ours(event)) event.preventDefault();
    if (!event.repeat && !owed.has(event.code)) { owed.add(event.code); device({ name: 'Key', 0: event.code, 1: true }, event); }
  });
  // A control outside the canvas keeps its default (a button activates on Space's up); a key up still ends what its down began.
  listen(target, 'keyup', event => {
    if (ours(event)) event.preventDefault();
    if (owed.delete(event.code)) device({ name: 'Key', 0: event.code, 1: false }, event);
  });
  listen(target, 'focusout', event => { if (!target.contains(event.relatedTarget)) release(event); });
  listen(target, 'focusin', event => device({ name: 'Focus', 0: true }, event));
  listen(window, 'blur', release);
  // The page's button number of each of \`buttons\`' bits; a contact that ends lets go of every button it held.
  const BUTTONS = [0, 2, 1, 3, 4], point = (at, phase, e) => { const box = canvas.getBoundingClientRect(); device({ name: 'Pointer', 0: [...at, box.left, box.top, phase] }, e); };
  for (const [name, phase] of [['pointerdown', 0], ['pointermove', 1], ['pointerup', 2], ['pointercancel', 3], ['lostpointercapture', 3]]) {
    const handle = event => {
      if (owner === null && !phase) { owner = event.pointerId; touch = event.pointerType === 'touch'; canvas.focus(); ${game.pointerLock ? 'if (!owns()) ' : ''}canvas.setPointerCapture(event.pointerId); }
      else if (owner !== event.pointerId) { if (${game.pointerLock ? '!owns() && ' : ''}owner === null && phase === 1) point([event.clientX, event.clientY], 1, event); return; }
      if (phase < 3) last = [event.clientX, event.clientY];
      ${game.pointerLock ? `if (!phase) absolute = !owns() && (!playing() || event.pointerType !== 'mouse');
      if (absolute) point(last, phase, event);
      if (phase > 1) absolute = false;` : 'point(last, phase, event);'}
      const now = phase > 1 ? 0 : touch && phase && !(event.buttons & 31) ? pressed : event.buttons & 31;
      for (let bit = 0; bit < 5; bit++) if ((now ^ pressed) >> bit & 1) device({ name: 'Button', 0: BUTTONS[bit], 1: !!(now >> bit & 1), ...(touch ? {touch:true} : {}) }, event);
      pressed = now; if (phase > 1) owner = null;
    };
    listen(canvas, name, handle);${game.pointerLock ? `
    if (phase === 1 || phase === 2) window.addEventListener(name, event => {
      if (event.target !== canvas && event.pointerId === owner && !absolute && !touch) handle(event);
    }, { signal: abort.signal, capture: true });` : ''}
  }`;
const WHEEL_PAGE = `  const wheel = event => {
    if (!captured || !owns()) return;
    event.preventDefault();
    const box = canvas.getBoundingClientRect(), mode = event.deltaMode;
    const factor = size => mode === 1 ? 1 : (mode === 2 ? size : 1) / 16;
    device({name:'Wheel', 0:[event.deltaX,event.deltaY,factor(box.width),factor(box.height)]}, event);
  };
`;
const pointerPage = withWheel => `  let world = 0, wanted = false, requesting, captured = false, absolute = false;
  const owns = () => document.pointerLockElement === canvas;
  const playing = () => wanted && !resting() && !abort.signal.aborted;
${withWheel ? WHEEL_PAGE : ''}  const cancelContact = () => { if (absolute) point(last, 3); absolute = false; };
  const endContact = () => {
    cancelContact();
    owner = null;
    for (let bit = 0; bit < BUTTONS.length; bit++) if (pressed >> bit & 1) device({name:'Button', 0:BUTTONS[bit], 1:false});
    pressed = 0;
  };
  // Only a browser settlement consumes the request. Withdrawal retires its gesture.
  const settle = (event, reason) => {
    const notify = event === 'change' || event === 'refused' || event === 'loss';
    const active = captured || requesting?.eligible;
    const hold = event === 'change' && playing() && owns() && (captured || requesting?.eligible);
    if (owns() || event === 'refused') requesting = null;
    else if (requesting) requesting.eligible = false;
    if (captured !== !!hold) {
      if (hold) cancelContact(); else if (event !== 'world') endContact();
      captured = !!hold;
${withWheel ? "      if (captured) canvas.addEventListener('wheel', wheel, {passive:false}); else canvas.removeEventListener('wheel', wheel);" : ''}
      if (event !== 'world') device({name:'PointerLock', 0:captured});
    } else if (!hold && active && notify) device({name:'PointerLock', 0:false});
    if (!hold && owns()) document.exitPointerLock();
    if (notify && active && !hold) options.onPointerLockLost?.(reason);
    if (!requesting && abort.signal.aborted) {
      document.removeEventListener('pointerlockchange', lockChanged);
      document.removeEventListener('pointerlockerror', refused);
    }
  };
  const lockChanged = () => { if (owns() || captured) settle('change'); else if (requesting && !requesting.promise) settle('refused'); };
  const refused = () => { if (requesting && !requesting.promise) settle('refused', 'Pointer capture refused. Click the field to retry. An embedded field needs allow-pointer-lock.'); };
  document.addEventListener('pointerlockchange', lockChanged);
  document.addEventListener('pointerlockerror', refused);
  abort.signal.addEventListener('abort', () => { endContact(); settle('end'); });
  const want = (value, generation = world) => {
    wanted = !!value;
    if (generation === world) { if (!wanted) settle('withdraw'); return; }
    world = generation;
    settle('world');
    absolute = false;
    if (touch) { owner = null; pressed = 0; }
  };
  const grab = () => {
    if (!playing() || requesting || captured) return;
    const attempt = requesting = {eligible:true};
    const reject = error => { if (requesting === attempt) settle('refused', String(error)); };
    try { attempt.promise = canvas.requestPointerLock(); attempt.promise?.then(() => {
      if (requesting === attempt) settle(owns() ? 'change' : 'refused');
    }, reject); }
    catch (error) { reject(error); }
  };
  // Only a mouse's click asks for capture: a touch or a pen plays the field without it. A click names its pointer where the
  // browser's click is a pointer event; elsewhere the canvas's last pointer down does.
  let pressedBy = 'mouse';
  listen(canvas, 'pointerdown', e => { pressedBy = e.pointerType || ''; });
  listen(canvas, 'click', e => { if ((e.pointerType || pressedBy) === 'mouse') grab(); });
  listen(canvas, 'mousemove', e => {
    if (captured && owns()) device({name:'Motion', 0:[e.movementX,e.movementY]}, e);
  });
`;
// Physical releases can arrive before the page learns the new world generation.
const PHYSICAL = `let world;
const physical = {Key:new Set(), Button:new Set(), Action:new Set()};
const forwardControl = (name, code, down) => {
  if (name === 'Button') return invoke('devices_button', code, +down);
  put(new TextEncoder().encode(code));
  invoke(name === 'Key' ? 'devices_key' : 'devices_action', +down);
};`;
const PAD_CALLS = {PadJoin: 'devices_pad_join', PadLeave: 'devices_pad_leave', PadButton: 'devices_pad_button', PadAxis: 'devices_pad_axis'};
export const PAD_EXPORTS = [...Object.values(PAD_CALLS), 'devices_pad_resume'];
const PAD_CASES = `else if (Object.hasOwn(padCalls, name)) {
        const index = event[0], code = event[1], pad = pads.get(index);
        wasm.stamp?.(pointer, at);
        if (name === 'PadJoin') pads.set(index, {buttons: 0, axes: []});
        else if (name === 'PadLeave') pads.delete(index);
        else if (name === 'PadButton') pad.buttons = event[2] ? pad.buttons | (1 << code) : pad.buttons & ~(1 << code);
        else pad.axes[code] = event[2];
        invoke(padCalls[name], index, ...(code === undefined ? [] : [code, +event[2]]));
      } `;
const DEVICE_CASES = game => `case 'device': {
      const event = data.event, name = event.name, at = Number.isFinite(data.at) && !held ? data.at + originDelta : NaN;
      if (Object.hasOwn(physical, name)) {
        ${game.deviceSeed ? "if (name === 'Key') return;" : ''}
        ${game.pointerLock ? 'if (event.touch && event.world !== world) return;' : ''}
        wasm.stamp?.(pointer, at);
        if (!event.touch) { if (event[1]) physical[name].add(event[0]); else physical[name].delete(event[0]); }
        forwardControl(name, event[0], event[1]);
      } else if (name === 'Focus') {
        wasm.stamp?.(pointer, at); invoke('devices_focus', +event[0]);
        if (!event[0]) for (const held of Object.values(physical)) held.clear();${game.gamepad ? '\n        if (!event[0]) pads.clear();' : ''}
      } ${game.gamepad ? PAD_CASES : ''}else {
        ${game.pointerLock ? `if (event.world !== world) return;
        if (name === 'PointerLock') { if (event[0]) { wasm.stamp?.(pointer, at); invoke('devices_focus', 1); } wasm.stamp?.(pointer, at); invoke('devices_lock', +event[0]); }
        else if (name === 'Motion') { wasm.stamp?.(pointer, at); invoke('devices_motion', ...event[0]); }
        ${game.wheel ? "else if (name === 'Wheel') { wasm.stamp?.(pointer, at); invoke('devices_wheel', ...event[0]); }" : ''}
        else ` : ''}if (name === 'Pointer') { wasm.stamp?.(pointer, at); invoke('devices_pointer', ...event[0]); }
        else throw Error('unknown device event; fix: send a key, a button, a pointer, focus or an action');
      }
      schedule(); return;
    }
    case 'rebind': put(new TextEncoder().encode(data.rows)); invoke('devices_rebind'); schedule(); return${game.pointerLock ? ' wanted = !!wasm.devices_wants(pointer)' : ''};`;
export function deviceSeams(sources, game) {
  const host = sources['./host.mjs'], from = host.indexOf('  /* PAGE_KEYS */'), to = host.indexOf('  /* PAGE_KEYS_END */\n');
  assert(from > 0 && to > from, './host.mjs holds no single PAGE_KEYS block; fix: write the block\'s two seams once');
  const own = [];
  const whole = ([id, seam, text]) => [id, game.devices ? seam : sources[id].match(new RegExp(`^ *${seam.replaceAll('*', '\\*')}\\n`, 'm'))?.[0] ?? seam, text];
  if (game.devices) {
    sources['./host.mjs'] = host.slice(0, from + '  /* PAGE_KEYS */'.length) + '\n' + host.slice(to);
    if (game.gamepad) own.push(['./host.mjs', 'const id = ++sequence, message =', `if (type === 'load' || (type === 'device' && data.event[1] === false && ['Key', 'Button', 'Action'].includes(data.event.name))) gamepads?.step();
    if (type === 'device' && data.event.name.startsWith('Pad')) padAt = data.at;
    if (type === 'device') data.at = Math.max(data.at, padAt);
    const id = ++sequence, message =`]);
    if (game.gamepad) own.push(['./worker.mjs', 'import { input, argumentsShape', 'import { gamepadShape, input, argumentsShape']);
    if (game.gamepad) own.push(['./host.mjs', 'const p = pending.get(data.id);', "if (data.id === 0 && data.error) return report(Error(data.error));\n    const p = pending.get(data.id);"]);
    if (game.gamepad) own.push(['./worker.mjs', "invoke('live', now);", "try { invoke('live', now); } catch (error) { reportInput(error); return schedule(); }"]);
    if (game.gamepad) own.push(['./worker.mjs', /invoke\('clock', 3\);/g, "for (;;) try { invoke('clock', 3); break; } catch (error) { reportInput(error); }"]);
    const bridgeRestore = "if (BRIDGE && ['load', 'restore', 'rewind'].includes(name)) reconcile();";
    own.push(
      ['./host.mjs', "request('input', { kind: { name: down ? 'Pressed' : 'Released', 0: name }, at: performance.now() })", `request('device', { event: { ${game.pointerLock ? 'world, ' : ''}name: 'Action', 0: name, 1: down }, at: performance.now() })`],
      ['./host.mjs', 'const { onError: _, ...workerOptions } = options;', `const { onError: _, keyTarget: __, ${game.pointerLock ? 'onPointerLockLost: ___, ' : ''}...workerOptions } = options;`],
      ['./worker.mjs', 'let chain = Promise.resolve();', PHYSICAL + (game.gamepad ? `\nconst pads = new Map(), padCalls = ${JSON.stringify(PAD_CALLS)};
const reportInput = error => {
  if (!error.bytes || wasm.panicked(pointer)) throw error;
  describe(error).then(reason => !stopped && postMessage(record('reply', {id: 0, error: String(reason)}))).catch(fail);
};` : '') + '\nlet chain = Promise.resolve();'],
      ['./worker.mjs', bridgeRestore, `const epoch = world === undefined ? world : wasm.devices_epoch(pointer);
  const replaced = epoch !== world;
  world = epoch;
  ${bridgeRestore}
  if (replaced) {
    ${game.gamepad ? `const sample = {keys: [...physical.Key], actions: [...physical.Action], buttons: [...physical.Button], pads: [...pads].map(([id, pad]) => [id, pad.buttons])};
    put(encode(sample, gamepadShape));
    try { invoke('devices_pad_resume'); } catch (error) { reportInput(error); }
    for (const [id, pad] of pads) for (const [axis, value] of pad.axes.entries()) if (value) try { invoke('devices_pad_axis', id, axis, value); } catch (error) { reportInput(error); }` :
    'for (const [name, held] of Object.entries(physical)) for (const code of held) try { forwardControl(name, code, true); } catch (error) { if (wasm.panicked(pointer)) throw error; }'}
    ${game.pointerLock ? 'pointerWanted(true);' : ''}
  }`],
    );
  }
  if (game.pointerLock || game.gamepad) own.push(
    ['./host.mjs', 'if (fatal) failed = true;', 'if (fatal) { failed = true; abort.abort(); }'],
    ['./host.mjs', "if (closing && type !== 'stop')", "if (failed) return type === 'stop' ? resolve() : reject(Object.assign(Error('worker stopped; fix: reopen the game'), {reported:true}));\n    if (closing && type !== 'stop')"],
    ['./host.mjs', "request('stop')];", "request('stop').catch(e => { if (!e.reported) throw e; })];"],
  );
  if (game.pointerLock) own.push(
    ['./host.mjs', "if (data.type === 'failure')", "if (data.type === 'pointerWanted') return want(data.value, data.world);\n    if (data.type === 'failure')"],
    ['./worker.mjs', 'const ran = n => {', `let wanted;
const pointerWanted = (replaced = false) => {
  const value = !!wasm.devices_wants(pointer);
  if (replaced || value !== wanted) { wanted = value; postMessage(record('pointerWanted', {value, world})); }
};
const ran = n => { pointerWanted();`],
    ['./worker.mjs', "invoke('input'); if (BRIDGE)", "invoke('input'); pointerWanted(); if (BRIDGE)"],
    ['./host.mjs', 'const resized = () =>', 'world = started.world ?? 0; want(started.wantsPointer); const resized = () =>'],
    ['./worker.mjs', 'return { ...state(),', 'return { ...state(), world, wantsPointer: wanted = !!wasm.devices_wants(pointer),'],
  );
  const checkPad = game.gamepad ? `for (const name of ${JSON.stringify(PAD_EXPORTS)}) if (typeof wasm[name] !== 'function') throw Error(name + ' missing; fix: add export_gamepad!()');\n      ` : '';
  assert(!game.gamepad || game.devices, 'gamepad requires devices: true and export_gamepad!()');
  return [
    ...own,
    ['./host.mjs', '/* PAGE_DEVICES_GAMEPAD */', game.gamepad ? `gamepads = (${poll})(device, abort.signal, window,
    () => !resting() && document.hasFocus() && target.contains(document.activeElement), report);` : ''],
    ['./host.mjs', '/* PAGE_KEYS */', ''], ['./host.mjs', '/* PAGE_KEYS_END */', ''],
    ['./host.mjs', '/* PAGE_DEVICES_API */', game.pointerLock ? "grabPointer: grab, rebind: rows => request('rebind', { rows }).then(want)," : game.devices ? "rebind: rows => request('rebind', { rows })," : ''],
    ['./worker.mjs', '/* PAGE_DEVICES_INSTALL */', game.devices ? checkPad + "invoke('devices_install'); world = wasm.devices_epoch(pointer);" : ''],
    ['./worker.mjs', '/* PAGE_DEVICES_CASES */', game.devices ? DEVICE_CASES(game) : ''],
  ].map(whole);
}
