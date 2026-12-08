/**
 * Compile-time gated W3C Gamepad API poller (`LLP 1226.002 D3`).
 * Loaded only when a page enables `gamepad: true`; pages without it ship 0 bytes.
 */
const STANDARD_BUTTONS = 17;
const STANDARD_AXES = 4;

export function poll(send, signal, env = globalThis) {
  const state = new Map();
  let raf = 0;

  const samplePad = pad => {
    let prev = state.get(pad.index);
    if (!prev) {
      prev = { buttons: new Array(STANDARD_BUTTONS).fill(false), axes: new Array(STANDARD_AXES).fill(0) };
      state.set(pad.index, prev);
      send({ name: 'PadJoin', 0: pad.index });
    }
    const buttons = pad.buttons ?? [];
    for (let i = 0; i < STANDARD_BUTTONS && i < buttons.length; i++) {
      const pressed = !!buttons[i]?.pressed;
      if (pressed !== prev.buttons[i]) {
        prev.buttons[i] = pressed;
        send({ name: 'PadButton', 0: pad.index, 1: i, 2: pressed });
      }
    }
    const axes = pad.axes ?? [];
    for (let i = 0; i < STANDARD_AXES && i < axes.length; i++) {
      const value = Number.isFinite(axes[i]) ? axes[i] : 0;
      if (value !== prev.axes[i]) {
        prev.axes[i] = value;
        send({ name: 'PadAxis', 0: pad.index, 1: i, 2: value });
      }
    }
  };

  const step = () => {
    if (signal?.aborted) return;
    const pads = env.navigator?.getGamepads?.() ?? [];
    const seen = new Set();
    for (const pad of pads) {
      if (!pad || !pad.connected) continue;
      seen.add(pad.index);
      samplePad(pad);
    }
    for (const idx of [...state.keys()]) {
      if (!seen.has(idx)) {
        state.delete(idx);
        send({ name: 'PadLeave', 0: idx });
      }
    }
    if (typeof env.requestAnimationFrame === 'function') {
      raf = env.requestAnimationFrame(step);
    }
  };

  const onConnect = e => { if (e?.gamepad) samplePad(e.gamepad); };
  const onDisconnect = e => {
    const idx = e?.gamepad?.index;
    if (idx !== undefined && state.delete(idx)) send({ name: 'PadLeave', 0: idx });
  };

  env.addEventListener?.('gamepadconnected', onConnect, { signal });
  env.addEventListener?.('gamepaddisconnected', onDisconnect, { signal });
  signal?.addEventListener?.('abort', () => {
    if (raf && typeof env.cancelAnimationFrame === 'function') env.cancelAnimationFrame(raf);
  }, { once: true });

  step();
  return { step };
}
