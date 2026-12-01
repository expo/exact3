// What a page that plays by its game's own bindings (`devices: true`, the whole-game tier's part) puts in its host and worker.
import assert from 'node:assert/strict';

/** A page that plays by its game's own bindings (`devices`) sends the worker each device event, which the session applies
 * under the bindings (`exact_game_web::export_devices!`): its keys' table and listeners are replaced by these, and the worker
 * installs the rules once its world is made. Every other page has the seams empty. */
export const DEVICE_PAGE = `const keys = {}, target = options.keyTarget ?? canvas, device = event => request('device', { event }).catch(failure);
  // The keys whose down was sent, each owed its up; the one pointer whose contact is admitted, from its down on the canvas to its
  // up, cancel or lost capture, its last position and the buttons it holds (\`buttons\`' bits, which a chord changes with no down
  // or up of its own, and a touch's move reporting none does not change). Another pointer is not sent until that contact ends.
  const owed = new Set();
  let owner = null, last = [0, 0], pressed = 0, touch = false;
  const release = () => { owed.clear(); owner = null; pressed = 0; BRIDGE && buttons.clear(); device({ name: 'Focus', 0: false }); };
  const outside = event => event.defaultPrevented || event.target.isContentEditable || event.target.closest?.('input, textarea, select') || (['Space', 'Enter'].includes(event.code) && event.target.closest?.('button, a[href]'));
  const ours = event => !outside(event) && !event.ctrlKey && !event.metaKey && !event.altKey && !/^(Tab|F\\d+)$/.test(event.code);
  listen(target, 'keydown', event => {
    if (outside(event)) return;
    if (ours(event)) event.preventDefault();
    if (!event.repeat && !owed.has(event.code)) { owed.add(event.code); device({ name: 'Key', 0: event.code, 1: true }); }
  });
  // A control outside the canvas keeps its default (a button activates on Space's up); a key up still ends what its down began.
  listen(target, 'keyup', event => {
    if (ours(event)) event.preventDefault();
    if (owed.delete(event.code)) device({ name: 'Key', 0: event.code, 1: false });
  });
  listen(target, 'focusout', event => { if (!target.contains(event.relatedTarget)) release(); });
  listen(target, 'focusin', () => device({ name: 'Focus', 0: true }));
  listen(window, 'blur', release);
  // The page's button number of each of \`buttons\`' bits; a contact that ends lets go of every button it held.
  const BUTTONS = [0, 2, 1, 3, 4], point = (at, phase) => { const box = canvas.getBoundingClientRect(); device({ name: 'Pointer', 0: [...at, box.left, box.top, phase] }); };
  for (const [name, phase] of [['pointerdown', 0], ['pointermove', 1], ['pointerup', 2], ['pointercancel', 3], ['lostpointercapture', 3]]) listen(canvas, name, event => {
    if (owner === null && !phase) { owner = event.pointerId; touch = event.pointerType === 'touch'; canvas.focus(); canvas.setPointerCapture(event.pointerId); }
    else if (owner !== event.pointerId) { if (owner === null && phase === 1) point([event.clientX, event.clientY], 1); return; }
    if (phase < 3) last = [event.clientX, event.clientY];
    point(last, phase);
    const now = phase > 1 ? 0 : touch && phase && !(event.buttons & 31) ? pressed : event.buttons & 31;
    for (let bit = 0; bit < 5; bit++) if ((now ^ pressed) >> bit & 1) device({ name: 'Button', 0: BUTTONS[bit], 1: !!(now >> bit & 1) });
    pressed = now; if (phase > 1) owner = null;
  });`;
const DEVICE_CASES = `case 'device': {
      const event = data.event;
      if (event.name === 'Key') { put(new TextEncoder().encode(event[0])); invoke('devices_key', event[1] ? 1 : 0); }
      else if (event.name === 'Button') invoke('devices_button', event[0], event[1] ? 1 : 0);
      else if (event.name === 'Pointer') invoke('devices_pointer', ...event[0]);
      else if (event.name === 'Focus') invoke('devices_focus', event[0] ? 1 : 0);
      else if (event.name === 'Action') { put(new TextEncoder().encode(event[0])); invoke('devices_action', event[1] ? 1 : 0); }
      else throw Error('unknown device event; fix: send a key, a button, a pointer, focus or an action');
      schedule(); return;
    }
    case 'rebind': put(new TextEncoder().encode(data.rows)); invoke('devices_rebind'); schedule(); return;`;
export function deviceSeams(sources, game) {
  const host = sources['./host.mjs'], from = host.indexOf('  /* PAGE_KEYS */'), to = host.indexOf('  /* PAGE_KEYS_END */\n');
  assert(from > 0 && to > from, './host.mjs holds no single PAGE_KEYS block; fix: write the block\'s two seams once');
  if (game.devices) sources['./host.mjs'] = host.slice(0, from + '  /* PAGE_KEYS */'.length) + '\n' + host.slice(to);
  // A device page's own controls (\`press\`, \`release\`) hold actions through the device rules, beside its keys; the element
  // its keys are read from is the host's alone, never posted to the worker.
  const own = game.devices ? [
    ['./host.mjs', "request('input', { kind: { name: down ? 'Pressed' : 'Released', 0: name } })", "request('device', { event: { name: 'Action', 0: name, 1: down } })"],
    ['./host.mjs', 'const { onError: _, ...workerOptions } = options;', 'const { onError: _, keyTarget: __, ...workerOptions } = options;'],
  ] : [];
  // A page with no device rules gives up each seam's whole line, so its scripts are byte for byte what they were without the seams.
  const whole = ([id, seam, text]) => [id, game.devices ? seam : sources[id].match(new RegExp(`^ *${seam.replaceAll('*', '\\*')}\\n`, 'm'))?.[0] ?? seam, text];
  return [
    ...own,
    ['./host.mjs', '/* PAGE_KEYS */', ''], ['./host.mjs', '/* PAGE_KEYS_END */', ''],
    ['./host.mjs', '/* PAGE_DEVICES_API */', game.devices ? "rebind: rows => request('rebind', { rows })," : ''],
    ['./worker.mjs', '/* PAGE_DEVICES_INSTALL */', game.devices ? "invoke('devices_install');" : ''],
    ['./worker.mjs', '/* PAGE_DEVICES_CASES */', game.devices ? (game.deviceSeed ? DEVICE_CASES.replace(/(if \(event.name === 'Key'\) )\{[^}]*\}/, '$1{}') : DEVICE_CASES) : ''],
  ].map(whole);
}
