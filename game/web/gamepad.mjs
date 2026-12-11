// The device seam embeds this self-contained function only on opted-in pages.
export function poll(send, signal, env = globalThis, active = () => true, report = console.error) {
  if (!env.navigator?.getGamepads) return;
  const BUTTONS = 17, AXES = 6;
  const state = new Map();
  const leave = (index, source) => state.delete(index) && send({ name: 'PadLeave', 0: index }, source);
  const reset = () => state.forEach((_, index) => leave(index));
  let frame;
  const step = (disconnect, schedule = false) => {
    if (signal.aborted) return;
    const source = {timeStamp: performance.now()};
    const standard = pad => pad?.connected && pad.mapping === 'standard' && pad !== disconnect?.gamepad;
    let pads;
    try { pads = active() ? env.navigator.getGamepads() : []; }
    catch (error) {
      reset();
      return report(error);
    }
    // Admit new owners before releasing old ones, regardless of controller order.
    const releases = [];
    for (const [index, pad] of pads.entries()) if (standard(pad)) {
      if (!state.has(index)) {
        state.set(index, new Float64Array(BUTTONS + AXES));
        send({ name: 'PadJoin', 0: index }, source);
      }
      const levels = state.get(index);
      for (let slot = 0; slot < levels.length; slot++) {
        const button = slot < BUTTONS, code = button ? slot : slot - BUTTONS;
        const raw = button ? !!pad.buttons[code]?.pressed : code < 4 ? pad.axes[code] : pad.buttons[code + 2]?.value;
        const value = button || Number.isFinite(raw) ? raw : 0;
        if (levels[slot] === +value) continue;
        levels[slot] = +value;
        const event = { name: button ? 'PadButton' : 'PadAxis', 0: index, 1: code, 2: value };
        if (value === false) releases.push(event); else send(event, source);
      }
    }
    for (const event of releases) send(event, source);
    for (const i of state.keys()) if (!standard(pads[i])) leave(i, source);
    if (schedule) frame = env.requestAnimationFrame?.(tick);
  };
  const tick = () => step(undefined, true);
  env.addEventListener('gamepaddisconnected', step, { signal });
  signal.addEventListener('abort', () => env.cancelAnimationFrame?.(frame), { once: true });
  tick();
  return { step, reset };
}
