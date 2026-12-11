// The device seam embeds this self-contained function only on opted-in pages.
export function poll(send, signal, env = globalThis, active = () => true, report = console.error) {
  const BUTTONS = 17, AXES = 6;
  const state = new Map();
  const leave = index => {
    if (state.delete(index)) send({ name: 'PadLeave', 0: index });
  };
  const reset = () => state.forEach((_, index) => leave(index));
  const standard = pad => pad?.connected && pad.mapping === 'standard';
  const sample = ({ index, id, buttons, axes }) => {
    if (state.get(index)?.id !== id) leave(index);
    if (!state.has(index)) {
      state.set(index, { id, levels: new Float64Array(BUTTONS + AXES) });
      send({ name: 'PadJoin', 0: index });
    }
    const { levels } = state.get(index);
    const change = (slot, name, control, value) => {
      if (levels[slot] === +value) return;
      levels[slot] = +value;
      send({ name, 0: index, 1: control, 2: value });
    };
    for (let i = 0; i < BUTTONS; i++) change(i, 'PadButton', i, !!buttons[i]?.pressed);
    for (let i = 0; i < AXES; i++) {
      const value = i < 4 ? axes[i] : buttons[i + 2]?.value;
      change(BUTTONS + i, 'PadAxis', i, Number.isFinite(value) ? value : 0);
    }
  };
  let frame;
  const step = () => {
    if (signal.aborted) return;
    let pads;
    try { pads = active() ? env.navigator.getGamepads() : []; }
    catch (error) {
      reset();
      report(error);
      return;
    }
    for (const i of state.keys()) if (!standard(pads[i])) leave(i);
    for (const pad of pads) if (standard(pad)) sample(pad);
    frame = env.requestAnimationFrame?.(step);
  };
  if (env.navigator?.getGamepads) {
    env.addEventListener('gamepaddisconnected', e => leave(e.gamepad.index), { signal });
    signal.addEventListener('abort', () => env.cancelAnimationFrame?.(frame), { once: true });
    step();
  }
  return { step, reset };
}
